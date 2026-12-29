//! What the `apply` command does with a package on macOS and Linux.

use super::apply_prepared::{discard, lock_app, root_of};
#[cfg(target_os = "linux")]
use super::apply_prepared_linux::apply_prepared_impl;
#[cfg(target_os = "macos")]
use super::apply_prepared_macos::apply_prepared_impl;
use super::{stage_bundle, HookRunMode};
use crate::delta::stage::{package_error, Invalid};
use crate::{dialogs, shared};
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use velopack::bundle::load_bundle_from_file;
use velopack::locator::VelopackLocator;
use velopack::store::{self, Record};

/// Builds the tree of `package` in a prepared directory and replaces the app of `locator` with it, like with an update
/// that a download prepared. The caller deletes the directory.
pub fn apply_package_impl(locator: &VelopackLocator, package: &PathBuf, hook_mode: HookRunMode) -> Result<VelopackLocator> {
    let store = store::default_store_dir()?;
    store::check_owner(&store)?;
    let _lock = lock_app(&store, &locator.get_manifest_id())?;

    let staged = stage_package(&store, &root_of(locator), package);
    if staged.as_ref().is_err_and(|e| e.is::<Invalid>()) {
        // the app would have it applied again at every start
        warn!("Deleting the package {:?}, which cannot be used.", package);
        let _ = fs::remove_file(package);
    }
    let (id, record, dir) = staged?;
    let applied = apply_prepared_impl(locator, &id, &dir, &record, hook_mode);
    // applied or not, the tree is not used again
    discard(&store::record_path(&store, &id), record);
    applied
}

fn stage_package(store: &Path, root: &Path, package: &Path) -> Result<(String, Record, PathBuf)> {
    let mut bundle = load_bundle_from_file(package).map_err(package_error)?;
    let manifest = bundle.read_manifest().map_err(package_error)?;
    let progress = dialogs::progress::show_apply_progress(&manifest.title, &manifest.version.to_string());
    let staged = stage_bundle(store, root, &manifest, &bundle, shared::is_elevated(), &|percent| {
        progress.set_progress(percent)
    });
    progress.close();
    staged
}
