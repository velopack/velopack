//! `files.txt`: the list of everything `stage` prepared in a directory. Apply checks the directory against the list
//! before it changes anything, and an elevated apply copies exactly what is listed.
//!
//! One line per file or link below `current`, `updater` and `stubs`, fields separated by a tab:
//! `file`, SHA-256 (hex), length, path; or `link`, target, `0`, path. Paths are relative to the directory and use `/`.
#![allow(unused_variables)] // until the bodies are written

use anyhow::Result;
use std::path::Path;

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
    todo!()
}

/// Writes the list into `dir` and flushes it. Returns its SHA-256 (uppercase hex), which the record keeps.
pub fn write(dir: &Path, entries: &[Entry]) -> Result<String> {
    todo!()
}

/// Reads the list of `dir`, which must have the given SHA-256.
pub fn read(dir: &Path, sha256: &str) -> Result<Vec<Entry>> {
    todo!()
}

/// Checks `dir` against its list, which must have the given SHA-256: everything listed is there with its content or
/// link target, and there is no other file and no other link.
pub fn verify(dir: &Path, sha256: &str) -> Result<Vec<Entry>> {
    todo!()
}

/// Copies what the list of `from` names into the new directory `to`, into newly created files that are flushed. The
/// list must have the given SHA-256 and every copied file the content that the list says, so `to` gets exactly what
/// was verified before, whatever else is in `from` by now.
pub fn copy(from: &Path, to: &Path, sha256: &str) -> Result<Vec<Entry>> {
    todo!()
}
