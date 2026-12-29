//! The `apply-prepared` command: replaces the installed app with an update that a download prepared.
//!
//! What is the same on every OS is here. The swap is the `apply_prepared_impl(locator, id, dir, record, hook_mode)` of
//! the OS. It puts `current` of the prepared directory `dir` in the place of the app of `locator` and does what belongs
//! to an update there (updater, stubs, hooks, shortcuts), asking for more rights when the app cannot be replaced
//! without them. Its caller holds the lock of the app and has checked `dir` against its file list and the installed
//! app against the stamp in `record`. The root in `record` is the resolved one, the root of `locator` need not be.
//! When it fails, the previous version is in its place. It writes no record and may leave `dir` to its caller, which
//! deletes it once the app was started again. It returns the locator of the version that is installed now.

use super::apply::{restart_after, HookRunMode};
use crate::prepared::{dir, files};
use crate::shared::{self, failpoint, OperationWait};
use anyhow::{bail, ensure, Context, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use velopack::locator::VelopackLocator;
use velopack::lockfile::LockFile;
use velopack::store::{self, Record, RecordState};

#[cfg(target_os = "linux")]
use super::apply_prepared_linux::apply_prepared_impl;
#[cfg(target_os = "macos")]
use super::apply_prepared_macos::apply_prepared_impl;
#[cfg(target_os = "windows")]
use super::apply_prepared_windows::apply_prepared_impl;

/// Applies the update with the given id to the app of `locator`. The update is checked while the app exits, and it is
/// applied only if it is exactly what was prepared for the version that is installed. An update that can never be
/// applied is deleted. When a restart was asked for, the app is started again whatever became of the update.
pub fn apply_prepared(
    store: &Path,
    locator: &VelopackLocator,
    id: &str,
    elevated: bool,
    wait: OperationWait,
    restart: bool,
    exe_args: Option<Vec<OsString>>,
) -> Result<()> {
    let root = store::resolve_root(&root_of(locator));
    let exited = std::thread::spawn(move || shared::operation_wait(wait));
    let checked = check(store, &root, &locator.get_manifest_id(), id, elevated);
    // whatever failed, the app is started again only when it has exited
    let _ = exited.join();
    // the lock of the app is released before the app starts
    let applied = checked.and_then(|(_lock, record, dir)| swap(store, locator, &root, id, record, &dir));
    let result = restart_after(locator, restart, exe_args, applied);

    remove_garbage(store, &root, elevated);
    result.map(|_| ())
}

/// Deletes the updates of the app at `root` that are garbage. An apply leaves its update to this, for after the
/// restart of the app: the user does not wait for it.
pub(super) fn remove_garbage(store: &Path, root: &Path, elevated: bool) {
    let records = store::read_records(store).into_iter();
    for (id, _) in records.filter(|(_, record)| record.State == RecordState::Garbage && store::same_root(&record.Root, root)) {
        if let Err(e) = dir::remove(store, &id, root, elevated) {
            warn!("Failed to remove the update {}: {:#}", id, e);
        }
    }
}

/// The root of the app of `locator`, as the locator has it.
pub fn root_of(locator: &VelopackLocator) -> PathBuf {
    #[cfg(target_os = "linux")]
    return locator.get_appimage_path();
    #[cfg(not(target_os = "linux"))]
    return locator.get_root_dir();
}

/// Takes the lock of an app, waiting for up to a minute: a download or another apply of the app may be about to end.
pub(super) fn lock_app(store: &Path, app_id: &str) -> Result<LockFile> {
    shared::retry_io_ex(|| store::try_lock_app(store, app_id), 1000, 60).with_context(|| format!("The app {app_id} is busy with another update"))
}

/// Takes the lock of the app and makes sure that the update is ready for the app at `root` and is what was prepared.
/// An update that is not becomes garbage. Returns the lock, the record and the prepared directory.
fn check(store: &Path, root: &Path, app_id: &str, id: &str, elevated: bool) -> Result<(LockFile, Record, PathBuf)> {
    let lock = lock_app(store, app_id)?;
    let path = store::record_path(store, id);
    let record = Record::read(&path).with_context(|| format!("The record of the update {id} cannot be read"))?;
    let Some(record) = record.filter(|record| record.State == RecordState::Ready && store::same_root(&record.Root, root)) else {
        bail!("The update {id} is not ready for the app at {root:?}.")
    };

    let verified = || -> Result<PathBuf> {
        let Some(dir) = dir::locate(store, id, root) else {
            bail!("Its directory is gone.")
        };
        // by itself, an elevated process installs nothing from a place that the user can write
        ensure!(
            !elevated || !dir.starts_with(dir::areas(store)),
            "An elevated process does not apply what is in {dir:?}."
        );
        files::verify(&dir, &record.FilesSHA256)?;
        Ok(dir)
    };
    match verified() {
        Ok(dir) => Ok((lock, record, dir)),
        Err(e) => {
            discard(&path, record);
            Err(e.context(format!("The update {id} cannot be applied")))
        }
    }
}

/// Replaces the app with the checked update in `dir`. The caller holds the lock of the app.
fn swap(store: &Path, locator: &VelopackLocator, root: &Path, id: &str, record: Record, dir: &Path) -> Result<VelopackLocator> {
    let path = store::record_path(store, id);
    // the app may have been replaced since the update was prepared, or while it was checked
    if store::base_stamp(root) != record.BaseStamp {
        discard(&path, record);
        bail!("The update {id} was prepared for another version of the app than the one at {root:?}.");
    }
    info!("Applying the update {} to {} from {:?}.", record.Asset.Version, record.AppId, dir);
    let applied = apply_prepared_impl(locator, id, dir, &record, HookRunMode::All)?;
    failpoint::hit("swapped");
    info!("Version {} was applied.", applied.get_manifest_version_full_string());
    discard(&path, record);
    Ok(applied)
}

/// Makes an update garbage: nobody applies it any more, and its directory is deleted. If the record cannot be written,
/// the next apply checks the update again and a sweep removes one that is not for the installed version.
pub(super) fn discard(path: &Path, mut record: Record) {
    record.State = RecordState::Garbage;
    if let Err(e) = record.write(path) {
        warn!("Failed to write the record {:?}: {}", path, e);
    }
}
