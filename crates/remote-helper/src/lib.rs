//! The wire formats shared by the `cellworks-remote` helper that runs on a
//! remote host and by Cellworks, which reads its output over ssh. Std only,
//! so the helper builds to a small static binary.

use std::path::{Path, PathBuf};

/// The helper's version. Cellworks asks the host for it and offers to
/// reinstall when it differs.
pub const VERSION: u32 = 1;

/// Files as a stream of frames: `path\0len\0bytes`, one frame per file.
pub mod frames {
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    /// Writes one frame.
    pub fn write(out: &mut impl Write, relative: &Path, bytes: &[u8]) -> io::Result<()> {
        out.write_all(relative.as_os_str().as_encoded_bytes())?;
        out.write_all(b"\0")?;
        out.write_all(bytes.len().to_string().as_bytes())?;
        out.write_all(b"\0")?;
        out.write_all(bytes)
    }

    /// Reads every frame of `bytes`; `Err` says what is malformed.
    pub fn read(bytes: &[u8]) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
        let mut files = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let (path, after) = field(rest)?;
            let (len, after) = field(after)?;
            let len: usize = std::str::from_utf8(len)
                .ok()
                .and_then(|len| len.parse().ok())
                .ok_or("a frame length is not a number")?;
            if after.len() < len {
                return Err("a frame is cut short".to_owned());
            }
            let path = std::str::from_utf8(path).map_err(|_| "a frame path is not UTF-8")?;
            files.push((PathBuf::from(path), after[..len].to_vec()));
            rest = &after[len..];
        }
        Ok(files)
    }

    /// The bytes up to the next NUL, and what follows it.
    fn field(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .ok_or("a frame header is cut short")?;
        Ok((&bytes[..end], &bytes[end + 1..]))
    }
}

/// A folder listing: the canonical path on the first line, then one line per
/// visible subfolder, `g\tname` for a git repository, `d\tname` otherwise.
pub mod listing {
    use std::path::PathBuf;

    /// One subfolder.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Entry {
        pub name: String,
        pub is_repository: bool,
    }

    /// A folder and its subfolders.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Listing {
        pub path: PathBuf,
        pub entries: Vec<Entry>,
    }

    /// The text of `listing`.
    pub fn write(listing: &Listing) -> String {
        let mut text = format!("{}\n", listing.path.display());
        for entry in &listing.entries {
            let mark = if entry.is_repository { 'g' } else { 'd' };
            text.push_str(&format!("{mark}\t{}\n", entry.name));
        }
        text
    }

    /// The listing `text` holds; `Err` when it has no path line.
    pub fn parse(text: &str) -> Result<Listing, String> {
        let mut lines = text.lines();
        let path = lines.next().ok_or("the listing is empty")?;
        let entries = lines
            .filter_map(|line| {
                let (mark, name) = line.split_once('\t')?;
                Some(Entry {
                    name: name.to_owned(),
                    is_repository: mark == "g",
                })
            })
            .collect();
        Ok(Listing {
            path: PathBuf::from(path),
            entries,
        })
    }
}

/// `path` with a leading `~` or `~/` replaced by `home`.
pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path {
        "~" => home.to_path_buf(),
        _ => match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(path),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_spaces_empty_files_and_binary_bytes() {
        let mut out = Vec::new();
        let files = [
            ("a b/c d.rs", b"fn main() {}".to_vec()),
            ("empty", Vec::new()),
            ("bin", vec![0, 1, 0, 255, b'\n']),
        ];
        for (path, bytes) in &files {
            frames::write(&mut out, Path::new(path), bytes).unwrap();
        }

        let read = frames::read(&out).unwrap();

        let expected: Vec<(PathBuf, Vec<u8>)> = files
            .iter()
            .map(|(path, bytes)| (PathBuf::from(path), bytes.clone()))
            .collect();
        assert_eq!(read, expected);
    }

    #[test]
    fn a_cut_stream_is_an_error() {
        let mut out = Vec::new();
        frames::write(&mut out, Path::new("a"), b"hello").unwrap();
        out.truncate(out.len() - 1);

        assert!(frames::read(&out).is_err());
    }

    #[test]
    fn listings_round_trip() {
        let listing = listing::Listing {
            path: PathBuf::from("/home/me/my projects"),
            entries: vec![
                listing::Entry {
                    name: "a repo".to_owned(),
                    is_repository: true,
                },
                listing::Entry {
                    name: "plain".to_owned(),
                    is_repository: false,
                },
            ],
        };

        assert_eq!(listing::parse(&listing::write(&listing)).unwrap(), listing);
    }

    #[test]
    fn a_leading_tilde_becomes_home() {
        let home = Path::new("/home/me");

        assert_eq!(expand_home("~", home), PathBuf::from("/home/me"));
        assert_eq!(expand_home("~/a b", home), PathBuf::from("/home/me/a b"));
        assert_eq!(expand_home("/etc", home), PathBuf::from("/etc"));
        assert_eq!(expand_home("~x", home), PathBuf::from("~x"));
    }
}
