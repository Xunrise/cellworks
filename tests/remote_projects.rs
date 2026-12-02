//! Remote projects open read-only over ssh: a project on a connected host
//! opens from the launcher (button, double-click, Enter) and is mapped from a
//! snapshot the host's helper streams; a host that is not connected keeps its
//! projects disabled; opening writes no file on this machine; a failing host
//! shows why and never panics.
//!
//! Run headless through `cellworks::draw` and `egui_kittest`, with a fake
//! [`RemoteHost`] serving an in-memory tree, so no test here runs ssh.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cellworks::app::CellworksApp;
use cellworks::opened::ProjectState;
use cellworks_code_analysis::{GitListing, GitUnavailable};
use cellworks_workspace::{
    HostProbe, Listing, RecentStore, RemoteError, RemoteHost, Sources, Universe, scan,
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

/// A host serving one project tree from memory, or failing with `error`.
struct FakeRemote {
    tree: Vec<(PathBuf, Vec<u8>)>,
    error: Option<RemoteError>,
    snapshots: Mutex<Vec<(String, String)>>,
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
        })
    }

    fn failing(error: RemoteError) -> Arc<FakeRemote> {
        Arc::new(FakeRemote {
            tree: Vec::new(),
            error: Some(error),
            snapshots: Mutex::new(Vec::new()),
        })
    }
}

impl RemoteHost for FakeRemote {
    fn snapshot(&self, host: &str, path: &str) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoteError> {
        self.snapshots
            .lock()
            .unwrap()
            .push((host.to_owned(), path.to_owned()));
        match &self.error {
            Some(error) => Err(error.clone()),
            None => Ok(self.tree.clone()),
        }
    }

    fn list(&self, _: &str, _: &str) -> Result<Listing, RemoteError> {
        Err(RemoteError::Failed("not used here".to_owned()))
    }

    fn platform(&self, _: &str) -> Result<String, RemoteError> {
        Err(RemoteError::Failed("not used here".to_owned()))
    }

    fn install(&self, _: &str, _: &[u8]) -> Result<(), RemoteError> {
        Err(RemoteError::Failed("not used here".to_owned()))
    }

    fn version(&self, _: &str) -> Result<u32, RemoteError> {
        Err(RemoteError::Failed("not used here".to_owned()))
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
