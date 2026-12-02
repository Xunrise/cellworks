//! Remote projects open read-only over ssh: a project on a connected host
//! opens from the launcher (button, double-click, Enter) and is mapped from a
//! snapshot the host's helper streams; a host that is not connected keeps its
//! projects disabled; opening writes no file on this machine; a failing host
//! shows why and never panics.
//!
//! Run headless through `cellworks::draw` and `egui_kittest`, with a fake
//! [`RemoteHost`] serving an in-memory tree, so no test here runs ssh.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cellworks::app::CellworksApp;
use cellworks::opened::ProjectState;
use cellworks_code_analysis::{GitListing, GitUnavailable};
use cellworks_workspace::{
    HELPER_VERSION, HostProbe, Listing, ListingEntry, RecentStore, RemoteError, RemoteHost,
    ScanState, Sources, Universe, scan,
};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const HOST: &str = "az.wsl";
const PROJECT: &str = "/home/me/remote-proj-xyz";

/// A git that is never asked for a remote project and knows no local one.
struct NoGit;

impl GitListing for NoGit {
    fn visible_files(&self, _: &Path) -> Result<Vec<PathBuf>, GitUnavailable> {
        Err(GitUnavailable("no git in this test".to_owned()))
    }
}

struct FakeProbe(bool);

impl HostProbe for FakeProbe {
    fn connected(&self, _: &str) -> bool {
        self.0
    }
}

/// A host serving one project tree and a folder tree from memory, or failing
/// with `error`. Folder listings need the helper to be installed.
struct FakeRemote {
    tree: Vec<(PathBuf, Vec<u8>)>,
    error: Option<RemoteError>,
    snapshots: Mutex<Vec<(String, String)>>,
    /// Canonical folder to its subfolders, each marked when a repository.
    folders: BTreeMap<&'static str, Vec<(&'static str, bool)>>,
    helper_installed: Mutex<bool>,
    /// What reading a project fails with, while listing folders works.
    snapshot_error: Option<RemoteError>,
}

impl FakeRemote {
    fn serving() -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            tree: vec![
                (
                    PathBuf::from("Cargo.toml"),
                    b"[package]\nname = \"remote\"\n".to_vec(),
                ),
                (
                    PathBuf::from("src/lib.rs"),
                    b"pub fn price() -> u32 {\n    1\n}\n".to_vec(),
                ),
                (PathBuf::from("docs/a b.md"), b"# Title\n\ntext\n".to_vec()),
            ],
            error: None,
            snapshots: Mutex::new(Vec::new()),
            folders: BTreeMap::from([
                ("/home/me", vec![("my repo", true), ("work", false)]),
                ("/home/me/work", vec![("deep", true)]),
            ]),
            helper_installed: Mutex::new(true),
            snapshot_error: None,
        })
    }

    /// A host whose folders list but whose projects cannot be read.
    fn unreadable() -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            snapshot_error: Some(RemoteError::Failed("permission denied".to_owned())),
            ..Arc::try_unwrap(FakeRemote::serving())
                .ok()
                .expect("a fresh fake")
        })
    }

    /// [`FakeRemote::serving`] on a host without the helper.
    fn without_helper() -> Arc<FakeRemote> {
        let remote = FakeRemote::serving();
        *remote.helper_installed.lock().unwrap() = false;
        remote
    }

    fn failing(error: RemoteError) -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            tree: Vec::new(),
            error: Some(error),
            snapshots: Mutex::new(Vec::new()),
            folders: BTreeMap::new(),
            helper_installed: Mutex::new(true),
            snapshot_error: None,
        })
    }
}

impl RemoteHost for FakeRemote {
    fn snapshot(&self, host: &str, path: &str) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoteError> {
        self.snapshots
            .lock()
            .unwrap()
            .push((host.to_owned(), path.to_owned()));
        match self.error.as_ref().or(self.snapshot_error.as_ref()) {
            Some(error) => Err(error.clone()),
            None => Ok(self.tree.clone()),
        }
    }

