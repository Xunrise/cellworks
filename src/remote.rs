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
