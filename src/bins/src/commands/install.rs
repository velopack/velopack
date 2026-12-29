use super::apply_prepared::{discard, lock_app, remove_garbage};
use super::stage_bundle;
use crate::prepared::{dir, files, recover};
use crate::setup_errors::SetupError;
use crate::shared::swap_windows;
use crate::{dialogs, shared, windows};
use velopack::bundle::{BundleZip, Manifest};
use velopack::locator::*;
use velopack::store::{self, Record};
use velopack::{constants, wide_strings::string_to_wide, windows_channel_tag};

use ::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use anyhow::Result;
use pretty_bytes_rust::{pretty_bytes, PrettyBytesOptions};
use std::{
    ffi::OsString,
    fs::{self},
    path::{Path, PathBuf},
    time::Duration,
};

/// Installs the given package: an update of an app that may have no previous version. If `channel_override` is set,
/// the installed manifest's `<channel>` is rewritten to it before any hooks run or the app is launched.
pub fn install(pkg: &mut BundleZip, install_to: Option<&PathBuf>, start_args: Option<Vec<OsString>>, channel_override: Option<&str>) -> Result<()> {
    // find and parse nuspec
    info!("Reading package manifest...");
    let app = pkg.read_manifest()?;

    info!("Package manifest loaded successfully.");
    info!("    Package ID: {}", app.id);
    info!("    Package Version: {}", app.version);
    info!("    Package Title: {}", app.title);
    info!("    Package Authors: {}", app.authors);
    info!("    Package Description: {}", app.description);
    info!("    Package Machine Architecture: {}", app.machine_architecture);
    info!("    Package Runtime Dependencies: {}", app.runtime_dependencies);

    if !windows::prerequisite::prompt_and_install_all_missing(&app.title, &app.version.to_string(), &app.runtime_dependencies, None)? {
        info!("Cancelling setup. Pre-requisites not installed.");
        return Ok(());
    }

    info!("Determining install directory...");
    let root_path = match install_to {
        // the record of the install holds the full path of the root
        Some(path) => std::env::current_dir()?.join(path),
        None => windows::known_path::get_local_app_data()?.join(&app.id),
    };

    // path needs to exist for future operations (disk space etc)
    if !root_path.exists() {
        shared::retry_io(|| fs::create_dir_all(&root_path))?;
    }

    info!("Installation Directory: {:?}", root_path);

    // do we have enough disk space?
    let (_, extracted_size) = pkg.calculate_size();
    let required_space = extracted_size + (50 * 1000 * 1000); // velopack overhead

    let mut free_space: u64 = 0;
    let root_pcwstr = string_to_wide(&root_path);
    if let Ok(()) = unsafe { GetDiskFreeSpaceExW(root_pcwstr.as_pcwstr(), None, None, Some(&mut free_space)) } {
        if free_space < required_space {
            return Err(SetupError::InsufficientDiskSpace {
                app_title: app.title.clone(),
                required_space: format_disk_space(required_space),
                available_space: format_disk_space(free_space),
            }
            .into());
        }
    }

    info!(
        "There is {} free space available at destination, this package requires {}.",
        format_disk_space(free_space),
        format_disk_space(required_space)
    );

    // does this app support this OS / architecture?
    if !app.os_min_version.is_empty() && !windows::is_os_version_or_greater(&app.os_min_version)? {
        return Err(SetupError::OsVersionRequired {
            app_title: app.title.clone(),
            os_version: app.os_min_version.clone(),
        }
        .into());
    }

    if !app.machine_architecture.is_empty() && !windows::is_cpu_architecture_supported(&app.machine_architecture)? {
        return Err(SetupError::CpuArchUnsupported {
            app_title: app.title.clone(),
            machine_arch: app.machine_architecture.clone(),
        }
        .into());
    }

    // a swap that was interrupted left the installed version in a prepared directory
    let root = store::resolve_root(&root_path);
    if let Err(e) = recover::recover(None, &root, recover::SWAP_LOCK_WAIT) {
        warn!("Failed to repair the existing install: {:#}", e);
    }

    // the main executable of the version that is replaced, if there is one
    let mut previous_main_exe = String::new();
    // does the target directory exist and have files? (eg. already installed)
    if !shared::is_dir_empty(&root_path) {
        // the target directory is not empty, and not dead
        let installed = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root_path.clone(), None)).ok();
        let installed_version = installed.as_ref().map(|loc| loc.get_manifest_version());
        if !dialogs::show_overwrite_repair_dialog(&app.title, &app.version, &root_path, installed_version.as_ref()) {
            // user cancelled overwrite prompt
            error!("Directory already exists, and user cancelled overwrite.");
            return Ok(());
        }
        info!("User chose to overwrite existing installation.");

        shared::force_stop_package(&root_path).map_err(|z| SetupError::StopApplicationFailed {
            app_title: app.title.clone(),
            error: z.to_string(),
        })?;
        previous_main_exe = installed.map(|loc| loc.get_manifest().main_exe).unwrap_or_default();
    }

    if pkg.find_zip_file(|name| name.ends_with("Squirrel.exe")).is_none() {
        return Err(SetupError::UpdateExeMissing {
            app_title: app.title.clone(),
        }
        .into());
    }

    // both locks are held until the new version is in place, as by every apply
    info!("Acquiring lock...");
    let store = store::default_store_dir()?;
    let app_lock = lock_app(&store, &app.id)?;
    let swap_lock = recover::lock_swap(&root, Duration::ZERO)?;

    let tx = if dialogs::get_silent() {
        info!("Will not show splash because silent mode is on.");
        let (tx, _) = std::sync::mpsc::channel::<i16>();
        tx
    } else {
        info!("Reading splash image...");
        let splash_bytes = pkg.get_splash_bytes();
        windows::splash::show_splash_dialog(
            app.title.clone(),
            app.version.to_string(),
            splash_bytes,
            windows::splash::SplashOptions {
                splash_progress_color: Some(app.splash_progress_color.clone()),
            },
        )
    };

    info!("Starting installation!");
    let elevated = shared::is_elevated();
    let staged = stage_bundle(&store, &root, &app, pkg, elevated, &|p| {
        let _ = tx.send(((p as f32) / 100.0 * 90.0) as i16);
    });
    let replaced = staged.and_then(|(id, record, _)| {
        let replaced = replace(&root, &app, &previous_main_exe, &id, &record, elevated);
        // replaced or not, the tree in the prepared directory is not used again
        discard(&store::record_path(&store, &id), record);
        replaced
    });
    let installed = replaced.and_then(|()| {
        let _ = tx.send(95);
        finish(&root, &app, elevated, channel_override)
    });
    let _ = tx.send(100);
    drop((swap_lock, app_lock));
    let _ = tx.send(windows::splash::MSG_CLOSE);

    let started = installed.and_then(|locator| {
        info!("Installation completed successfully!");
        if !dialogs::get_silent() {
            info!("Starting app...");
            shared::start_package(&locator, start_args, Some(constants::HOOK_ENV_FIRSTRUN))?;
        }
        Ok(())
    });
    // After the start of the app, so that the user does not wait for it. If the swap was interrupted, this puts the
    // previous version back.
    remove_garbage(&store, &root, elevated);
    started
}

