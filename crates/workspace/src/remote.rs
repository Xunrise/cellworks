//! Reading a project and browsing folders on a remote host: the
//! `cellworks-remote` helper run over ssh behind a [`RemoteHost`] trait
//! (ADR-0003). The binary passes [`SshRemote`]; every test passes a fake, so
//! no test here ever spawns `ssh`.
//!
//! The helper is always run as `.local/bin/cellworks-remote`, relative to
//! the home directory ssh starts in, because a non-interactive ssh session
//! does not have `~/.local/bin` on its PATH. Authentication is the user's own
//! ssh configuration (`BatchMode=yes`); Cellworks handles no credentials.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use cellworks_remote::{VERSION, frames};

pub use cellworks_remote::VERSION as HELPER_VERSION;
pub use cellworks_remote::listing::{Entry as ListingEntry, Listing};

use crate::settings::unsafe_host_name;

/// Where the helper lives on the host, relative to its home directory.
pub const HELPER: &str = ".local/bin/cellworks-remote";

/// Why a remote call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteError {
    /// The helper is not installed on the host (exit 127).
    HelperMissing,
    /// The helper is there but does not speak this version; `found` is 0
    /// when it is too old to say.
    HelperOutdated { found: u32, wanted: u32 },
    /// ssh could not reach the host (exit 255).
    Unreachable,
    /// The folder does not exist on the host (exit 4).
    PathMissing,
    /// Anything else, with what the command said.
    Failed(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RemoteError::HelperMissing => {
                write!(f, "cellworks-remote is not installed on this host")
            }
            RemoteError::HelperOutdated { found: 0, wanted } => {
                write!(
                    f,
                    "cellworks-remote on this host is older than version {wanted}"
                )
            }
            RemoteError::HelperOutdated { found, wanted } => write!(
                f,
                "cellworks-remote on this host is version {found}, version {wanted} is needed"
            ),
            RemoteError::Unreachable => write!(
                f,
                "the host cannot be reached over ssh; a host that needs a specific key or user \
                 needs a Host entry in ~/.ssh/config"
            ),
            RemoteError::PathMissing => write!(f, "the folder does not exist on the host"),
            RemoteError::Failed(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for RemoteError {}

/// What Cellworks asks of a remote host. The binary passes [`SshRemote`];
/// every test passes a fake.
pub trait RemoteHost: Send + Sync {
    /// The files of the project at `path`, relative to it, as git shows them.
    fn snapshot(&self, host: &str, path: &str) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoteError>;

    /// The visible subfolders of `path` (`~` for home) and its canonical path.
    fn list(&self, host: &str, path: &str) -> Result<Listing, RemoteError>;

    /// `uname -sm` of the host, for example `Linux x86_64`.
    fn platform(&self, host: &str) -> Result<String, RemoteError>;

    /// Installs `bytes` as the helper, replacing any earlier one atomically.
    fn install(&self, host: &str, bytes: &[u8]) -> Result<(), RemoteError>;

    /// The version the installed helper reports.
    fn version(&self, host: &str) -> Result<u32, RemoteError>;
}

/// [`RemoteHost`] by running `ssh -o BatchMode=yes -o ConnectTimeout=5 --
/// <host> <command>` as a child process.
///
/// The helper's version is checked before the first list or snapshot on a
/// host, and the host remembered as checked for the session, so an older or
/// newer helper is reported rather than used.
#[derive(Default)]
pub struct SshRemote {
    checked: std::sync::Mutex<std::collections::HashSet<String>>,
}

/// `value` in single quotes for the remote shell.
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `Ok` when a helper reporting `found` is the one this app speaks.
fn check_version(found: u32) -> Result<(), RemoteError> {
    if found == VERSION {
        Ok(())
    } else {
        Err(RemoteError::HelperOutdated {
            found,
            wanted: VERSION,
        })
    }
}

impl SshRemote {
    /// Checks the helper's version on `host` once per session.
    fn ensure_version(&self, host: &str) -> Result<(), RemoteError> {
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        if checked.contains(host) {
            return Ok(());
        }
        check_version(self.version(host)?)?;
        checked.insert(host.to_owned());
        Ok(())
    }

    /// The child process running `remote_command` on `host`, or `None` for a
    /// host name that is not safe to hand to ssh.
    fn command(host: &str, remote_command: &str) -> Option<Command> {
        if unsafe_host_name(host).is_some() {
            return None;
        }
        let mut command = Command::new("ssh");
        command
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "--"])
            .arg(host)
            .arg(remote_command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Some(command)
    }

    fn helper(arguments: &str) -> String {
        format!("{HELPER} {arguments}")
    }

    fn snapshot_command(path: &str) -> String {
        Self::helper(&format!("snapshot {}", quoted(path)))
    }

    fn list_command(path: &str) -> String {
        Self::helper(&format!("ls {}", quoted(path)))
    }

    fn install_command() -> String {
        format!(
            "mkdir -p .local/bin && cat > {HELPER}.new && chmod +x {HELPER}.new && mv {HELPER}.new {HELPER}"
        )
    }

    fn run(host: &str, remote_command: &str, input: &[u8]) -> Result<Vec<u8>, RemoteError> {
        let mut command = Self::command(host, remote_command)
            .ok_or_else(|| RemoteError::Failed(format!("{host} is not a usable host name")))?;
        if !input.is_empty() {
            command.stdin(Stdio::piped());
        }
        let mut child = command
            .spawn()
            .map_err(|error| RemoteError::Failed(format!("ssh could not run: {error}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            // A write that fails is ssh having ended; its exit code says why.
            let _ = stdin.write_all(input);
        }
        let output = child
            .wait_with_output()
            .map_err(|error| RemoteError::Failed(error.to_string()))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(classify(
                output.status.code(),
                &String::from_utf8_lossy(&output.stderr),
            ))
        }
    }
}

/// The error an exit code and what the command wrote mean.
fn classify(code: Option<i32>, stderr: &str) -> RemoteError {
    match code {
        Some(127) => RemoteError::HelperMissing,
        // The helper's usage exit: it does not know the command asked.
        Some(2) => RemoteError::HelperOutdated {
            found: 0,
            wanted: VERSION,
        },
        Some(255) => RemoteError::Unreachable,
        Some(4) => RemoteError::PathMissing,
        _ => RemoteError::Failed(stderr.trim().to_owned()),
    }
}

impl RemoteHost for SshRemote {
    fn snapshot(&self, host: &str, path: &str) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoteError> {
        self.ensure_version(host)?;
        let bytes = Self::run(host, &Self::snapshot_command(path), &[])?;
        frames::read(&bytes).map_err(RemoteError::Failed)
    }

    fn list(&self, host: &str, path: &str) -> Result<Listing, RemoteError> {
        self.ensure_version(host)?;
        let bytes = Self::run(host, &Self::list_command(path), &[])?;
        cellworks_remote::listing::parse(&String::from_utf8_lossy(&bytes))
            .map_err(RemoteError::Failed)
    }

    fn platform(&self, host: &str) -> Result<String, RemoteError> {
        let bytes = Self::run(host, "uname -sm", &[])?;
        Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
    }

    fn install(&self, host: &str, bytes: &[u8]) -> Result<(), RemoteError> {
        self.checked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(host);
        Self::run(host, &Self::install_command(), bytes).map(drop)
    }

    fn version(&self, host: &str) -> Result<u32, RemoteError> {
        let bytes = Self::run(host, &Self::helper("--version"), &[])?;
        String::from_utf8_lossy(&bytes)
            .split_whitespace()
            .last()
            .and_then(|version| version.parse().ok())
            .ok_or_else(|| RemoteError::Failed("the helper's version is unreadable".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn a_remote_command_puts_the_host_after_the_options_and_double_dash() {
        let command = SshRemote::command("az.wsl", "uname -sm").unwrap();

        assert_eq!(command.get_program(), "ssh");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                "--",
                "az.wsl",
                "uname -sm"
            ]
            .map(OsStr::new)
        );
    }

    #[test]
    fn an_unsafe_host_name_never_reaches_ssh() {
        assert!(SshRemote::command("-oProxyCommand=x", "true").is_none());
        assert!(SshRemote::command("a b", "true").is_none());
        assert!(SshRemote::command("", "true").is_none());
        assert!(matches!(
            SshRemote::default().platform("-x"),
            Err(RemoteError::Failed(_))
        ));
    }

    #[test]
    fn every_path_is_single_quoted_for_the_remote_shell() {
        assert_eq!(
            SshRemote::snapshot_command("/home/me/10.2 BMP's"),
            ".local/bin/cellworks-remote snapshot '/home/me/10.2 BMP'\\''s'"
        );
        assert_eq!(
            SshRemote::list_command("~"),
            ".local/bin/cellworks-remote ls '~'"
        );
        assert_eq!(
            SshRemote::list_command("$(rm -rf x); a"),
            ".local/bin/cellworks-remote ls '$(rm -rf x); a'"
        );
    }

    #[test]
    fn the_helper_is_installed_next_to_itself_then_moved_into_place() {
        assert_eq!(
            SshRemote::install_command(),
            "mkdir -p .local/bin && cat > .local/bin/cellworks-remote.new \
             && chmod +x .local/bin/cellworks-remote.new \
             && mv .local/bin/cellworks-remote.new .local/bin/cellworks-remote"
        );
    }

    #[test]
    fn exit_codes_map_to_errors() {
        assert_eq!(classify(Some(127), ""), RemoteError::HelperMissing);
        assert_eq!(
            classify(Some(2), ""),
            RemoteError::HelperOutdated {
                found: 0,
                wanted: VERSION
            }
        );
        assert_eq!(classify(Some(255), ""), RemoteError::Unreachable);
        assert_eq!(classify(Some(4), ""), RemoteError::PathMissing);
        assert_eq!(
            classify(Some(1), " boom\n"),
            RemoteError::Failed("boom".to_owned())
        );
        assert_eq!(classify(None, ""), RemoteError::Failed(String::new()));
    }

    #[test]
    fn only_the_helper_version_this_app_speaks_is_accepted() {
        assert_eq!(check_version(VERSION), Ok(()));
        assert_eq!(
            check_version(VERSION + 1),
            Err(RemoteError::HelperOutdated {
                found: VERSION + 1,
                wanted: VERSION
            })
        );
    }

    #[test]
    fn the_unreachable_message_hints_at_the_ssh_config() {
        assert!(
            RemoteError::Unreachable
                .to_string()
                .contains("~/.ssh/config")
        );
    }
}
