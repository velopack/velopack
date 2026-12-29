use super::apply_prepared::{remove_garbage, root_of};
use crate::shared::{self, OperationWait};
use anyhow::{anyhow, Result};
use std::{ffi::OsString, path::PathBuf};
use velopack::{constants, locator::VelopackLocator, store};

#[cfg(unix)]
use super::apply_package::apply_package_impl;
#[cfg(target_os = "windows")]
use super::apply_prepared_windows::apply_package_impl;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HookRunMode {
    /// Do not run any hooks.
    None,
    /// Run all hooks (pre and post).
    All,
    /// Only run post-apply hooks (e.g. --veloapp-updated). Used during legacy migration
    /// where the obsolete hook is irrelevant but the app needs to know it was updated.
    PostOnly,
}

/// The `apply` command, which old libraries use: applies the given package to the app of `locator`. When a restart was
/// asked for, the app is started again whatever became of the update.
pub fn apply(
    locator: &VelopackLocator,
    restart: bool,
    wait: OperationWait,
    package: Option<&PathBuf>,
    exe_args: Option<Vec<OsString>>,
    hook_mode: HookRunMode,
) -> Result<VelopackLocator> {
    shared::operation_wait(wait);

    let applied = match package {
        Some(package) => {
            info!(
                "Getting ready to apply package to {} ver {}: {:?}",
                locator.get_manifest_id(),
                locator.get_manifest_version_full_string(),
                package
            );
            apply_package_impl(locator, package, hook_mode).map_err(|e| anyhow!("Error applying package: {:#}", e))
        }
        None => Err(anyhow!(
            "Failed to locate full package to apply. Please provide with the --package {{path}} argument"
        )),
    };
    if let Ok(applied_locator) = &applied {
        info!(
            "Package version {} applied successfully.",
            applied_locator.get_manifest_version_full_string()
        );
    }
    let result = restart_after(locator, restart, exe_args, applied);
    // after the restart: the prepared directory that the package was applied from
    if let Ok(store) = store::default_store_dir() {
        remove_garbage(&store, &store::resolve_root(&root_of(locator)), shared::is_elevated());
    }
    result
}

/// The exit rule of every apply: when a restart was asked for, the app is started again whatever became of the update,
/// as the new version if `applied` has one. An app that is started this way does not apply an update by itself, so an
/// update that fails cannot loop.
pub(super) fn restart_after(
    locator: &VelopackLocator,
    restart: bool,
    exe_args: Option<Vec<OsString>>,
    applied: Result<VelopackLocator>,
) -> Result<VelopackLocator> {
    if restart {
        // the new version of the app can have other metadata
        let installed = applied.as_ref().unwrap_or(locator);
        let started = shared::start_package(installed, exe_args, Some(constants::HOOK_ENV_RESTART));
        if applied.is_ok() {
            started?;
        } else if let Err(e) = started {
            error!("Failed to start the app again: {}", e);
        }
    }
    applied
}