fn format_disk_space(bytes: u64) -> String {
    pretty_bytes(
        bytes,
        Some(PrettyBytesOptions {
            use_1024_instead_of_1000: Some(false),
            number_of_decimal: Some(2),
            remove_zero_decimal: Some(false),
        }),
    )
}

/// Puts the new version, which is in the prepared directory with the given id, in the place of the previous one, if
/// there is one.
fn replace(root: &Path, app: &Manifest, previous_main_exe: &str, id: &str, record: &Record, elevated: bool) -> Result<()> {
    let dir = root.join(dir::dir_name(id));
    if !dir.join("current").join(&app.main_exe).exists() {
        return Err(SetupError::MainExeMissing {
            app_title: app.title.clone(),
        }
        .into());
    }
    let entries = files::read(&dir, &record.FilesSHA256)?;
    let had_previous = store::app_path(root).exists();
    if had_previous {
        // it may have been started again while the package was extracted
        let _ = shared::force_stop_package(root);
    }
    swap_windows::replace(root, id, &record.BaseStamp, &entries, previous_main_exe, elevated).map_err(|e| {
        // only a version that is there can be in the way
        if had_previous {
            error!("Failed to replace the existing version: {:#}", e);
            return SetupError::RemoveExistingDirFailed {
                app_title: app.title.clone(),
            }
            .into();
        }
        e
    })?;
    // the swap only logs an updater that it could not put in place, and without one the app can never update
    if !root.join("Update.exe").exists() {
        return Err(SetupError::UpdateExeMissing {
            app_title: app.title.clone(),
        }
        .into());
    }
    Ok(())
}

/// Does what belongs to an install once the new version is in place. Returns the locator of the installed app.
fn finish(root: &Path, app: &Manifest, elevated: bool, channel_override: Option<&str>) -> Result<VelopackLocator> {
    // what marks or belongs to an install of another kind, or to an older one
    for marker in [".msi-installed", ".portable", ".dead"] {
        let _ = fs::remove_file(root.join(marker));
    }
    let _ = dir::delete_tree(&root.join("packages"), elevated);
    shared::delete_app_prefixed_folders(root);

    let locator = VelopackLocator::new_with_manifest(create_config_from_root_dir(root), app.clone());

    // must happen before the install hook runs / the app is launched, so they see the new channel
    if let Some(channel) = channel_override {
        info!("Applying channel override '{}' to installed manifest...", channel);
        if let Err(e) = windows_channel_tag::patch_installed_channel(root, channel) {
            warn!("Failed to apply channel override (non-fatal): {}", e);
        }
    }

    if locator.get_manifest_shortcut_locations() != ShortcutLocationFlags::NONE {
        info!("Creating shortcuts...");
        windows::create_or_update_manifest_lnks(&locator, None);
    }

    info!("Starting process install hook");
    if !windows::run_hook(&locator, constants::HOOK_CLI_INSTALL, 30) {
        dialogs::show_install_hook_warning(&locator.get_manifest_title());
    }

    windows::registry::write_uninstall_entry(&locator)?;
    Ok(locator)
}

#[cfg(test)]
mod tests {
    #[test]
    fn format_disk_space_uses_byte_units() {
        assert_eq!(super::format_disk_space(832_980_000), "832.98 MB");
    }
}