    fn list(&self, _: &str, path: &str) -> Result<Listing, RemoteError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if !*self.helper_installed.lock().unwrap() {
            return Err(RemoteError::HelperMissing);
        }
        let canonical = if path == "~" { "/home/me" } else { path };
        let entries = self
            .folders
            .get(canonical)
            .ok_or(RemoteError::PathMissing)?;
        Ok(Listing {
            path: PathBuf::from(canonical),
            entries: entries
                .iter()
                .map(|(name, is_repository)| ListingEntry {
                    name: (*name).to_owned(),
                    is_repository: *is_repository,
                })
                .collect(),
        })
    }

    fn platform(&self, _: &str) -> Result<String, RemoteError> {
        Ok("Linux x86_64".to_owned())
    }

    fn install(&self, _: &str, bytes: &[u8]) -> Result<(), RemoteError> {
        assert_eq!(bytes, b"helper bytes");
        *self.helper_installed.lock().unwrap() = true;
        Ok(())
    }

    fn version(&self, _: &str) -> Result<u32, RemoteError> {
        Ok(HELPER_VERSION)
    }
}

/// A temporary home with a settings file naming one remote project on
/// [`HOST`], and a folder of its own for the recent file, so the only thing
/// Cellworks may write under `home` is nothing at all.
struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    state: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().expect("a temporary home directory");
        let home = fs::canonicalize(dir.path()).expect("the temporary directory resolves");
        fs::create_dir_all(home.join("Projects")).expect("create Projects");
        fs::write(
            home.join("settings.toml"),
            format!(
                "[launcher]\ntheme_words = false\n\n[hosts.\"{HOST}\"]\nprojects = [\"{PROJECT}\"]\n"
            ),
        )
        .expect("write the settings file");
        Fixture {
            _dir: dir,
            home,
            state: tempfile::tempdir().expect("a state directory"),
        }
    }

    fn sources(&self) -> Sources {
        Sources {
            projects_folder: self.home.join("Projects"),
            settings_file: self.home.join("settings.toml"),
        }
    }

    /// Adds `path` to the host's kept projects in the settings file.
    fn keep(&self, path: &str) {
        let file = self.home.join("settings.toml");
        let text = fs::read_to_string(&file).expect("the settings file");
        fs::write(
            file,
            text.replace(
                &format!("projects = [\"{PROJECT}\"]"),
                &format!("projects = [\"{PROJECT}\", \"{path}\"]"),
            ),
        )
        .expect("write the settings file");
    }

    /// Every path below `home`, sorted.
    fn files(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                out.push(entry.path());
                if entry.path().is_dir() {
                    walk(&entry.path(), out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.home, &mut out);
        out.sort();
        out
    }
}

fn app(fixture: &Fixture, connected: bool, remote: Arc<dyn RemoteHost>) -> CellworksApp {
    let sources = fixture.sources();
    let universe = Universe::scanning(&sources);
    let (sender, receiver) = mpsc::channel();
    for event in scan(&sources) {
        sender.send(event).expect("the app is listening");
    }
    drop(sender);

    let mut app = CellworksApp::over(universe, receiver)
        .with_git(Arc::new(NoGit))
        .with_probe(Arc::new(FakeProbe(connected)))
        .with_remote(remote)
        .with_sources(sources)
        .with_helper_for({
            let helper = fixture.state.path().join("cellworks-remote");
            fs::write(&helper, b"helper bytes").expect("write the fixture helper");
            move |platform| (platform == "Linux x86_64").then(|| helper.clone())
        })
        .with_home(fixture.home.clone())
        .with_recent(RecentStore::at(fixture.state.path().join("recent")));
    for _ in 0..50 {
        app.apply_pending();
        std::thread::sleep(Duration::from_millis(2));
    }
    app
}

fn harness(app: CellworksApp) -> Harness<'static, CellworksApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(|ui, app: &mut CellworksApp| cellworks::draw(ui, app), app);
    harness.run();
    harness
}

