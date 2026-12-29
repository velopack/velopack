//! `files.txt`: the list of everything `stage` prepared in a directory. Apply checks the directory against the list
//! before it changes anything, and what an elevated apply copies is exactly what is listed.
//!
//! One line per file or link below `current`, `updater` and `stubs`, fields separated by a tab:
//! `file`, SHA-256 (hex), length, path; or `link`, target, `0`, path. Paths are relative to the directory and use `/`.

use crate::shared::failpoint;
use anyhow::{anyhow, bail, ensure, Result};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use velopack::misc::to_hex;
use walkdir::WalkDir;

const FILE_NAME: &str = "files.txt";

/// The parts of a prepared directory that the list covers.
pub const LISTED: [&str; 3] = ["current", "updater", "stubs"];

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path relative to the prepared directory, with `/` separators.
    pub path: String,
    pub kind: Kind,
}

/// What a listed path is, and what identifies its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File { sha256: [u8; 32], length: u64 },
    Link { target: String },
}

/// Fails unless `path` (with `/` separators) names something below the directory it is joined to: relative, without
/// `.` or `..`, and on Windows without a drive, a stream or a backslash.
pub fn check_relative_path(path: &str) -> Result<()> {
    for segment in path.split('/') {
        let leaves = segment.is_empty() || segment == "." || segment == ".." || (cfg!(windows) && segment.contains([':', '\\']));
        ensure!(!leaves, "'{path}' is not a path inside the directory.");
    }
    Ok(())
}

/// Writes the list into `dir` and flushes it. Returns its SHA-256 (uppercase hex), which the record keeps.
pub fn write(dir: &Path, entries: &[Entry]) -> Result<String> {
    let mut text = String::new();
    for Entry { path, kind } in entries {
        let (kind, value, length) = match kind {
            Kind::File { sha256, length } => ("file", to_hex(sha256), *length),
            Kind::Link { target } => ("link", target.clone(), 0),
        };
        ensure!(
            !path.contains('\n') && !value.contains(['\n', '\t']),
            "'{path}' cannot be listed: line break or tab in a name."
        );
        text.push_str(&format!("{kind}\t{value}\t{length}\t{path}\n"));
    }
    let mut file = File::create(dir.join(FILE_NAME))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(to_hex(&Sha256::digest(text.as_bytes())))
}

/// Reads the list of `dir`, which must have the given SHA-256.
pub fn read(dir: &Path, sha256: &str) -> Result<Vec<Entry>> {
    let bytes = fs::read(dir.join(FILE_NAME))?;
    ensure!(
        to_hex(&Sha256::digest(&bytes)).eq_ignore_ascii_case(sha256),
        "The file list of {dir:?} is not the recorded one."
    );
    let text = String::from_utf8(bytes)?;
    // not `lines()`: a name may end with a carriage return
    text.split_terminator('\n').map(parse_line).collect()
}

fn parse_line(line: &str) -> Result<Entry> {
    let invalid = || anyhow!("Invalid line in the file list: '{line}'");
    let fields: Vec<&str> = line.splitn(4, '\t').collect();
    let [kind, value, length, path] = fields[..] else {
        return Err(invalid());
    };
    check_relative_path(path)?;
    let part = path.split('/').next().unwrap_or_default();
    ensure!(LISTED.contains(&part), "'{path}' is outside the listed parts.");
    let kind = match kind {
        "file" => Kind::File {
            sha256: from_hex(value).ok_or_else(invalid)?,
            length: length.parse().map_err(|_| invalid())?,
        },
        "link" => Kind::Link { target: value.to_owned() },
        _ => return Err(invalid()),
    };
    Ok(Entry { path: path.to_owned(), kind })
}

