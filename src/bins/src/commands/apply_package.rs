//! What the `apply` command of every OS does with a package: it is built into a tree in a prepared directory, which then
//! replaces the app like an update that a download prepared.

#[cfg(target_os = "linux")]
use super::apply_prepared_linux::apply_prepared_impl;
#[cfg(target_os = "macos")]
use super::apply_prepared_macos::apply_prepared_impl;
use super::stage_bundle;
use crate::delta::stage::{package_error, Invalid};
use crate::dialogs;
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use velopack::bundle::load_bundle_from_file;
use velopack::store::Record;

#[cfg(unix)]
use {
    super::apply_prepared::{discard, lock_app, root_of},
    super::HookRunMode,
    crate::shared,
    velopack::{locator::VelopackLocator, store},
};

/// Replaces the app of `locator` with the one in `package`. The caller deletes the prepared directory.
#[cfg(unix)]
pub fn apply_package_impl(locator: &VelopackLocator, package: &Path, hook_mode: HookRunMode) -> Result<VelopackLocator> {
    let store = store::default_store_dir()?;
    store::check_owner(&store)?;
    let _lock = lock_app(&store, &locator.get_manifest_id())?;

    let (id, record, dir) = stage_package(&store, &root_of(locator), package, shared::is_elevated())?;
    let applied = apply_prepared_impl(locator, &id, &dir, &record, hook_mode);
    // applied or not, the tree is not used again
    discard(&store::record_path(&store, &id), record);
    applied
}

/// Builds the tree of `package` in a prepared directory of the app at `root`. A package that cannot be used is deleted.
/// The caller holds the lock of the app.
pub(super) fn stage_package(store: &Path, root: &Path, package: &Path, elevated: bool) -> Result<(String, Record, PathBuf)> {
    let staged = build_tree(store, root, package, elevated);
    if staged.as_ref().is_err_and(|e| e.is::<Invalid>()) {
        // the app would have it applied again at every start
        warn!("Deleting the package {:?}, which cannot be used.", package);
        let _ = fs::remove_file(package);
    }
    staged
}

fn build_tree(store: &Path, root: &Path, package: &Path, elevated: bool) -> Result<(String, Record, PathBuf)> {
    let mut bundle = load_bundle_from_file(package).map_err(package_error)?;
    let manifest = bundle.read_manifest().map_err(package_error)?;
    // the app has exited by now, and this takes as long as the package is large
    let progress = dialogs::progress::show_apply_progress(&manifest.title, &manifest.version.to_string());
    let staged = stage_bundle(store, root, &manifest, &bundle, elevated, &|percent| progress.set_progress(percent));
    progress.close();
    staged
}
