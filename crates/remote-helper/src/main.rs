//! `cellworks-remote`: what Cellworks runs on a remote host over ssh.
//!
//! `snapshot <path>` streams the files of a project as frames, `ls [path]`
//! lists the visible subfolders of a folder, `--version` prints the version.
//! Exit codes: 2 usage, 4 path missing, 1 anything else.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use cellworks_remote::listing::{self, Entry, Listing};
use cellworks_remote::{VERSION, expand_home, frames};

/// Files larger than this are left out, as the analysis leaves them unread.
const LARGEST: u64 = 2 * 1024 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version"] => {
            println!("cellworks-remote {VERSION}");
            ExitCode::SUCCESS
        }
        ["snapshot", path] => run(snapshot(path)),
        ["ls"] => run(ls("~")),
        ["ls", path] => run(ls(path)),
        _ => {
            eprintln!("usage: cellworks-remote --version | snapshot <path> | ls [path]");
            ExitCode::from(2)
        }
    }
}

fn run(result: Result<(), Failure>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Missing(path)) => {
            eprintln!("no such folder: {}", path.display());
            ExitCode::from(4)
        }
        Err(Failure::Other(message)) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

enum Failure {
    Missing(PathBuf),
    Other(String),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Failure {
        Failure::Other(error.to_string())
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn resolve(path: &str) -> Result<PathBuf, Failure> {
    let path = expand_home(path, &home());
    path.canonicalize()
        .ok()
        .filter(|path| path.is_dir())
        .ok_or(Failure::Missing(path))
}

fn ls(path: &str) -> Result<(), Failure> {
    let text = listing::write(&list(resolve(path)?)?);
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// The visible subfolders of `root`, sorted, each marked when it is a git
/// repository.
fn list(root: PathBuf) -> io::Result<Listing> {
    let mut entries: Vec<Entry> = fs::read_dir(&root)?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (!name.starts_with('.')).then(|| Entry {
                is_repository: entry.path().join(".git").symlink_metadata().is_ok(),
                name,
            })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Listing {
        path: root,
        entries,
    })
}

fn snapshot(path: &str) -> Result<(), Failure> {
    let root = resolve(path)?;
    let files = if root.join(".git").symlink_metadata().is_ok() {
        git_files(&root).unwrap_or_else(|| walk(&root))
    } else {
        walk(&root)
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for file in files {
        let full = root.join(&file);
        let Ok(metadata) = fs::metadata(&full) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > LARGEST {
            continue;
        }
        if let Ok(bytes) = fs::read(&full) {
            frames::write(&mut out, &file, &bytes)?;
        }
    }
    out.flush()?;
    Ok(())
}

/// What git shows: tracked plus untracked, not ignored, minus deleted.
fn git_files(root: &Path) -> Option<Vec<PathBuf>> {
    let list = |args: &[&str]| -> Option<Vec<PathBuf>> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .ok()?;
        output.status.success().then(|| {
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .filter_map(|path| std::str::from_utf8(path).ok().map(PathBuf::from))
                .collect()
        })
    };
    let mut files = list(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])?;
    let deleted = list(&["ls-files", "-z", "--deleted"])?;
    files.retain(|file| !deleted.contains(file));
    files.sort();
    files.dedup();
    Some(files)
}

/// Every file below `root` that is not in a hidden folder or `.git`, not
/// following symbolic links: the rule of the analysis's own walk.
fn walk(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if !name.as_encoded_bytes().starts_with(b".") {
                    pending.push(path);
                }
            } else if let Ok(relative) = path.strip_prefix(root) {
                files.push(relative.to_path_buf());
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_skips_hidden_folders_and_git_but_not_hidden_files() {
        let tree = tempfile::tempdir().unwrap();
        for file in [".cache/x", ".env", ".git/HEAD", "src/a b.rs"] {
            let path = tree.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }

        assert_eq!(
            walk(tree.path()),
            [PathBuf::from(".env"), PathBuf::from("src/a b.rs")]
        );
    }

    #[test]
    fn ls_lists_visible_folders_sorted_and_marks_repositories() {
        let tree = tempfile::tempdir().unwrap();
        for dir in ["zeta/.git", "alpha", ".hidden", "my repo/.git"] {
            fs::create_dir_all(tree.path().join(dir)).unwrap();
        }
        fs::write(tree.path().join("file"), "").unwrap();

        let listing = list(tree.path().to_path_buf()).unwrap();

        let marks: Vec<(&str, bool)> = listing
            .entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.is_repository))
            .collect();
        assert_eq!(marks, [("alpha", false), ("my repo", true), ("zeta", true)]);
    }

    #[test]
    fn a_missing_folder_is_not_resolved() {
        assert!(matches!(
            resolve("/definitely/not/here"),
            Err(Failure::Missing(_))
        ));
    }
}