/// Frames until the opened project has left `Reading`, up to five seconds.
fn read(harness: &mut Harness<'_, CellworksApp>) {
    let started = Instant::now();
    loop {
        harness.state_mut().apply_pending();
        harness.run();
        let reading = harness
            .state()
            .opened()
            .is_none_or(|opened| matches!(opened.state(), ProjectState::Reading));
        if !reading {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the read never ended"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn mapped(harness: &Harness<'_, CellworksApp>) -> bool {
    harness
        .state()
        .opened()
        .is_some_and(|opened| matches!(opened.state(), ProjectState::Mapped(_)))
}

fn labels(harness: &Harness<'_, CellworksApp>) -> Vec<String> {
    let root = harness.root();
    std::iter::once(root)
        .chain(root.children_recursive())
        .filter_map(|node| {
            let node = node.accesskit_node();
            match node.role() {
                Role::Label => node.value().map(|text| text.to_string()),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn a_connected_remote_project_opens_with_the_open_button() {
    let fixture = Fixture::new();
    let remote = FakeRemote::serving();
    let mut harness = harness(app(&fixture, true, remote.clone()));

    harness.get_by_label("remote-proj-xyz").click_accesskit();
    harness.run();
    harness.get_by_label("Open project").click_accesskit();
    read(&mut harness);

    assert!(mapped(&harness), "the snapshot is mapped");
    assert_eq!(
        remote.snapshots.lock().unwrap().as_slice(),
        [(HOST.to_owned(), PROJECT.to_owned())]
    );
}

#[test]
fn a_connected_remote_project_opens_on_double_click() {
    let fixture = Fixture::new();
    let mut harness = harness(app(&fixture, true, FakeRemote::serving()));

    let row = harness.get_by_label("remote-proj-xyz");
    row.click();
    row.click();
    read(&mut harness);

    assert!(mapped(&harness));
}

#[test]
fn a_connected_remote_project_opens_on_enter() {
    let fixture = Fixture::new();
    let mut harness = harness(app(&fixture, true, FakeRemote::serving()));

    harness.get_by_label("remote-proj-xyz").click_accesskit();
    harness.run();
    harness.key_press(Key::Enter);
    read(&mut harness);

    assert!(mapped(&harness));
}

#[test]
fn a_remote_project_on_a_host_that_is_not_connected_stays_disabled() {
    let fixture = Fixture::new();
    let remote = FakeRemote::serving();
    let mut harness = harness(app(&fixture, false, remote.clone()));

    let row = harness.get_by_label("remote-proj-xyz");
    row.click();
    row.click();
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();

    assert!(
        harness
            .get_by_label("Connect the host first")
            .accesskit_node()
            .is_disabled()
    );
    assert!(harness.state().opened().is_none());
    assert!(remote.snapshots.lock().unwrap().is_empty());
}

#[test]
fn opening_a_remote_project_writes_no_file_on_this_machine() {
    let fixture = Fixture::new();
    let before = fixture.files();
    let temporary = |marker: &str| {
        fs::read_dir(std::env::temp_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(marker))
            .count()
    };
    let temporary_before = temporary("remote-proj-xyz");
    let mut harness = harness(app(&fixture, true, FakeRemote::serving()));

    harness.get_by_label("remote-proj-xyz").click_accesskit();
    harness.run();
    harness.get_by_label("Open project").click_accesskit();
    read(&mut harness);

    assert!(mapped(&harness));
    assert_eq!(fixture.files(), before, "nothing is written under home");
    assert_eq!(temporary("remote-proj-xyz"), temporary_before);
}

#[test]
fn an_unreachable_host_shows_why_and_does_not_panic() {
    for error in [
        RemoteError::Unreachable,
        RemoteError::HelperMissing,
        RemoteError::PathMissing,
        RemoteError::HelperOutdated {
            found: 2,
            wanted: 1,
        },
    ] {
        let fixture = Fixture::new();
        let mut harness = harness(app(&fixture, true, FakeRemote::failing(error.clone())));

        harness.get_by_label("remote-proj-xyz").click_accesskit();
        harness.run();
        harness.get_by_label("Open project").click_accesskit();
        let started = Instant::now();
        while harness
            .state()
            .opened()
            .is_none_or(|opened| opened.notices().is_empty())
        {
            harness.state_mut().apply_pending();
            harness.run();
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "no notice for {error:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        harness.run();

        let notices = format!("{:?}", harness.state().opened().unwrap().notices());
        assert!(notices.contains(&error.to_string()), "{notices}");
        assert!(!mapped(&harness));
        let shown = labels(&harness).join("\n");
        assert!(shown.contains(&error.to_string()), "{shown}");
    }
}

// ------------------------------------------------------------ the browser

/// Frames until `done` holds, up to five seconds; the fakes answer at once.
fn until(
    harness: &mut Harness<'_, CellworksApp>,
    what: &str,
    done: impl Fn(&Harness<'_, CellworksApp>) -> bool,
) {
    let started = Instant::now();
    loop {
        harness.state_mut().apply_pending();
        harness.run();
        if done(harness) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "never saw: {what}: {:?}",
            labels(harness)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn shows(harness: &Harness<'_, CellworksApp>, text: &str) -> bool {
    labels(harness).iter().any(|label| label == text)
}

/// Clicks into the search box and types `text` letter by letter.
fn type_search(harness: &mut Harness<'_, CellworksApp>, text: &str) {
    harness.get_by_role(Role::TextInput).click();
    harness.run();
    for letter in text.chars() {
        harness
            .input_mut()
            .events
            .push(egui::Event::Text(letter.to_string()));
    }
    harness.run();
}

fn browsing(fixture: &Fixture, remote: Arc<FakeRemote>) -> Harness<'static, CellworksApp> {
    let mut harness = harness(app(fixture, true, remote));
    type_search(&mut harness, &format!("{HOST}:"));
    harness
}

fn settings_projects(fixture: &Fixture) -> Vec<String> {
    let text = fs::read_to_string(fixture.sources().settings_file).expect("the settings file");
    let table: toml::Table = text.parse().expect("the settings parse");
    table["hosts"][HOST]["projects"]
        .as_array()
        .expect("the host's projects")
        .iter()
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn typing_the_host_and_a_colon_lists_its_home_folders() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());

    until(&mut harness, "the home folders", |h| shows(h, "my repo"));

    assert!(shows(&harness, "work"));
    assert!(
        shows(&harness, "2 folders · 1 repo"),
        "{:?}",
        labels(&harness)
    );
    assert!(
        !shows(&harness, "remote-proj-xyz"),
        "the project list gives way to the folders"
    );
}

#[test]
fn right_goes_into_the_selected_folder_and_left_goes_up() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    harness.key_press(Key::ArrowDown);
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::ArrowRight);
    until(&mut harness, "work's folders", |h| shows(h, "deep"));
    assert!(!shows(&harness, "my repo"));

    harness.key_press(Key::ArrowLeft);
    until(&mut harness, "home again", |h| shows(h, "my repo"));
}

#[test]
fn enter_opens_the_selected_folder_and_keeps_it_under_its_host() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    harness.key_press(Key::ArrowDown);
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::Enter);
    read(&mut harness);

    assert!(mapped(&harness));
    assert_eq!(
        harness.state().opened().unwrap().project().id.to_string(),
        format!("{HOST}:/home/me/work")
    );
    assert_eq!(settings_projects(&fixture), [PROJECT, "/home/me/work"]);
    until(&mut harness, "the rescan", |h| {
        matches!(h.state().universe().scan(), ScanState::Reported(projects)
            if projects.iter().any(|p| p.id.to_string() == format!("{HOST}:/home/me/work")))
    });
}

#[test]
fn a_kept_folder_shows_as_kept_in_the_browser() {
    let fixture = Fixture::new();
    fixture.keep("/home/me/work");
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    assert!(shows(&harness, "✓ kept"), "{:?}", labels(&harness));
}

#[test]
fn a_missing_helper_offers_setup_and_the_listing_follows_it() {
    let fixture = Fixture::new();
    let remote = FakeRemote::without_helper();
    let mut harness = browsing(&fixture, remote.clone());
    until(&mut harness, "the helper box", |h| {
        shows(h, "▲ HELPER NOT ON AZ.WSL")
    });

    harness.get_by_label("Set up helper").click_accesskit();
    until(&mut harness, "the listing after setup", |h| {
        shows(h, "my repo")
    });

    assert!(*remote.helper_installed.lock().unwrap());
}

#[test]
fn escape_returns_to_the_project_list() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    harness.key_press(Key::Escape);
    until(&mut harness, "the project list", |h| {
        shows(h, "remote-proj-xyz")
    });
    assert!(!shows(&harness, "my repo"));
}

#[test]
fn a_failing_listing_shows_its_error_and_does_not_panic() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::failing(RemoteError::Unreachable));
    let shown = RemoteError::Unreachable.to_string();
    until(&mut harness, "the error", |h| shows(h, &shown));
}

#[test]
fn a_folder_that_cannot_be_kept_still_opens_and_is_noted() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));
    fs::write(fixture.sources().settings_file, "not [toml").expect("garble the settings");

    harness.key_press(Key::ArrowDown);
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::Enter);
    read(&mut harness);

    assert!(mapped(&harness), "the folder opens anyway");
    let notices = harness.state().universe().notices();
    assert!(
        notices.iter().any(
            |notice| notice.kind == cellworks_workspace::NoticeKind::FolderNotKept
                && notice.path == Path::new(&format!("{HOST}:/home/me/work"))
        ),
        "{notices:?}"
    );
    assert_eq!(
        fs::read_to_string(fixture.sources().settings_file).unwrap(),
        "not [toml",
        "a garbled settings file is never overwritten"
    );
}

