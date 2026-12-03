//! Browsing the folders of a connected remote host from the launcher: the
//! view model [`Browse`], and the requests and events that carry its ssh
//! work to a thread and back. The model does no I/O; the app reads
//! [`BrowseRequest`]s from the launcher, runs them off the frame loop and
//! feeds the answers back as [`BrowseEvent`]s.

use std::path::{Path, PathBuf};

use crate::remote::{Listing, ListingEntry, RemoteError};

/// What the browser asks the app to do on a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowseRequest {
    /// List the folders of `path` (`~` for home) on `host`.
    List { host: String, path: String },
    /// Install the helper on `host`: its platform, the bundled helper
    /// copied over, its version checked.
    Setup { host: String },
}

/// One step of installing the helper, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupStep {
    /// The host answered `uname -sm` with this platform.
    Platform(String),
    /// The helper, of this many KiB, is being copied to the host.
    Copying { kib: usize },
    /// The copy is in place on the host.
    Copied,
    /// The installed helper reports this version.
    Verified(u32),
}

/// What a request's thread reports back.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowseEvent {
    Listed {
        host: String,
        /// The path that was asked for, as the request named it.
        path: String,
        result: Result<Listing, RemoteError>,
    },
    Setup {
        host: String,
        step: SetupStep,
    },
    SetupFailed {
        host: String,
        reason: String,
    },
}

/// What the browser shows of the folder it is in.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowseState {
    /// The listing is being read.
    Reading,
    Listed(Listing),
    Failed(RemoteError),
}

/// How far installing the helper has come.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    pub platform: Option<String>,
    pub kib: Option<usize>,
    pub copied: bool,
    pub failure: Option<String>,
}

impl Setup {
    /// Whether a step is still running.
    pub fn running(&self) -> bool {
        self.failure.is_none()
    }
}

/// The folder browser: one host, one folder at a time.
#[derive(Clone, Debug, PartialEq)]
pub struct Browse {
    host: String,
    /// The path the current listing was asked for.
    requested: String,
    state: BrowseState,
    selected: Option<String>,
    setup: Option<Setup>,
}

