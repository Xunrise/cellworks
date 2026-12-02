//! Reading a remote project: the files are streamed over ssh into memory
//! through the host's `cellworks-remote` helper, analysed here and dropped
//! when the read ends. Nothing of the project is written to this disk.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use cellworks_code_analysis::{CodeAnalysisEvent, MemoryFiles, load_from};
use cellworks_map::PrefixRule;
use cellworks_workspace::RemoteHost;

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