#[test]
fn a_filter_selects_its_first_match_and_enter_opens_it() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    for letter in "wor".chars() {
        harness
            .input_mut()
            .events
            .push(egui::Event::Text(letter.to_string()));
    }
    harness.run();
    harness.key_press(Key::Enter);
    read(&mut harness);

    assert_eq!(
        harness.state().opened().unwrap().project().id.to_string(),
        format!("{HOST}:/home/me/work"),
        "the one match opens, not the folder shown"
    );
}

#[test]
fn enter_with_a_filter_that_matches_nothing_opens_nothing() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::serving());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    for letter in "zzz".chars() {
        harness
            .input_mut()
            .events
            .push(egui::Event::Text(letter.to_string()));
    }
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();

    assert!(harness.state().opened().is_none());
}

#[test]
fn an_outdated_helper_shows_the_out_of_date_box_with_setup() {
    let fixture = Fixture::new();
    let mut harness = browsing(
        &fixture,
        FakeRemote::failing(RemoteError::HelperOutdated {
            found: 2,
            wanted: 1,
        }),
    );

    until(&mut harness, "the out of date box", |h| {
        shows(h, "▲ HELPER OUT OF DATE ON AZ.WSL")
    });
    harness.get_by_label("Set up helper");
}

#[test]
fn a_folder_whose_read_fails_is_not_kept() {
    let fixture = Fixture::new();
    let mut harness = browsing(&fixture, FakeRemote::unreadable());
    until(&mut harness, "the home folders", |h| shows(h, "work"));

    harness.key_press(Key::ArrowDown);
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::Enter);
    let started = Instant::now();
    while harness
        .state()
        .opened()
        .is_none_or(|opened| opened.notices().is_empty())
    {
        harness.state_mut().apply_pending();
        harness.run();
        assert!(started.elapsed() < Duration::from_secs(5), "no notice");
        std::thread::sleep(Duration::from_millis(10));
    }
    harness.state_mut().apply_pending();

    assert_eq!(settings_projects(&fixture), [PROJECT], "nothing was kept");
}
