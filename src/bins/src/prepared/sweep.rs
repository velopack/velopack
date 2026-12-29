//! Marks the prepared directories that nobody needs any more as garbage and deletes them.

use super::dir;
use anyhow::{ensure, Result};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use velopack::store::{self, Record, RecordState};

/// A download that nobody continued for this long is abandoned, and so is a directory without a record.
const ABANDONED_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Sweeps the records of `store` and the prepared directories that have none. `root` is the resolved root of the app
/// this process belongs to, if any. Nothing here waits for a lock, and errors are only logged.
pub fn sweep(store: &Path, root: Option<&Path>, elevated: bool, now: SystemTime) {
    for (id, record) in store::read_records(store) {
        // an elevated process never deletes on the word of another app's record
        if elevated && !root.is_some_and(|root| store::same_root(&record.Root, root)) {
            continue;
        }
        if let Err(e) = sweep_record(store, &id, &record, elevated, now) {
            warn!("Failed to sweep the update {} of {}: {:#}", id, record.AppId, e);
        }
    }

    if !elevated {
        sweep_recordless(store, &dir::areas(store), None, false, now);
    }
    // On Windows a directory inside the root is of this app. Elsewhere other apps have theirs in the same folder.
    let own_root = root.filter(|_| cfg!(windows));
    if let Some(home) = root.and_then(dir::home) {
        sweep_recordless(store, &home, own_root, elevated, now);
    }
}

/// Decides under the lock of the app whether the update is garbage, and after releasing the lock deletes its directory
/// and its record. An app whose lock is held is skipped. `listed` is the record as it was read without the lock.
fn sweep_record(store: &Path, id: &str, listed: &Record, elevated: bool, now: SystemTime) -> Result<()> {
    let path = store::record_path(store, id);
    {
        let Ok(_lock) = store::try_lock_app(store, &listed.AppId) else {
            info!("The app {} is busy, its update {} is not swept.", listed.AppId, id);
            return Ok(());
        };
        // read again: until the lock was taken the state could change, or another sweep could finish the job
        let Ok(Some(mut record)) = Record::read(&path) else { return Ok(()) };
        ensure!(
            record.AppId == listed.AppId && record.Root == listed.Root,
            "The record names another app than before."
        );
        if !is_garbage(store, id, &record, age_of(&path, now)) {
            return Ok(());
        }
        if record.State != RecordState::Garbage {
            info!("The update {} of {} ({:?}) is not needed any more.", id, record.AppId, record.State);
            record.State = RecordState::Garbage;
            record.write(&path)?;
        }
    }
    dir::remove(store, id, Path::new(&listed.Root), elevated)
}

fn is_garbage(store: &Path, id: &str, record: &Record, age: Duration) -> bool {
    let root = Path::new(&record.Root);
    let abandoned = age > ABANDONED_AFTER;
    let exists = root.try_exists();
    match record.State {
        RecordState::Garbage => true,
        // The app was uninstalled, moved or deleted. Without its folder too, the disk is not connected: the update is
        // kept, and only what it has in the store goes in the end.
        _ if matches!(exists, Ok(false)) => {
            let folder_exists = root.parent().is_some_and(|folder| folder.exists());
            folder_exists || (abandoned && dir::areas(store).join(dir::dir_name(id)).exists())
        }
        RecordState::Downloading => abandoned,
        // Applied, or the app was replaced by something else. An app that cannot be looked at keeps its update.
        RecordState::Ready => exists.is_ok() && record.BaseStamp != store::base_stamp(root),
    }
}

/// How long ago the file or directory at `path` was last written.
fn age_of(path: &Path, now: SystemTime) -> Duration {
    let modified = fs::symlink_metadata(path).and_then(|meta| meta.modified());
    modified.ok().and_then(|modified| now.duration_since(modified).ok()).unwrap_or_default()
}

/// Deletes the abandoned prepared directories in `folder` that have no record: of a store that was deleted, or of
/// another user. `root` is the app they belong to, if that is known.
fn sweep_recordless(store: &Path, folder: &Path, root: Option<&Path>, elevated: bool, now: SystemTime) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let (name, path) = (entry.file_name(), entry.path());
        let Some(id) = dir::id_of(&name) else { continue };
        // a record of any format counts, also one that this version does not understand
        if store::record_path(store, id).exists() || age_of(&path, now) <= ABANDONED_AFTER {
            continue;
        }
        info!("Deleting {:?}, which has no record.", path);
        if let Err(e) = dir::remove_dir(&path, root, elevated) {
            warn!("Failed to delete {:?}: {:#}", path, e);
        }
    }
}
