//! Puts the previous version of an app back when a swap was interrupted between its two renames.

use super::dir;
use anyhow::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use velopack::lockfile::LockFile;
use velopack::{misc, store};

/// The lock file in the root that Windows holds across the two renames of a swap.
pub const SWAP_LOCK_NAME: &str = ".velopack_swap_lock";

/// How long a command that needs the app waits for a swap of another process to end.
pub const SWAP_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Whether the app at `root` is complete: its manifest file is there.
pub fn is_complete(root: &Path) -> bool {
    store::manifest_path(&store::app_path(root)).exists()
}

/// Whether the prepared directory `dir` holds a complete previous version of its app, in `old`. Links do not count:
/// what is put back comes out of a directory that Velopack made.
pub fn has_backup(dir: &Path) -> bool {
    // Linux replaces the AppImage with one rename and never keeps the previous one
    let old = dir.join("old");
    !cfg!(target_os = "linux") && dir::is_real_dir(dir) && dir::is_real_dir(&old) && store::manifest_path(&old).exists()
}

/// Repairs the app at `root` after an interrupted swap. Normally this is one check of the manifest file. `store` is
/// where the records of the app are; Windows does not need it, because there the directories are inside the root.
pub fn recover(store: Option<&Path>, root: &Path, lock_wait: Duration) -> Result<()> {
    if cfg!(windows) {
        restore_updater(root, lock_wait)?;
    }
    if is_complete(root) {
        return Ok(());
    }
    for dir in dirs_of(store, root) {
        if restore(&dir, root, lock_wait)? {
            break;
        }
    }
    Ok(())
}

/// The prepared directories at home that belong to the app at `root`.
pub fn dirs_of(store: Option<&Path>, root: &Path) -> Vec<PathBuf> {
    if cfg!(windows) {
        let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
        return entries
            .flatten()
            .filter(|entry| dir::id_of(&entry.file_name()).is_some())
            .map(|entry| entry.path())
            .collect();
    }
    // beside the root are the directories of other apps too, so the records say which are of this one
    let Some((store, home)) = store.zip(dir::home(root)) else {
        return Vec::new();
    };
    let records = store::read_records(store)
        .into_iter()
        .filter(|(_, record)| store::same_root(&record.Root, root));
    records.map(|(id, _)| home.join(dir::dir_name(&id))).collect()
}

/// Puts the previous version in `dir` back if the app at `root` is not complete. Whatever is at the place of the app
/// moves to `failed` in `dir`. Returns whether it did so: then `dir` is still needed and must not be deleted.
pub fn restore(dir: &Path, root: &Path, lock_wait: Duration) -> Result<bool> {
    if !has_backup(dir) || is_complete(root) {
        return Ok(false);
    }
    let _lock = lock_swap(root, lock_wait)?;
    // the swap that held the lock may have completed the app
    if !has_backup(dir) || is_complete(root) {
        return Ok(false);
    }
    let app = store::app_path(root);
    if fs::symlink_metadata(&app).is_ok() {
        fs::rename(&app, dir.join("failed")).with_context(|| format!("Failed to move the incomplete {app:?} away"))?;
    }
    // antivirus may have a file of it open, which on Windows is the same error as missing rights
    misc::retry_io(|| fs::rename(dir.join("old"), &app)).with_context(|| format!("Failed to put the previous version back from {dir:?}"))?;
    warn!("{:?} was not complete. Put the previous version back from {:?}.", app, dir);
    Ok(true)
}

/// An apply that was killed while it replaced the updater leaves the previous one as `Update.exe.old`.
fn restore_updater(root: &Path, lock_wait: Duration) -> Result<()> {
    let (updater, old) = (root.join("Update.exe"), root.join("Update.exe.old"));
    if updater.exists() || !old.exists() {
        return Ok(());
    }
    let _lock = lock_swap(root, lock_wait)?;
    if !updater.exists() {
        fs::rename(&old, &updater).with_context(|| format!("Failed to put {updater:?} back"))?;
        warn!("{:?} was missing. Put the previous one back.", updater);
    }
    Ok(())
}

/// Takes the swap lock of the app at `root`, waiting up to `wait` while another process holds it. Only Windows has
/// this lock. Elsewhere a swap is one step, except on a macOS volume that cannot exchange two directories: the two
/// renames there are not locked.
pub fn lock_swap(root: &Path, wait: Duration) -> Result<Option<LockFile>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let path = root.join(SWAP_LOCK_NAME);
    let started = Instant::now();
    loop {
        match LockFile::try_acquire_lock_once(&path) {
            Ok(lock) => return Ok(Some(lock)),
            // waiting does not help when this user may not write the root
            Err(e) if e.kind() == ErrorKind::PermissionDenied || started.elapsed() >= wait => {
                return Err(e).with_context(|| format!("Failed to take the swap lock {path:?}"));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}
