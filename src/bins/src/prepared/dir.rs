//! Creates, finds and deletes prepared directories.

use super::recover;
use crate::shared::{self, failpoint};
use anyhow::{bail, ensure, Context, Result};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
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

/// Where the prepared directory with the given id of the app at `root` can be: in the store, then at home.
fn places(store: &Path, id: &str, root: &Path) -> Vec<PathBuf> {
    let name = dir_name(id);
    let mut places = vec![areas(store).join(&name)];
    places.extend(home(root).map(|home| home.join(&name)));
    places
}

/// Whether `path` is a directory itself, not a link or junction to one.
pub fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Records a new prepared directory for the app at `record.Root` and creates it. Returns its id and its path.
pub fn create(store: &Path, record: &Record, elevated: bool) -> Result<(String, PathBuf)> {
    let id = store::new_id();
    // the record comes first, so that no kill leaves a directory nobody knows of
    record.write(&store::record_path(store, &id))?;
    failpoint::hit("record-written");
    let dir = make(store, &id, Path::new(&record.Root), elevated)?;
    Ok((id, dir))
}

/// Creates the prepared directory of the record with the given id for the app at `root`: at home, or in the store
/// when this user may not write there.
pub fn make(store: &Path, id: &str, root: &Path, elevated: bool) -> Result<PathBuf> {
    let name = dir_name(id);
    let Some(home) = home(root) else {
        bail!("The root {root:?} has no folder.")
    };
    let mut dir = home.join(&name);
    match fs::create_dir(&dir) {
        // an elevated process never works in a place that the user can write
        Err(e) if e.kind() == ErrorKind::PermissionDenied && !elevated => {
            dir = areas(store).join(&name);
            fs::create_dir_all(&dir).with_context(|| format!("Failed to create {dir:?}"))?;
        }
        result => result.with_context(|| format!("Failed to create {dir:?}"))?,
    }
    failpoint::hit("directory-created");
    Ok(dir)
}

/// The prepared directory with the given id of the app at `root`: the one in the store, else the one at home. An
/// apply that needs more rights moves the tree out of the store as its last step there, so when both exist, the one
/// in the store counts only while it holds the tree.
pub fn locate(store: &Path, id: &str, root: &Path) -> Option<PathBuf> {
    let mut found = places(store, id, root).into_iter().filter(|dir| is_real_dir(dir));
    let first = found.next()?;
    match found.next() {
        Some(at_home) if fs::symlink_metadata(first.join("current")).is_err() => Some(at_home),
        _ => Some(first),
    }
}

/// Deletes the prepared directory with the given id of the app at `root` wherever it is, and then its record. The
/// record must be `Garbage` by now: nothing takes such a directory into use again.
pub fn remove(store: &Path, id: &str, root: &Path, elevated: bool) -> Result<()> {
    // the root comes from a record, which is not trusted
    ensure!(root.is_absolute(), "The root {root:?} of the update {id} is not a full path.");
    let places = places(store, id, root);
    // a previous version is only ever at home, so nothing is put back from the store
    for (dir, root) in places.iter().zip([None, Some(root)]) {
        remove_dir(dir, root, elevated)?;
    }
    // The record goes only when it is certain that no directory is left: an error other than "not found" does not say
    // so. Without the folder of the root (a disk that is not connected) nobody can look for the one at home.
    let is_gone = |dir: &PathBuf| fs::symlink_metadata(dir).is_err_and(|e| e.kind() == ErrorKind::NotFound);
    let can_look_at_home = root.parent().is_some_and(|folder| folder.exists());
    if can_look_at_home && places.iter().all(is_gone) {
        match fs::remove_file(store::record_path(store, id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// The one routine that deletes a prepared directory. It never deletes the only copy of an app: when `dir` holds the
/// previous version and the app at `root` is not complete, that version is put back and nothing is deleted. `root` is
/// the app that `dir` is at the home of; without one, a directory that holds a previous version is left alone.
pub fn remove_dir(dir: &Path, root: Option<&Path>, elevated: bool) -> Result<()> {
    if dir.file_name().and_then(id_of).is_none() {
        bail!("{dir:?} is not a prepared directory.");
    }
    let Ok(meta) = fs::symlink_metadata(dir) else { return Ok(()) };
    if cfg!(target_os = "linux") && meta.is_file() {
        // what a killed elevated update of an AppImage leaves
        return Ok(fs::remove_file(dir)?);
    }
    if !meta.is_dir() {
        bail!("{dir:?} is not a directory and is left alone.");
    }
    if recover::has_backup(dir) {
        let Some(root) = root else {
            bail!("{dir:?} holds the previous version of an app and is left alone.")
        };
        if recover::restore(dir, root, Duration::ZERO)? {
            return Ok(());
        }
        // the manifest goes first, so that a half-deleted previous version is never taken for a complete one
        fs::remove_file(store::manifest_path(&dir.join("old")))?;
    }
    failpoint::hit("mid-delete");
    Ok(delete_tree(dir, elevated)?)
}

/// Deletes a directory without following links. An elevated process may be deleting where a user can write, and the
/// fallback of `shared::remove_dir_all` walks by path, so it uses std alone.
pub fn delete_tree(dir: &Path, elevated: bool) -> std::io::Result<()> {
    if !elevated {
        return shared::remove_dir_all(dir);
    }
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
