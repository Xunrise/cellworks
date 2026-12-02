//! Reading a remote project: the files are streamed over ssh into memory
//! through the host's `cellworks-remote` helper, analysed here and dropped
//! when the read ends. Nothing of the project is written to this disk.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use cellworks_code_analysis::{CodeAnalysisEvent, MemoryFiles, load_from};
use cellworks_map::PrefixRule;
use cellworks_workspace::{BrowseEvent, HELPER_VERSION, RemoteHost, SetupStep};

/// Reads the project at `path` on `host` on a thread of its own and reports
/// through the same events a local read does. A failed snapshot is reported
/// as the project's folder being skipped, with the error as the reason.
pub fn start_read(
    remote: Arc<dyn RemoteHost>,
    host: String,
    path: PathBuf,
    name: String,
    prefix: &'static PrefixRule,
) -> Receiver<CodeAnalysisEvent> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let events = match remote.snapshot(&host, &path.to_string_lossy()) {
            Ok(files) => {
                let files = MemoryFiles::new(files);
                // The bytes are dropped with `files` when this arm ends.
                load_from(&path, &name, prefix, &files, &files, false)
            }
            Err(error) => vec![CodeAnalysisEvent::ProjectFolderSkipped {
                project: path.clone(),
                path,
                reason: error.to_string(),
            }],
        };
        for event in events {
            if sender.send(event).is_err() {
                return;
            }
        }
    });
    receiver
}

/// Lists the folders of `path` on `host` on a thread of its own and reports
/// the answer to `sender`.
pub fn start_list(
    remote: Arc<dyn RemoteHost>,
    host: String,
    path: String,
    sender: Sender<BrowseEvent>,
) {
    std::thread::spawn(move || {
        let result = remote.list(&host, &path);
        // A send that fails is the UI having gone away.
        let _ = sender.send(BrowseEvent::Listed { host, path, result });
    });
}

/// Where the helper binary for a host platform is found: [`bundled_helper`]
/// in the app, a fixture in a test.
pub type HelperFor = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;

/// Installs the helper on `host` on a thread of its own: its platform, the
/// bundled helper for it copied over, the installed version checked. Each
/// step is reported to `sender` as it is done, and a failure ends the
/// sequence with its reason.
pub fn start_setup(
    remote: Arc<dyn RemoteHost>,
    helper: Arc<HelperFor>,
    host: String,
    sender: Sender<BrowseEvent>,
) {
    std::thread::spawn(move || {
        let step = |step| {
            let _ = sender.send(BrowseEvent::Setup {
                host: host.clone(),
                step,
            });
        };
        let outcome = (|| -> Result<(), String> {
            let platform = remote.platform(&host).map_err(|error| error.to_string())?;
            step(SetupStep::Platform(platform.clone()));
            let path =
                helper(&platform).ok_or_else(|| format!("no helper is bundled for {platform}"))?;
            let bytes = std::fs::read(&path)
                .map_err(|error| format!("the bundled helper cannot be read: {error}"))?;
            step(SetupStep::Copying {
                kib: bytes.len().div_ceil(1024),
            });
            remote
                .install(&host, &bytes)
                .map_err(|error| error.to_string())?;
            step(SetupStep::Copied);
            let version = remote.version(&host).map_err(|error| error.to_string())?;
            if version != HELPER_VERSION {
                return Err(format!(
                    "the installed helper reports version {version}, version {} is needed",
                    HELPER_VERSION
                ));
            }
            step(SetupStep::Verified(version));
            Ok(())
        })();
        if let Err(reason) = outcome {
            let _ = sender.send(BrowseEvent::SetupFailed { host, reason });
        }
    });
}

/// The Rust target of the helper for a host whose `uname -sm` said
/// `platform`, `None` for a platform no helper is built for.
pub fn helper_target(platform: &str) -> Option<&'static str> {
    match platform.split_whitespace().collect::<Vec<_>>()[..] {
        ["Linux", "x86_64"] => Some("x86_64-unknown-linux-musl"),
        ["Linux", "aarch64" | "arm64"] => Some("aarch64-unknown-linux-musl"),
        _ => None,
    }
}

/// The helper binary bundled for a host whose `uname -sm` said `platform`:
/// in the app at `Contents/Resources/remote/<target>/cellworks-remote`, else,
/// when running from a build, in the repository's `target/<target>/release`.
/// `None` when no helper is built for the platform or none is found.
pub fn bundled_helper(platform: &str) -> Option<PathBuf> {
    let target = helper_target(platform)?;
    let bundled = std::env::current_exe().ok().and_then(|exe| {
        Some(
            exe.parent()?
                .parent()?
                .join("Resources/remote")
                .join(target)
                .join("cellworks-remote"),
        )
    });
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(target)
        .join("release/cellworks-remote");
    [bundled, Some(built)]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_x86_64_and_aarch64_have_a_helper_target_and_nothing_else_does() {
        assert_eq!(
            helper_target("Linux x86_64"),
            Some("x86_64-unknown-linux-musl")
        );
        assert_eq!(
            helper_target("Linux aarch64\n"),
            Some("aarch64-unknown-linux-musl")
        );
        assert_eq!(helper_target("Darwin arm64"), None);
        assert_eq!(helper_target("Linux riscv64"), None);
        assert_eq!(bundled_helper("FreeBSD amd64"), None);
    }
}
