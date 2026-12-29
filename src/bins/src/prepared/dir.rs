//! Creates, finds and deletes prepared directories.
#![allow(unused_variables)] // until the bodies are written

use anyhow::Result;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use velopack::store::{self, Record};

const NAME_PREFIX: &str = ".velopack-";

/// The name of the prepared directory with the given id.
pub fn dir_name(id: &str) -> String {
    format!("{NAME_PREFIX}{id}")
}

/// The id in the name of a prepared directory. Nothing with another name is ever deleted.
pub fn id_of(name: &OsStr) -> Option<&str> {
    name.to_str()?.strip_prefix(NAME_PREFIX).filter(|id| store::is_id(id))
}

/// The folder that normally holds the prepared directories of the app at `root`, on the disk of the app: on Windows
/// the root, elsewhere the folder that contains it.
pub fn home(root: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        Some(root.to_path_buf())
    } else {
        root.parent().map(Path::to_path_buf)
    }
}

/// The folder of the store that holds the prepared directories whose home may not be written.
pub fn areas(store: &Path) -> PathBuf {
    store.join("areas")
}

/// Whether `path` is a directory itself, not a link or junction to one.
pub fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Records a new prepared directory for the app at `record.Root` and creates it: at home, or in the store when this
/// user may not write there. Returns its id and its path.
pub fn create(store: &Path, record: &Record, elevated: bool) -> Result<(String, PathBuf)> {
    todo!()
}

/// The prepared directory with the given id of the app at `root`: the one in the store, else the one at home.
pub fn locate(store: &Path, id: &str, root: &Path) -> Option<PathBuf> {
    todo!()
}

/// Deletes the prepared directory with the given id of the app at `root` wherever it is, and then its record. The
/// record must be `Garbage` by now: nothing takes such a directory into use again.
pub fn remove(store: &Path, id: &str, root: &Path, elevated: bool) -> Result<()> {
    todo!()
}

/// The one routine that deletes a prepared directory. It never deletes the only copy of an app: when `dir` holds the
/// previous version and the app at `root` is not complete, that version is put back and nothing is deleted. Without a
/// known `root`, a directory that holds a previous version is left alone.
pub fn remove_dir(dir: &Path, root: Option<&Path>, elevated: bool) -> Result<()> {
    todo!()
}

/// Deletes a directory without following links. An elevated process may be deleting where a user can write, and the
/// fallback of `shared::remove_dir_all` walks by path, so it uses std alone.
pub fn delete_tree(dir: &Path, elevated: bool) -> std::io::Result<()> {
    todo!()
}
