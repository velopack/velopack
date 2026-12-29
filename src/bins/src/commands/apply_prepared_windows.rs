//! Windows: replaces the `current` directory of an app with the one that an update prepared.

use super::apply_package::stage_package;
use super::apply_prepared::{discard, lock_app};
use super::HookRunMode;
use crate::dialogs::progress::ProgressReporter;
use crate::prepared::files::{self, Entry};
use crate::prepared::{adopt, dir, recover};
use crate::shared::{self, failpoint, swap_windows};
use crate::{dialogs, windows};
use anyhow::{bail, ensure, Context, Result};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::Duration;
use velopack::bundle::{self, Manifest};
use velopack::constants;
use velopack::locator::{auto_locate_app_manifest, LocationContext, VelopackLocator};
use velopack::lockfile::LockFile;
use velopack::misc;
use velopack::process::{self, WaitResult};
use velopack::store::{self, Record};

/// An update as the process that replaces the app gets it. An elevated process gets all of it by argument.
pub struct Prepared<'a> {
    /// The resolved root of the app.
    pub root: &'a Path,
    pub id: &'a str,
    /// The prepared directory of the update: the one in the root, or the one in the store, which is moved or copied
    /// into the root.
    pub from: &'a Path,
    /// The SHA-256 of the file list of the update.
    pub files_sha: &'a str,
    /// The stamp of the version that the update was made for.
    pub base_stamp: &'a str,
}

/// Replaces `current` of the app of `locator` with `current` of the prepared directory `dir`.
pub fn apply_prepared_impl(locator: &VelopackLocator, id: &str, dir: &Path, record: &Record, hook_mode: HookRunMode) -> Result<VelopackLocator> {
    let root = store::resolve_root(&locator.get_root_dir());
    let elevated = shared::is_elevated();
    let lock = lock_swap(&root, elevated)?;
    replace_or_elevate(locator, &prepared(&root, id, dir, record), lock, hook_mode, elevated)
}

/// What the `apply` command does with a package: it builds the tree of the package in a prepared directory and
/// replaces the app with it like with an update that a download prepared.
pub fn apply_package_impl(locator: &VelopackLocator, package: &Path, hook_mode: HookRunMode) -> Result<VelopackLocator> {
    let store = store::default_store_dir()?;
    let root = store::resolve_root(&locator.get_root_dir());
    let elevated = shared::is_elevated();
    let _app_lock = lock_app(&store, &locator.get_manifest_id())?;
    let swap_lock = lock_swap(&root, elevated)?;

    let (id, record, dir) = stage_package(&store, &root, package, elevated)?;
    let applied = replace_or_elevate(locator, &prepared(&root, &id, &dir, &record), swap_lock, hook_mode, elevated);
    // applied or not, the tree is not used again
    discard(&store::record_path(&store, &id), record);
    applied
}

/// Runs `work` while the progress dialog of the update to the version of `manifest` is open.
fn with_progress<T>(manifest: &Manifest, work: impl FnOnce(&dyn ProgressReporter) -> T) -> T {
    let reporter = dialogs::progress::show_apply_progress(&manifest.title, &manifest.version.to_string());
    let result = work(reporter.as_ref());
    reporter.close();
    result
}

fn prepared<'a>(root: &'a Path, id: &'a str, dir: &'a Path, record: &'a Record) -> Prepared<'a> {
    Prepared {
        root,
        id,
        from: dir,
        files_sha: &record.FilesSHA256,
        base_stamp: &record.BaseStamp,
    }
}

/// Takes the swap lock of the app at `root`. `None`: this user may not write the root, so an elevated process has to
/// replace the app.
fn lock_swap(root: &Path, elevated: bool) -> Result<Option<LockFile>> {
    match recover::lock_swap(root, recover::SWAP_LOCK_WAIT) {
        Err(e) if !elevated && shared::is_error_permission_denied(&e) => Ok(None),
        result => result,
    }
}

/// Replaces the app with the update: in this process when it has the swap lock of the root, else in an elevated one,
/// after the consent of the user.
fn replace_or_elevate(
    locator: &VelopackLocator,
    update: &Prepared,
    lock: Option<LockFile>,
    hook_mode: HookRunMode,
    elevated: bool,
) -> Result<VelopackLocator> {
    let Some(lock) = lock else {
        let manifest = manifest_of(update.from)?;
        info!("Replacing the app in {:?} needs an administrator.", update.root);
        run_elevated_child(update)?;
        return Ok(locator.clone_self_with_new_manifest(&manifest));
    };
    let replaced = replace(locator, update, lock, hook_mode, elevated);
    if replaced.is_err() {
        // the app is started again next, so a previous version that could not be moved back in time is put back now
        if let Err(e) = recover::recover(None, update.root, recover::SWAP_LOCK_WAIT) {
            error!("Failed to put the previous version back: {:#}", e);
        }
    }
    replaced
}