impl Browse {
    pub(crate) fn at(host: &str, path: &str) -> Browse {
        Browse {
            host: host.to_owned(),
            requested: path.to_owned(),
            state: BrowseState::Reading,
            selected: None,
            setup: None,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn state(&self) -> &BrowseState {
        &self.state
    }

    /// The path of the folder: the canonical one once listed, else the one
    /// asked for.
    pub fn path(&self) -> &str {
        match &self.state {
            BrowseState::Listed(listing) => listing.path.to_str().unwrap_or(&self.requested),
            _ => &self.requested,
        }
    }

    /// The name of the folder selected in the list, if any.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whether the helper is missing or out of date, so setup is offered.
    pub fn needs_helper(&self) -> bool {
        matches!(
            self.state,
            BrowseState::Failed(RemoteError::HelperMissing | RemoteError::HelperOutdated { .. })
        )
    }

    /// The installation of the helper, once begun.
    pub fn setup(&self) -> Option<&Setup> {
        self.setup.as_ref()
    }

    /// The folders of the listing whose name holds `filter`, in order.
    pub fn entries(&self, filter: &str) -> Vec<&ListingEntry> {
        let BrowseState::Listed(listing) = &self.state else {
            return Vec::new();
        };
        let filter = filter.to_lowercase();
        listing
            .entries
            .iter()
            .filter(|entry| entry.name.to_lowercase().contains(&filter))
            .collect()
    }

    /// The canonical path of the folder named `name` in the listing.
    pub fn path_of(&self, name: &str) -> Option<PathBuf> {
        match &self.state {
            BrowseState::Listed(listing) => Some(listing.path.join(name)),
            _ => None,
        }
    }

    pub(crate) fn listing_path(&self) -> Option<&Path> {
        match &self.state {
            BrowseState::Listed(listing) => Some(&listing.path),
            _ => None,
        }
    }

    pub(crate) fn ask(&mut self, path: String) {
        self.requested = path;
        self.state = BrowseState::Reading;
        self.selected = None;
    }

    pub(crate) fn select_by(&mut self, filter: &str, by: isize) {
        let names: Vec<String> = self
            .entries(filter)
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect();
        if names.is_empty() {
            self.selected = None;
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|selected| names.iter().position(|name| name == selected));
        let next = match at {
            None if by > 0 => 0,
            None => names.len() - 1,
            Some(at) => (at as isize + by).clamp(0, names.len() as isize - 1) as usize,
        };
        self.selected = Some(names[next].clone());
    }

    pub(crate) fn select(&mut self, name: Option<String>) {
        self.selected = name;
    }

    pub(crate) fn begin_setup(&mut self) {
        self.setup = Some(Setup::default());
    }

    pub(crate) fn listed(&mut self, path: &str, result: Result<Listing, RemoteError>) {
        // An answer to a folder the engineer has since left.
        if path != self.requested {
            return;
        }
        self.state = match result {
            Ok(listing) => BrowseState::Listed(listing),
            Err(error) => BrowseState::Failed(error),
        };
    }

    /// Folds one setup step in; `true` once the helper answers, when the
    /// listing is to be asked for again.
    pub(crate) fn stepped(&mut self, step: SetupStep) -> bool {
        let setup = self.setup.get_or_insert_with(Setup::default);
        match step {
            SetupStep::Platform(platform) => setup.platform = Some(platform),
            SetupStep::Copying { kib } => setup.kib = Some(kib),
            SetupStep::Copied => setup.copied = true,
            SetupStep::Verified(_) => {
                self.setup = None;
                self.state = BrowseState::Reading;
                return true;
            }
        }
        false
    }

    pub(crate) fn setup_failed(&mut self, reason: String) {
        self.setup.get_or_insert_with(Setup::default).failure = Some(reason);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(path: &str, names: &[&str]) -> Listing {
        Listing {
            path: PathBuf::from(path),
            entries: names
                .iter()
                .map(|name| ListingEntry {
                    name: (*name).to_owned(),
                    is_repository: false,
                })
                .collect(),
        }
    }

    #[test]
    fn an_answer_for_a_folder_since_left_is_dropped() {
        let mut browse = Browse::at("box", "~");
        browse.ask("/srv".to_owned());

        browse.listed("~", Ok(listing("/home/me", &["a"])));
        assert_eq!(browse.state(), &BrowseState::Reading);

        browse.listed("/srv", Ok(listing("/srv", &["a"])));
        assert_eq!(browse.path(), "/srv");
    }

    #[test]
    fn selection_moves_through_the_filtered_entries_and_clamps() {
        let mut browse = Browse::at("box", "~");
        browse.listed("~", Ok(listing("/h", &["alpha", "beta", "alps"])));

        browse.select_by("al", 1);
        assert_eq!(browse.selected(), Some("alpha"));
        browse.select_by("al", 1);
        browse.select_by("al", 1);
        assert_eq!(browse.selected(), Some("alps"));
        browse.select_by("zz", 1);
        assert_eq!(browse.selected(), None);
    }

    #[test]
    fn the_helper_answering_asks_for_the_listing_again() {
        let mut browse = Browse::at("box", "~");
        browse.listed("~", Err(RemoteError::HelperMissing));
        assert!(browse.needs_helper());

        assert!(!browse.stepped(SetupStep::Platform("Linux x86_64".to_owned())));
        assert!(!browse.stepped(SetupStep::Copying { kib: 700 }));
        assert!(!browse.stepped(SetupStep::Copied));
        assert_eq!(browse.setup().and_then(|s| s.kib), Some(700));
        assert!(browse.stepped(SetupStep::Verified(1)));
        assert_eq!(browse.state(), &BrowseState::Reading);
        assert!(browse.setup().is_none());
    }
}
