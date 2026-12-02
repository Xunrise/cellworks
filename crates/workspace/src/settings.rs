//! Reading the settings file: where it lives, and the folders it adds.
//!
//! Read-only by construction: this module exposes a path builder and a reader
//! and no write function. The file is also written, but only by the settings
//! window through `settings_store` (ADR-0015), which keeps every key it does
//! not own; hand edits stay the other way to change it.
//!
//! Parsing is tolerant: a key this story does not understand is ignored rather
//! than rejected. A file that cannot be parsed at all is reported, because
//! treating it as "no added folders" would look to the engineer exactly like
//! their projects had been deleted.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::event::WorkspaceEvent;

/// The folders added by hand.
const ADDED_FOLDERS: &str = "added_folders";

/// The per-project tables, keyed by the project's absolute path. Reused for
/// the `projects = [...]` key inside a `[hosts."<name>"]` table, which names
/// the same thing one level down.
const PROJECTS: &str = "projects";

/// The per-host tables, each naming a remote host and the projects on it.
const HOSTS: &str = "hosts";

/// A project's district prefix rule, inside its table.
const DISTRICT_PREFIX: &str = "district_prefix";

/// Which folders of a project implement which bounded context, inside its
/// table: `contexts.Pricing = ["crates/catalog"]`.
const CONTEXTS: &str = "contexts";

/// The `[launcher]` table.
const LAUNCHER: &str = "launcher";

/// Inside `[launcher]`, whether the launcher's theme words are shown
/// (STORY-083). Only the literal boolean `false` switches them off.
const THEME_WORDS: &str = "theme_words";

/// Which convention names the settings file's directory.
///
/// This is the one place a platform difference is encoded, and it encodes
/// *where a file lives* — not how two paths compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    MacOs,
    Xdg,
}

/// Where the settings file lives, with the environment passed in rather than
/// read — which is what lets both rows of the table be asserted on either
/// runner without a test reaching the real directory.
pub(crate) fn settings_file(
    platform: Platform,
    home: &Path,
    xdg_config_home: Option<&Path>,
) -> PathBuf {
    match platform {
        Platform::MacOs => home
            .join("Library")
            .join("Application Support")
            .join("Cellworks")
            .join("settings.toml"),
        Platform::Xdg => xdg_config_home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".config"))
            .join("cellworks")
            .join("settings.toml"),
    }
}

/// What one settings file added, and what it could not.
#[derive(Debug, Default)]
pub(crate) struct AddedFolders {
    /// The canonical path of every entry that resolved to a readable
    /// directory.
    pub(crate) folders: Vec<PathBuf>,
    /// One event per entry that did not, plus one for a file that could not be
    /// read or parsed at all.
    pub(crate) events: Vec<WorkspaceEvent>,
    /// The canonical path of every `[projects."<path>"]` table that resolved,
    /// and the district prefix rule it names.
    pub(crate) district_prefixes: Vec<(PathBuf, String)>,
    /// The same, and the folders, relative to the project, it says implement
    /// each bounded context.
    pub(crate) contexts: Vec<(PathBuf, BTreeMap<String, Vec<PathBuf>>)>,
    /// Each `[hosts."<name>"]` table that named a safe host, and the remote
    /// projects it lists, exactly as the settings file wrote them — never
    /// resolved, never canonicalized (requirement 3: a remote project is never
    /// read as a local folder).
    pub(crate) remote: Vec<(String, Vec<PathBuf>)>,
    /// Whether `[launcher] theme_words = false` switched the launcher's theme
    /// words off (STORY-083, requirement 6): true only when the literal
    /// boolean `false` sits there. A missing `[launcher]` table, a missing
    /// key, the literal `true`, or a value of another type all leave this
    /// `false` — theme words stay on. `Default`'s `false` already matches
    /// this for an absent or unreadable settings file.
    pub(crate) theme_words_off: bool,
    /// `[projects] folders`, expanded, when the file names any.
    pub(crate) project_folders: Vec<PathBuf>,
}

