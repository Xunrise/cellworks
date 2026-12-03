//! Where a project's files come from: the folder on this disk, or a tree held
//! in memory, such as one streamed from a remote host. Everything that reads
//! a project's files goes through [`ProjectFiles`], so the analysis neither
//! knows nor cares which it is.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::files;
use crate::git::{GitListing, GitUnavailable};

/// The files of one project, addressed relative to its root.
pub trait ProjectFiles: Send + Sync {
    /// Whether the project can be read at all; `Err` carries why.
    fn readable(&self) -> Result<(), String>;

    /// Whether the project is a git repository.
    fn is_repository(&self) -> bool;

    /// The size of the regular file `relative`, `None` when it is not one or
    /// cannot be read.
    fn len(&self, relative: &Path) -> Option<u64>;

    /// The text of `relative`, `None` when it cannot be read or is not UTF-8.
    fn read_to_string(&self, relative: &Path) -> Option<String>;

    /// Every file, relative to the root, plus every folder that could not be
    /// read and why. Hidden folders are skipped unless `with_hidden`; `.git`
    /// is skipped either way.
    fn walk(&self, with_hidden: bool) -> (Vec<PathBuf>, Vec<(PathBuf, String)>);
}

/// [`ProjectFiles`] on this machine's disk, below a root folder.
pub struct LocalFiles {
    root: PathBuf,
}

impl LocalFiles {
    pub fn new(root: &Path) -> LocalFiles {
        LocalFiles {
            root: root.to_path_buf(),
        }
    }
}

impl ProjectFiles for LocalFiles {
    fn readable(&self) -> Result<(), String> {
        fs::read_dir(&self.root)
            .map(drop)
            .map_err(|error| error.to_string())
    }

    /// A repository exactly when `.git` is there, of either kind: a
    /// directory, or the file a linked worktree has.
    fn is_repository(&self) -> bool {
        self.root.join(".git").symlink_metadata().is_ok()
    }

    fn len(&self, relative: &Path) -> Option<u64> {
        let metadata = fs::metadata(self.root.join(relative)).ok()?;
        metadata.is_file().then_some(metadata.len())
    }

    fn read_to_string(&self, relative: &Path) -> Option<String> {
        fs::read_to_string(self.root.join(relative)).ok()
    }

    fn walk(&self, with_hidden: bool) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
        files::walk(&self.root, with_hidden)
    }
}

/// [`ProjectFiles`] over a tree held in memory. It is also the
/// [`GitListing`] of that tree: the files it holds are the files git shows
/// and there is no history.
pub struct MemoryFiles {
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl MemoryFiles {
    pub fn new(files: impl IntoIterator<Item = (PathBuf, Vec<u8>)>) -> MemoryFiles {
        MemoryFiles {
            files: files.into_iter().collect(),
        }
    }
}

impl ProjectFiles for MemoryFiles {
    fn readable(&self) -> Result<(), String> {
        Ok(())
    }

    fn is_repository(&self) -> bool {
        true
    }

    fn len(&self, relative: &Path) -> Option<u64> {
        self.files.get(relative).map(|bytes| bytes.len() as u64)
    }

    fn read_to_string(&self, relative: &Path) -> Option<String> {
        String::from_utf8(self.files.get(relative)?.clone()).ok()
    }

    fn walk(&self, with_hidden: bool) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
        let files = self
            .files
            .keys()
            .filter(|file| !file.iter().any(|name| name == ".git"))
            .filter(|file| with_hidden || !files::in_hidden_folder(file))
            .cloned()
            .collect();
        (files, Vec::new())
    }
}

impl GitListing for MemoryFiles {
    fn visible_files(&self, _repository: &Path) -> Result<Vec<PathBuf>, GitUnavailable> {
        Ok(self.files.keys().cloned().collect())
    }
}