/// The `apply-prepared --elevatedChild` command: replaces the app for a process that may not write the root. That
/// process holds the lock of the app and has checked the update. This one opens no store. What it installs is in
/// the root by then, has the rights of the root and is checked there, so the app gets exactly what was checked.
pub fn apply_elevated_child(update: &Prepared, parent_pid: u32) -> Result<()> {
    let root = update.root;
    shared::keep_running(parent_pid);
    recover::recover(None, root, recover::SWAP_LOCK_WAIT)?;
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.to_path_buf(), None))?;
    let lock = lock_swap(root, true)?;
    replace_or_elevate(&locator, update, lock, HookRunMode::All, true)?;
    // nobody but an elevated process can delete the directory, which holds the previous version now
    let dir = root.join(dir::dir_name(update.id));
    if let Err(e) = dir::remove_dir(&dir, Some(root), true) {
        warn!("Failed to remove {:?}: {:#}", dir, e);
    }
    Ok(())
}

fn is_same_dir(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

fn manifest_of(dir: &Path) -> Result<Manifest> {
    let path = store::manifest_path(&dir.join("current"));
    let text = fs::read_to_string(&path).with_context(|| format!("Failed to read {path:?}"))?;
    Ok(bundle::read_manifest_from_string(&text)?)
}

/// Replaces the app with the update, in this process. `_lock` is the swap lock of the root.
fn replace(locator: &VelopackLocator, update: &Prepared, _lock: LockFile, hook_mode: HookRunMode, elevated: bool) -> Result<VelopackLocator> {
    let root = update.root;
    let dir = root.join(dir::dir_name(update.id));
    let remove = || {
        if let Err(e) = dir::remove_dir(&dir, Some(root), elevated) {
            warn!("Failed to remove {:?}: {:#}", dir, e);
        }
    };
    // an elevated process starts after a prompt, and nothing is put into the root for an app that was replaced meanwhile
    swap_windows::check_base(root, update.base_stamp)?;
    let (entries, copied) = match bring_in(update, &dir, elevated) {
        Ok(brought) => brought,
        Err(e) => {
            // what cannot be applied from the root is not left there
            remove();
            return Err(e);
        }
    };
    let replaced = swap(locator, update, &dir, &entries, hook_mode, elevated);
    if replaced.is_err() && copied {
        // the update is still whole where it was copied from
        remove();
    }
    replaced
}

/// Makes `dir`, the prepared directory of the update in the root, hold the update: checked, and with nothing in it
/// that the user who prepared it can still change. Returns its file list, and whether it is a copy of an update
/// that is still where it was.
fn bring_in(update: &Prepared, dir: &Path, elevated: bool) -> Result<(Vec<Entry>, bool)> {
    if is_same_dir(update.from, dir) {
        if !elevated {
            return Ok((files::read(dir, update.files_sha)?, false));
        }
        // This changes nothing in what an elevated process made, and it finishes what an apply left that was stopped
        // after it moved the tree here.
        adopt::adopt(dir)?;
        return Ok((files::verify(dir, update.files_sha)?, false));
    }
    // what an apply that was killed left goes first
    dir::remove_dir(dir, Some(update.root), elevated)?;
    info!("Taking the update from {:?} to {:?}.", update.from, dir);
    // the manifest there is not checked yet: only the dialog takes its words from it
    with_progress(&manifest_of(update.from)?, |reporter| {
        reporter.set_indeterminate();
        move_or_copy(update, dir)
    })
}

/// Creates `dir` and takes the update of another prepared directory into it. The tree, which is the large part, is
/// moved when it is on the volume of the root, and copied when it is not or cannot be moved now. Until it is
/// moved, the update is whole where it was, and from then on it is whole in `dir`.
fn move_or_copy(update: &Prepared, dir: &Path) -> Result<(Vec<Entry>, bool)> {
    let from = adopt::real_dir(update.from)?;
    ensure!(
        from.file_name().and_then(dir::id_of) == Some(update.id),
        "{from:?} is not the prepared directory of the update {}.",
        update.id
    );
    // what is created in the root gets its access rights, which a tree that is moved there has yet to be given
    fs::create_dir(dir).with_context(|| format!("Failed to create {dir:?}"))?;
    let entries = files::read(&from, update.files_sha)?;
    files::write(dir, &entries)?;
    let (tree, small): (Vec<Entry>, Vec<Entry>) = entries.iter().cloned().partition(|entry| entry.path.starts_with("current/"));
    let open = |path: &str| adopt::open_file(&from, path);
    files::copy(&small, dir, &open)?;

    let to = adopt::real_dir(dir)?.join("current");
    // antivirus may still hold a file that was just written or read, and with it the tree
    let moved = misc::retry_io(|| adopt::move_dir(&from.join("current"), &to));
    if let Err(e) = moved {
        info!("Copying the tree, because it cannot be moved: {:#}", e);
        files::copy(&tree, dir, &open)?;
        return Ok((entries, true));
    }
    failpoint::hit("tree-moved");
    adopt::adopt(dir)?;
    failpoint::hit("tree-adopted");
    Ok((files::verify(dir, update.files_sha)?, false))
}

/// Replaces the app with the update in `dir`, its prepared directory in the root, which holds what `entries` lists.
fn swap(
    locator: &VelopackLocator,
    update: &Prepared,
    dir: &Path,
    entries: &[Entry],
    hook_mode: HookRunMode,
    elevated: bool,
) -> Result<VelopackLocator> {
    let root = update.root;
    let manifest = manifest_of(dir)?;
    let new_locator = locator.clone_self_with_new_manifest(&manifest);
    let (old_version, new_version) = (locator.get_manifest_version(), new_locator.get_manifest_version());
    info!("Applying version {} to the installed {}.", new_version, old_version);

    if !windows::prerequisite::prompt_and_install_all_missing(
        &manifest.title,
        &new_version.to_string(),
        &manifest.runtime_dependencies,
        Some(&old_version),
    )? {
        bail!("Stopping apply. Pre-requisites are missing and user cancelled.");
    }

    with_progress(&manifest, |reporter| -> Result<()> {
        reporter.set_indeterminate();
        if hook_mode == HookRunMode::All {
            windows::run_hook(locator, constants::HOOK_CLI_OBSOLETE, 15);
        }
        let _ = shared::force_stop_package(root);
        let old_main_exe = locator.get_manifest().main_exe;
        swap_windows::replace(root, update.id, update.base_stamp, entries, &old_main_exe, elevated)?;

        // the new version is installed: nothing fails the update from here on
        if !locator.get_is_portable() {
            if let Err(e) = windows::registry::update_uninstall_entry(locator, &new_locator) {
                warn!("Failed to update uninstall entry ({}).", e);
            }
        }
        if hook_mode != HookRunMode::None {
            windows::run_hook(&new_locator, constants::HOOK_CLI_UPDATED, 15);
        }
        if !locator.get_is_portable() {
            windows::create_or_update_manifest_lnks(&new_locator, Some(locator));
        }
        Ok(())
    })?;
    Ok(new_locator)
}

/// Starts the elevated process that replaces the app, which asks the user for consent, and waits for it.
fn run_elevated_child(update: &Prepared) -> Result<()> {
    run_elevated(&std::env::current_exe()?, elevated_child_args(update, std::process::id()))
}

/// The arguments that the elevated child of the process `parent_pid` is started with.
pub fn elevated_child_args(update: &Prepared, parent_pid: u32) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["apply-prepared".into(), "--elevatedChild".into(), "--norestart".into()];
    let values: [(&str, OsString); 6] = [
        ("--id", update.id.into()),
        ("--from", update.from.into()),
        ("--filesSha", update.files_sha.into()),
        ("--baseStamp", update.base_stamp.into()),
        ("--parentPid", parent_pid.to_string().into()),
        ("--rootDir", update.root.into()),
    ];
    for (name, value) in values {
        args.extend([name.into(), value]);
    }
    if dialogs::get_silent() {
        args.push("--silent".into());
    }
    args
}

/// Repairs the app at `root`, which this user may not write, after a swap that was interrupted: with the updater of
/// the app in an elevated process, after the consent of the user.
pub fn recover_elevated(root: &Path) -> Result<()> {
    info!("Repairing the app in {:?} needs an administrator.", root);
    let args: Vec<OsString> = vec!["sweep".into(), "--elevatedChild".into(), "--rootDir".into(), root.into()];
    run_elevated(&root.join("Update.exe"), args)
}

fn run_elevated(exe: &Path, args: Vec<OsString>) -> Result<()> {
    // the window is shown, because a process without one cannot show a dialog
    let child = process::run_process_as_admin(exe, args, None::<&Path>, true)?;
    info!("Waiting for the elevated process {} to exit...", child.pid());
    match process::wait_for_process_to_exit(child, Some(Duration::from_secs(10 * 60)))? {
        WaitResult::WaitTimeout => bail!("The elevated process has not exited within 10 minutes."),
        WaitResult::ExitCode(code) if code != 0 => bail!("The elevated process has exited with the error code {code}."),
        _ => Ok(()),
    }
}
