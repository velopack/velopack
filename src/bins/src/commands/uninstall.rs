use crate::prepared::dir;
use crate::{dialogs, shared, windows};
use std::path::Path;
use velopack::store;
use velopack::{constants, locator::VelopackLocator};

use anyhow::{bail, Result};

pub fn uninstall(locator: &VelopackLocator, delete_self: bool) -> Result<()> {
    info!("Command: Uninstall");

    if locator.get_is_msi_install() {
        bail!("MSI installation detected. Uninstall should be performed via msiexec, not Update.exe.");
    }

    let root_path = locator.get_root_dir();
    let app_title = locator.get_manifest_title();

    // open a dialog showing indeterminate progress. we have no notion of progress
    // while deleting files or running the uninstall hook.
    let reporter = dialogs::progress::show_uninstall_progress(&app_title);

    // the real app could be running at the moment
    let _ = shared::force_stop_package(&root_path);

    // run uninstall hook
    windows::run_hook(locator, constants::HOOK_CLI_UNINSTALL, 60);

    // remove all shortcuts pointing to the app
    windows::remove_all_shortcuts_for_root_dir(&root_path);

    match store::default_store_dir() {
        Ok(store) => remove_updates(&store, &root_path, &locator.get_manifest_id()),
        Err(e) => warn!("Unable to locate the updates of the app ({}).", e),
    }

    info!("Removing directory '{:?}'", root_path);
    // Update.exe is usually running from here and cannot be deleted yet: skip it rather than log a failure. The
    // self-delete scheduled below removes it along with the directory.
    if let Err(e) = shared::remove_dir_contents_except_self(&root_path) {
        warn!("Unable to remove everything in '{:?}' ({}).", root_path, e);
    }

    let temp_dir = std::env::temp_dir();
    let temp_dir = temp_dir.join(format!("velopack_{}", locator.get_manifest_id()));

    info!("Removing directory '{:?}'", temp_dir);
    let _ = shared::remove_dir_all(&temp_dir);

    if let Err(e) = windows::registry::remove_uninstall_entry(locator) {
        error!("Unable to remove uninstall registry entry ({}).", e);
    }

    info!("Finished successfully.");
    reporter.close();
    dialogs::show_uninstall_complete(&app_title);

    if delete_self {
        if let Err(e) = windows::register_intent_to_delete_self(3, &root_path) {
            warn!("Unable to schedule self delete ({}).", e);
        }
    }

    Ok(())
}

/// Removes what the store of a user holds for the app with the given id that is installed at `root`: the updates that
/// were prepared for it, with their directories, and the folder of the app. A full uninstall of an MSI calls this too.
pub fn remove_updates(store: &Path, root: &Path, app_id: &str) {
    let elevated = shared::is_elevated();
    let Ok(lock) = store::try_lock_app(store, app_id) else {
        // a sweep removes them once the app is gone
        warn!("The app {} is busy with an update, which is left alone.", app_id);
        return;
    };
    super::discard_updates(store, root, elevated);
    // an open lock file cannot be deleted
    drop(lock);
    if let Err(e) = dir::delete_tree(&store.join("apps").join(app_id), elevated) {
        warn!("Failed to remove the folder of the app {} in {:?}: {}", app_id, store, e);
    }
}