/// Reads the folders `settings_file` adds.
///
/// An absent file means no added folders and is not an error. A file that
/// cannot be read or parsed is reported and adds nothing; the projects found
/// under the projects folder are unaffected.
pub(crate) fn read(settings_file: &Path) -> AddedFolders {
    let mut added = AddedFolders::default();

    let text = match fs::read_to_string(settings_file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return added,
        Err(error) => {
            added.events.push(unreadable(settings_file, &error));
            return added;
        }
    };

    let table = match text.parse::<toml::Table>() {
        Ok(table) => table,
        Err(error) => {
            added.events.push(unreadable(settings_file, &error));
            return added;
        }
    };

    // STORY-083 requirement 6: only the literal boolean `false` under
    // `[launcher] theme_words` turns theme words off — a missing table, a
    // missing key, `true` and a value of another type all leave them on.
    added.theme_words_off = table
        .get(LAUNCHER)
        .and_then(toml::Value::as_table)
        .and_then(|launcher| launcher.get(THEME_WORDS))
        .is_some_and(|value| matches!(value, toml::Value::Boolean(false)));

    added.project_folders = table
        .get(PROJECTS)
        .and_then(toml::Value::as_table)
        .and_then(|projects| projects.get("folders"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(crate::settings_store::expand_home)
        .collect();

    // Tolerant: a missing key, a key of the wrong shape, and every key this
    // story does not know are all simply "no added folders from here".
    let entries = table
        .get(ADDED_FOLDERS)
        .and_then(toml::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();

    for entry in entries.iter().filter_map(toml::Value::as_str) {
        match resolve(Path::new(entry)) {
            Ok(canonical) => added.folders.push(canonical),
            Err(reason) => added.events.push(WorkspaceEvent::AddedFolderSkipped {
                path: PathBuf::from(entry),
                reason,
            }),
        }
    }

    // A table whose path does not resolve is ignored: it configures a project
    // that is not there.
    let projects = table.get(PROJECTS).and_then(toml::Value::as_table);
    for (path, settings) in projects.into_iter().flatten() {
        let Ok(canonical) = resolve(Path::new(path)) else {
            continue;
        };
        if let Some(prefix) = settings.get(DISTRICT_PREFIX).and_then(toml::Value::as_str) {
            added
                .district_prefixes
                .push((canonical.clone(), prefix.to_owned()));
        }
        // A context names one folder or a list of them; anything else is
        // not a folder and is left out.
        let contexts: BTreeMap<String, Vec<PathBuf>> = settings
            .get(CONTEXTS)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
            .map(|(context, folders)| {
                let folders = match folders {
                    toml::Value::String(one) => vec![PathBuf::from(one)],
                    toml::Value::Array(many) => many
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .map(PathBuf::from)
                        .collect(),
                    _ => Vec::new(),
                };
                (context.clone(), folders)
            })
            .filter(|(_, folders)| !folders.is_empty())
            .collect();
        if !contexts.is_empty() {
            added.contexts.push((canonical, contexts));
        }
    }

    // A host name that could reach ssh's argument vector is skipped with a
    // notice, never added as a remote host (requirement 2).
    let hosts = table.get(HOSTS).and_then(toml::Value::as_table);
    for (name, settings) in hosts.into_iter().flatten() {
        if let Some(reason) = unsafe_host_name(name) {
            added.events.push(WorkspaceEvent::HostSkipped {
                name: name.clone(),
                reason: reason.to_owned(),
            });
            continue;
        }

        // Read as written: never resolved, never canonicalized, never
        // checked to exist (requirement 3).
        let paths: Vec<PathBuf> = settings
            .get(PROJECTS)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(PathBuf::from)
            .collect();
        added.remote.push((name.clone(), paths));
    }

    added
}

/// Why a host name cannot be trusted to reach ssh safely: an allowlist, not a
/// denylist of what is known to be dangerous. `--` keeps a name shaped like
/// an option out of ssh's own argument parsing (see `hosts::SshProbe`), but
/// ssh then expands the destination for `%h`/`%n` in `ProxyCommand`,
/// `LocalCommand`, `KnownHostsCommand` and `Match exec`, each run through a
/// shell — so a character this list did not think to name is not evidence it
/// is safe. Only letters, digits, `.`, `-` (not leading), `_` and `@` (for a
/// `user@host` form) are let through.
pub(crate) fn unsafe_host_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("the host name is empty")
    } else if name.starts_with('-') {
        Some("the host name starts with -")
    } else if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
    {
        Some("the host name contains a character ssh cannot be trusted with")
    } else {
        None
    }
}

/// The canonical path of an added folder, or why it is not one.
///
/// `~` is not expanded and a relative entry is refused rather than resolved
/// against whatever the working directory happens to be.
fn resolve(entry: &Path) -> Result<PathBuf, String> {
    if !entry.is_absolute() {
        return Err("the path is not absolute".to_owned());
    }

    let canonical = fs::canonicalize(entry).map_err(|error| error.to_string())?;
    let metadata = fs::metadata(&canonical).map_err(|error| error.to_string())?;
    if !metadata.is_dir() {
        return Err("the path is not a directory".to_owned());
    }

    Ok(canonical)
}

fn unreadable(path: &Path, reason: &dyn std::fmt::Display) -> WorkspaceEvent {
    WorkspaceEvent::SettingsUnreadable {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::{TestTree, canonical};

    #[test]
    fn on_macos_the_settings_file_is_in_application_support() {
        let path = settings_file(Platform::MacOs, Path::new("/Users/engineer"), None);

        assert_eq!(
            path,
            Path::new("/Users/engineer/Library/Application Support/Cellworks/settings.toml")
        );
    }

    #[test]
    fn with_xdg_config_home_set_the_settings_file_is_below_it() {
        let path = settings_file(
            Platform::Xdg,
            Path::new("/home/engineer"),
            Some(Path::new("/home/engineer/elsewhere")),
        );

        assert_eq!(
            path,
            Path::new("/home/engineer/elsewhere/cellworks/settings.toml")
        );
    }

    #[test]
    fn without_xdg_config_home_the_settings_file_is_below_dot_config() {
        let path = settings_file(Platform::Xdg, Path::new("/home/engineer"), None);

        assert_eq!(
            path,
            Path::new("/home/engineer/.config/cellworks/settings.toml")
        );
    }

    #[test]
    fn an_absent_settings_file_adds_nothing_and_is_not_an_error() {
        let tree = TestTree::new();

        let added = read(&tree.sources().settings_file);

        assert!(added.folders.is_empty());
        assert!(added.events.is_empty());
    }

    #[test]
    fn an_entry_that_is_not_a_readable_directory_is_skipped_and_reported() {
        let tree = TestTree::new();
        let work = tree.plain_folder("work/infra");
        let regular_file = tree.file("work/notes.txt", "a file, not a folder\n");
        let absent = tree.path().join("work/gone");
        tree.file(
            "settings.toml",
            &format!(
                "added_folders = [\n  \"{}\",\n  \"{}\",\n  \"relative/path\",\n  \"{}\",\n]\n",
                absent.display(),
                regular_file.display(),
                work.display(),
            ),
        );

        let added = read(&tree.sources().settings_file);

        assert_eq!(added.folders, vec![canonical(&work)]);
        let skipped: Vec<&PathBuf> = added
            .events
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::AddedFolderSkipped { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(
            skipped,
            vec![&absent, &regular_file, &PathBuf::from("relative/path")],
            "each entry that did not resolve is reported, naming itself"
        );
        assert_eq!(added.events.len(), 3, "and nothing else is reported");
    }

    #[test]
    fn a_settings_file_that_cannot_be_parsed_is_reported() {
        let tree = TestTree::new();
        let settings = tree.file("settings.toml", "added_folders = [\n");

        let added = read(&settings);

        assert!(added.folders.is_empty());
        assert!(
            matches!(
                added.events.as_slice(),
                [WorkspaceEvent::SettingsUnreadable { path, .. }] if path == &settings
            ),
            "expected one SettingsUnreadable naming the file, got {:?}",
            added.events
        );
    }

    #[test]
    fn a_key_this_story_does_not_understand_is_ignored_rather_than_rejected() {
        let tree = TestTree::new();
        let work = tree.plain_folder("work/infra");
        let settings = tree.file(
            "settings.toml",
            &format!(
                "theme = \"dark\"\nadded_folders = [\"{}\"]\n\n[window]\nwidth = 1280\n",
                work.display()
            ),
        );

        let added = read(&settings);

        assert_eq!(added.folders, vec![canonical(&work)]);
        assert!(added.events.is_empty(), "{:?}", added.events);
    }

    #[test]
    fn a_project_table_names_that_projects_district_prefix() {
        let tree = TestTree::new();
        let shop = tree.plain_folder("work/shop");
        let settings = tree.file(
            "settings.toml",
            &format!(
                "[projects.\"{}\"]\ndistrict_prefix = \"none\"\n\n\
                 [projects.\"/nowhere/at/all\"]\ndistrict_prefix = \"none\"\n",
                shop.display()
            ),
        );

        let added = read(&settings);

        assert_eq!(
            added.district_prefixes,
            vec![(canonical(&shop), "none".to_owned())],
            "the table that resolves is read, the one that does not is ignored"
        );
        assert!(added.events.is_empty(), "{:?}", added.events);
    }

    #[test]
    fn a_project_table_names_the_folders_of_each_bounded_context() {
        let tree = TestTree::new();
        let shop = tree.plain_folder("work/shop");
        let settings = tree.file(
            "settings.toml",
            &format!(
                "[projects.\"{}\".contexts]\nPricing = [\"crates/catalog\", \"crates/discounts\"]\n\
                 Ordering = \"crates/orders\"\nBroken = 3\n",
                shop.display()
            ),
        );

        let added = read(&settings);

        let contexts = BTreeMap::from([
            ("Ordering".to_owned(), vec![PathBuf::from("crates/orders")]),
            (
                "Pricing".to_owned(),
                vec![
                    PathBuf::from("crates/catalog"),
                    PathBuf::from("crates/discounts"),
                ],
            ),
        ]);
        assert_eq!(added.contexts, vec![(canonical(&shop), contexts)]);
        assert!(added.district_prefixes.is_empty());
    }

    #[test]
    fn a_non_string_entry_is_ignored_rather_than_rejected() {
        let tree = TestTree::new();
        let work = tree.plain_folder("work/infra");
        let settings = tree.file(
            "settings.toml",
            &format!("added_folders = [17, \"{}\"]\n", work.display()),
        );

        let added = read(&settings);

        assert_eq!(added.folders, vec![canonical(&work)]);
        assert!(added.events.is_empty(), "{:?}", added.events);
    }

    /// STORY-078, requirement 2: a `[hosts]` table names a remote host and
    /// the remote projects on it, read as written and never canonicalized —
    /// a remote project is never read as a local folder.
    #[test]
    fn hosts_in_the_settings_file_become_remote_projects() {
        let tree = TestTree::new();
        let settings = tree.file(
            "settings.toml",
            "[hosts.\"az.wsl\"]\nprojects = [\"~/work/api\"]\n",
        );

        let added = read(&settings);

        assert_eq!(
            added.remote,
            vec![("az.wsl".to_owned(), vec![PathBuf::from("~/work/api")])]
        );
        assert!(added.events.is_empty(), "{:?}", added.events);
    }

    /// STORY-078, requirement 2: a host name that could be read as an ssh
    /// option is skipped with a notice, rather than ever reaching ssh's
    /// argument vector.
    #[test]
    fn a_host_named_like_an_option_is_skipped() {
        let tree = TestTree::new();
        let settings = tree.file(
            "settings.toml",
            "[hosts.\"-oProxyCommand=evil\"]\nprojects = [\"~/work/api\"]\n",
        );

        let added = read(&settings);

        assert!(added.remote.is_empty(), "{:?}", added.remote);
        assert!(
            matches!(
                added.events.as_slice(),
                [WorkspaceEvent::HostSkipped { name, .. }] if name == "-oProxyCommand=evil"
            ),
            "expected one HostSkipped naming the host, got {:?}",
            added.events
        );
    }

    /// STORY-083, requirement 6: only the literal boolean `false` under
    /// `[launcher] theme_words` switches theme words off. Another type, the
    /// literal `true`, a missing `[launcher]` table and a missing settings
    /// file all leave them on.
    #[test]
    fn only_the_literal_false_under_launcher_theme_words_turns_them_off() {
        let tree = TestTree::new();

        let off = tree.file("off/settings.toml", "[launcher]\ntheme_words = false\n");
        assert!(read(&off).theme_words_off, "the literal false turns it off");

        let on_true = tree.file("on-true/settings.toml", "[launcher]\ntheme_words = true\n");
        assert!(
            !read(&on_true).theme_words_off,
            "true leaves theme words on"
        );

        let on_string = tree.file(
            "on-string/settings.toml",
            "[launcher]\ntheme_words = \"nope\"\n",
        );
        assert!(
            !read(&on_string).theme_words_off,
            "a value of the wrong type leaves theme words on"
        );

        let no_table = tree.file("no-table/settings.toml", "added_folders = []\n");
        assert!(
            !read(&no_table).theme_words_off,
            "no [launcher] table at all leaves theme words on"
        );

        let absent = tree.path().join("absent/settings.toml");
        assert!(
            !read(&absent).theme_words_off,
            "no settings file at all leaves theme words on"
        );
    }
}