/// The files and links in the listed parts of `dir`, by their paths in the list.
fn walk(dir: &Path) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for part in LISTED {
        for item in WalkDir::new(dir.join(part)).follow_root_links(false) {
            let item = match item {
                Ok(item) => item,
                Err(e) if e.depth() == 0 && e.io_error().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) => continue,
                Err(e) => return Err(e.into()),
            };
            if item.file_type().is_dir() {
                continue;
            }
            let relative = item.path().strip_prefix(dir)?;
            paths.push(relative.iter().map(|segment| segment.to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
    }
    Ok(paths)
}

/// Lists what the listed parts of `dir` hold, and flushes every file on the way. This is how a tree gets its list
/// when nothing else says what its files have to be.
pub fn list(dir: &Path) -> Result<Vec<Entry>> {
    let mut paths = walk(dir)?;
    paths.sort_unstable();
    let entry = |path: String| -> Result<Entry> {
        let full = dir.join(&path);
        let kind = if fs::symlink_metadata(&full)?.is_symlink() {
            let target = fs::read_link(&full)?.into_os_string().into_string();
            Kind::Link {
                target: target.map_err(|target| anyhow!("The target {target:?} of {full:?} cannot be listed."))?,
            }
        } else {
            let (sha256, length) = hash_file(File::open(&full)?, None)?;
            File::options().write(true).open(&full)?.sync_all()?;
            Kind::File { sha256, length }
        };
        Ok(Entry { path, kind })
    };
    paths.into_par_iter().map(entry).collect()
}

/// Checks `dir` against its list, which must have the given SHA-256: everything listed is there with its content or
/// link target, and there is no other file and no other link.
pub fn verify(dir: &Path, sha256: &str) -> Result<Vec<Entry>> {
    let entries = read(dir, sha256)?;
    let listed: HashMap<&str, &Entry> = entries.iter().map(|entry| (entry.path.as_str(), entry)).collect();
    let found = walk(dir)?;
    for path in &found {
        ensure!(listed.contains_key(path.as_str()), "{:?} is not in the file list.", dir.join(path));
    }
    ensure!(found.len() == listed.len(), "Files of the list are missing in {dir:?}.");
    entries.par_iter().try_for_each(|entry| verify_entry(dir, entry))?;
    Ok(entries)
}

fn verify_entry(dir: &Path, entry: &Entry) -> Result<()> {
    let path = dir.join(&entry.path);
    let meta = fs::symlink_metadata(&path)?;
    let matches = match &entry.kind {
        Kind::File { sha256, length } => meta.is_file() && meta.len() == *length && hash_file(File::open(&path)?, None)? == (*sha256, *length),
        Kind::Link { target } => meta.is_symlink() && fs::read_link(&path)?.to_str() == Some(target.as_str()),
    };
    ensure!(matches, "{path:?} is not what the file list says.");
    Ok(())
}

/// Copies the listed files `entries` into the directory `to`, into newly created files that are flushed. `open` opens
/// the file to copy for its path in the list. Every copied file must have the content that the list says, so `to`
/// gets exactly what was verified before, whatever else is in the place of it by now. Only a Windows update is
/// copied, so a link is refused.
pub fn copy(entries: &[Entry], to: &Path, open: &(dyn Fn(&str) -> Result<File> + Sync)) -> Result<()> {
    entries.par_iter().try_for_each(|entry| copy_entry(entry, to, open))
}

fn copy_entry(entry: &Entry, to: &Path, open: &(dyn Fn(&str) -> Result<File> + Sync)) -> Result<()> {
    let target = to.join(&entry.path);
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    match &entry.kind {
        Kind::File { sha256, length } => {
            let source = open(&entry.path)?;
            let mut file = File::options().write(true).create_new(true).open(&target)?;
            let copied = hash_file(source, Some(&mut file))?;
            ensure!(copied == (*sha256, *length), "'{}' is not what the file list says.", entry.path);
            file.sync_all()?;
            failpoint::hit("file-copied");
        }
        Kind::Link { .. } => bail!("'{}' is a link, and only files are copied.", entry.path),
    }
    Ok(())
}

/// Reads `file` to its end, writing what it reads to `copy` if there is one. Returns the SHA-256 and the length of
/// what was read.
fn hash_file(mut file: File, mut copy: Option<&mut File>) -> Result<([u8; 32], u64)> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut length = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((hasher.finalize().into(), length));
        }
        hasher.update(&buffer[..read]);
        if let Some(copy) = copy.as_mut() {
            copy.write_all(&buffer[..read])?;
        }
        length += read as u64;
    }
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0u8; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file_entry(dir: &Path, path: &str, content: &[u8]) -> Entry {
        let full = dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
        Entry {
            path: path.to_owned(),
            kind: Kind::File {
                sha256: Sha256::digest(content).into(),
                length: content.len() as u64,
            },
        }
    }

    /// A prepared directory with a small tree and its list. Returns the directory, the entries and the SHA-256 of the list.
    fn prepared(tmp: &Path) -> (PathBuf, Vec<Entry>, String) {
        let dir = tmp.join("prepared");
        let entries = vec![
            file_entry(&dir, "current/app.exe", b"the app"),
            file_entry(&dir, "current/sub/data.bin", &[7u8; 200_000]),
            file_entry(&dir, "current/sub/name with spaces.txt", b""),
            file_entry(&dir, "updater/Update.exe", b"the updater"),
            file_entry(&dir, "stubs/App.exe", b"a stub"),
        ];
        let sha256 = write(&dir, &entries).unwrap();
        (dir, entries, sha256)
    }

    #[test]
    fn the_list_is_read_as_it_was_written() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, mut entries, _) = prepared(tmp.path());
        entries.push(Entry {
            path: "current/link".to_owned(),
            kind: Kind::Link {
                target: "sub/data.bin".to_owned(),
            },
        });
        // a tab is part of a path, and macOS has names that end with a carriage return
        entries.push(Entry {
            path: "current/Icon\r".to_owned(),
            kind: Kind::File {
                sha256: [0xAB; 32],
                length: u64::MAX,
            },
        });
        entries.push(Entry {
            path: "current/a\tb".to_owned(),
            kind: Kind::File { sha256: [0; 32], length: 0 },
        });
        let sha256 = write(&dir, &entries).unwrap();

        assert_eq!(sha256, to_hex(&Sha256::digest(fs::read(dir.join(FILE_NAME)).unwrap())));
        assert_eq!(read(&dir, &sha256).unwrap(), entries);
        assert_eq!(read(&dir, &sha256.to_lowercase()).unwrap(), entries);
        assert!(read(&dir, &to_hex(&[0; 32])).is_err(), "a list with another checksum is refused");
    }

    #[test]
    fn names_that_would_break_a_line_are_not_written() {
        let tmp = tempfile::tempdir().unwrap();
        let file = |path: &str| Entry {
            path: path.to_owned(),
            kind: Kind::File { sha256: [0; 32], length: 0 },
        };
        let link = |target: &str| Entry {
            path: "current/link".to_owned(),
            kind: Kind::Link { target: target.to_owned() },
        };
        assert!(write(tmp.path(), &[file("current/a\nb")]).is_err());
        assert!(write(tmp.path(), &[link("a\nb")]).is_err());
        assert!(write(tmp.path(), &[link("a\tb")]).is_err());
    }

    #[test]
    fn paths_must_stay_inside_the_directory() {
        for path in ["current", "current/app.exe", "current/a b/c.d", "current/..hidden", "current/a..b"] {
            check_relative_path(path).unwrap();
        }
        for path in [
            "",
            "/",
            "/etc/passwd",
            "current//app.exe",
            "current/",
            "..",
            "../x",
            "current/../../x",
            "current/./x",
            ".",
        ] {
            assert!(check_relative_path(path).is_err(), "{path}");
        }
        for path in [
            "C:/Windows/x",
            "C:x",
            "current\\..\\..\\x",
            "\\\\server\\share\\x",
            "current/a.txt:stream",
        ] {
            assert_eq!(check_relative_path(path).is_err(), cfg!(windows), "{path}");
        }
    }

    #[test]
    fn invalid_lines_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let hash = to_hex(&[1; 32]);
        let lines = [
            format!("file\t{hash}\t5\t../outside"),
            format!("file\t{hash}\t5\t/absolute"),
            format!("file\t{hash}\t5"),
            format!("file\t{hash}\tfive\tcurrent/a"),
            format!("file\t{hash}\t-5\tcurrent/a"),
            format!("file\t{}\t5\tcurrent/a", &hash[2..]),
            format!("file\t{}\t5\tcurrent/a", hash.replace('0', "g")),
            format!("dir\t{hash}\t5\tcurrent/a"),
            "link\ttarget\t0\t../outside".to_owned(),
            format!("file\t{hash}\t5\told/sq.version"),
            format!("file\t{hash}\t5\tfiles.txt"),
            String::new(),
        ];
        for line in lines {
            let text = format!("file\t{hash}\t5\tcurrent/ok\n{line}\n");
            fs::write(tmp.path().join(FILE_NAME), &text).unwrap();
            assert!(read(tmp.path(), &to_hex(&Sha256::digest(&text))).is_err(), "{line:?}");
        }
    }

    #[test]
    fn a_tree_that_matches_its_list_is_verified() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, entries, sha256) = prepared(tmp.path());
        // what a download leaves beside the tree is not part of it, and empty folders hold nothing
        fs::write(dir.join("ranges.bin"), "data").unwrap();
        fs::create_dir_all(dir.join("current/empty/folder")).unwrap();
        assert_eq!(verify(&dir, &sha256).unwrap(), entries);
    }

    #[test]
    fn a_tree_is_listed_as_it_is_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, mut entries, _) = prepared(tmp.path());
        fs::write(dir.join("ranges.bin"), "not a part of the tree").unwrap();
        fs::create_dir_all(dir.join("current/empty/folder")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("sub/data.bin", dir.join("current/link")).unwrap();
            entries.push(Entry {
                path: "current/link".to_owned(),
                kind: Kind::Link {
                    target: "sub/data.bin".to_owned(),
                },
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));

        let listed = list(&dir).unwrap();
        assert_eq!(listed, entries);
        let sha256 = write(&dir, &listed).unwrap();
        verify(&dir, &sha256).unwrap();
    }

    /// On Linux the tree is one file, the AppImage.
    #[test]
    fn a_tree_of_one_file_is_verified() {
        let tmp = tempfile::tempdir().unwrap();
        let entries = [file_entry(tmp.path(), "current", b"an AppImage")];
        let sha256 = write(tmp.path(), &entries).unwrap();
        verify(tmp.path(), &sha256).unwrap();
        fs::write(tmp.path().join("current"), b"an AppImagf").unwrap();
        assert!(verify(tmp.path(), &sha256).is_err());
    }

    #[test]
    fn a_changed_tree_is_refused() {
        type Tamper = fn(&Path);
        let tampers: [(&str, Tamper); 8] = [
            ("extra file", |dir| fs::write(dir.join("current/sub/extra.dll"), "x").unwrap()),
            ("extra file in a part without files of its own", |dir| {
                fs::remove_file(dir.join("stubs/App.exe")).unwrap();
                fs::write(dir.join("stubs/Other.exe"), "a stub").unwrap()
            }),
            ("missing file", |dir| {
                fs::remove_file(dir.join("current/sub/name with spaces.txt")).unwrap()
            }),
            ("same size, other content", |dir| {
                fs::write(dir.join("current/app.exe"), b"the bpp").unwrap()
            }),
            ("other size", |dir| fs::write(dir.join("updater/Update.exe"), b"the updater!").unwrap()),
            ("one changed byte in a large file", |dir| {
                let mut data = vec![7u8; 200_000];
                data[199_999] = 8;
                fs::write(dir.join("current/sub/data.bin"), data).unwrap()
            }),
            ("a folder in place of a file", |dir| {
                fs::remove_file(dir.join("current/app.exe")).unwrap();
                fs::create_dir(dir.join("current/app.exe")).unwrap()
            }),
            ("changed list", |dir| {
                let list = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
                fs::write(dir.join(FILE_NAME), list.replace("current/app.exe", "current/app.exf")).unwrap()
            }),
        ];
        for (name, tamper) in tampers {
            let tmp = tempfile::tempdir().unwrap();
            let (dir, _, sha256) = prepared(tmp.path());
            verify(&dir, &sha256).unwrap();
            tamper(&dir);
            assert!(verify(&dir, &sha256).is_err(), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_must_be_the_listed_ones() {
        use std::os::unix::fs::symlink;
        type Tamper = fn(&Path, &Path);
        let tampers: [(&str, Tamper); 4] = [
            ("another target", |dir, _| {
                fs::remove_file(dir.join("current/link")).unwrap();
                symlink("app.exe", dir.join("current/link")).unwrap()
            }),
            ("a link that is not listed", |dir, outside| {
                symlink(outside, dir.join("current/sub/more")).unwrap()
            }),
            ("a link in place of a file with the same content", |dir, outside| {
                fs::remove_file(dir.join("current/app.exe")).unwrap();
                symlink(outside.join("app.exe"), dir.join("current/app.exe")).unwrap()
            }),
            ("a link in place of a part", |dir, outside| {
                fs::remove_dir_all(dir.join("stubs")).unwrap();
                symlink(outside, dir.join("stubs")).unwrap()
            }),
        ];
        for (name, tamper) in tampers {
            let tmp = tempfile::tempdir().unwrap();
            let (dir, mut entries, _) = prepared(tmp.path());
            symlink("sub/data.bin", dir.join("current/link")).unwrap();
            entries.push(Entry {
                path: "current/link".to_owned(),
                kind: Kind::Link {
                    target: "sub/data.bin".to_owned(),
                },
            });
            let sha256 = write(&dir, &entries).unwrap();
            // the same files outside the tree, for links to point at
            let outside = tmp.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("app.exe"), b"the app").unwrap();
            fs::write(outside.join("App.exe"), b"a stub").unwrap();

            verify(&dir, &sha256).unwrap();
            tamper(&dir, &outside);
            assert!(verify(&dir, &sha256).is_err(), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_in_the_tree_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, _, sha256) = prepared(tmp.path());
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::rename(dir.join("current/sub"), outside.join("sub")).unwrap();
        let made = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(dir.join("current").join("sub"))
            .arg(outside.join("sub"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(dir.join("current/sub/data.bin").exists());
        assert!(verify(&dir, &sha256).is_err());
    }

    /// Copies what the list of `from` names into the new directory `to`, opening every file where the list has it.
    fn copy_listed(from: &Path, to: &Path, sha256: &str) -> Result<Vec<Entry>> {
        let entries = read(from, sha256)?;
        fs::create_dir(to)?;
        copy(&entries, to, &|path| Ok(File::open(from.join(path))?))?;
        Ok(entries)
    }

    #[test]
    fn copy_takes_exactly_what_is_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, entries, sha256) = prepared(tmp.path());
        fs::write(from.join("current/unlisted.dll"), "x").unwrap();
        fs::write(from.join("ranges.bin"), "x").unwrap();

        let to = tmp.path().join("copy");
        assert_eq!(copy_listed(&from, &to, &sha256).unwrap(), entries);
        for entry in &entries {
            assert_eq!(fs::read(to.join(&entry.path)).unwrap(), fs::read(from.join(&entry.path)).unwrap());
        }
        assert!(!to.join("current/unlisted.dll").exists());
        assert!(!to.join("ranges.bin").exists());
        // the copy holds no list, so it gets one before it can be verified
        write(&to, &entries).unwrap();
        verify(&to, &sha256).unwrap();
    }

    #[test]
    fn copy_refuses_what_is_not_what_was_verified() {
        type Tamper = fn(&Path);
        let tampers: [(&str, Tamper); 4] = [
            ("same size, other content", |from| {
                fs::write(from.join("current/app.exe"), b"the bpp").unwrap()
            }),
            ("other size", |from| fs::write(from.join("stubs/App.exe"), b"a longer stub").unwrap()),
            ("missing file", |from| fs::remove_file(from.join("updater/Update.exe")).unwrap()),
            ("changed list", |from| {
                let list = fs::read_to_string(from.join(FILE_NAME)).unwrap();
                fs::write(from.join(FILE_NAME), list.replace("current/app.exe", "current/app.exf")).unwrap()
            }),
        ];
        for (name, tamper) in tampers {
            let tmp = tempfile::tempdir().unwrap();
            let (from, _, sha256) = prepared(tmp.path());
            tamper(&from);
            assert!(copy_listed(&from, &tmp.path().join("copy"), &sha256).is_err(), "{name}");
        }

        let tmp = tempfile::tempdir().unwrap();
        let (from, entries, _) = prepared(tmp.path());
        let to = tmp.path().join("copy");
        fs::create_dir_all(to.join("current")).unwrap();
        fs::write(to.join("current/app.exe"), "what was there").unwrap();
        let open = |path: &str| Ok(File::open(from.join(path))?);
        assert!(copy(&entries, &to, &open).is_err(), "a file that is there is not replaced");
        assert_eq!(fs::read_to_string(to.join("current/app.exe")).unwrap(), "what was there");

        let tmp = tempfile::tempdir().unwrap();
        let (from, mut entries, _) = prepared(tmp.path());
        entries.push(Entry {
            path: "current/link".to_owned(),
            kind: Kind::Link {
                target: "sub/data.bin".to_owned(),
            },
        });
        let sha256 = write(&from, &entries).unwrap();
        assert!(copy_listed(&from, &tmp.path().join("copy"), &sha256).is_err(), "a link is not copied");
    }

    #[test]
    fn copy_reads_only_what_its_caller_opens() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, entries, _) = prepared(tmp.path());
        let to = tmp.path().join("copy");
        let refuse = |path: &str| -> Result<File> { bail!("'{path}' is not opened") };
        assert!(copy(&entries, &to, &refuse).is_err());
        let files = WalkDir::new(&to).into_iter().flatten().filter(|item| item.file_type().is_file());
        assert_eq!(files.count(), 0, "a file was copied that the caller did not open");
    }
}
