//! Applying an update on Windows: the swap of `current`, the stubs and the updater, the copy that an elevated process
//! makes of an update that a user prepared, the `apply` command of old libraries, and what is left after a kill.
#![cfg(windows)]

mod common;
use common::package::*;
use common::update::{prepare_update, Update};
use common::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;
use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack::store::{self, RecordState};
use velopack_bins::commands::apply_prepared_windows::{apply_elevated_child, Prepared};
use velopack_bins::prepared::{dir, recover, sweep};
use velopack_bins::shared::{failpoint, OperationWait};
use velopack_bins::{commands, dialogs};

const APP: &str = "SwapTestApp";
const PREVIOUS_UPDATER: &str = "the previous updater";

/// An installed app and an update that is ready for it. The app is portable, so applying the update leaves the
/// registry and the shortcuts of this machine alone.
fn portable_update() -> Update {
    dialogs::set_silent(true);
    let update = prepare_update(APP);
    fs::write(update.root.join(".portable"), "").unwrap();
    fs::write(update.root.join("Update.exe"), PREVIOUS_UPDATER).unwrap();
    // an apply leaves this file behind, and it is no part of the app
    fs::write(update.root.join(recover::SWAP_LOCK_NAME), "").unwrap();
    update
}

/// Moves the prepared directory of the update into the store, where it is when the user may not write the root.
fn in_store(mut update: Update) -> Update {
    let areas = dir::areas(&update.store);
    fs::create_dir_all(&areas).unwrap();
    let moved = areas.join(dir::dir_name(&update.id));
    fs::rename(&update.dir, &moved).unwrap();
    update.dir = moved;
    update
}

/// The place in the root of the app where an elevated process copies the update to.
fn copy_in_root(update: &Update) -> PathBuf {
    update.root.join(dir::dir_name(&update.id))
}

fn installed_version(update: &Update) -> String {
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(update.root.clone(), None)).unwrap();
    locator.get_manifest_version_full_string()
}

/// Checks that `current` of the app is exactly the new version, and that the stubs of that version are in the root.
fn assert_new_version(update: &Update) {
    let current = format!("{}/current/", update.app_id);
    let in_current = |tree: Tree| -> Tree { tree.into_iter().filter(|(path, _)| path.starts_with(&current)).collect() };
    let expected = placed(&update.app_id, &update.tree, false);
    let installed = update.installed();
    assert!(
        in_current(installed.clone()) == in_current(expected.clone()),
        "current is not the new version"
    );
    let stub = format!("{0}/{0}.exe", update.app_id);
    assert!(installed[&stub] == expected[&stub], "the stub is not the one of the new version");
    assert_eq!(installed_version(update), "2.0.0");
}

/// The updater of the new version.
fn new_updater(update: &Update) -> Item {
    update.tree["Squirrel.exe"].clone()
}

fn updater_in_root(update: &Update) -> Item {
    Item::File(fs::read(update.root.join("Update.exe")).unwrap())
}

fn apply(update: &Update) -> anyhow::Result<()> {
    commands::apply_prepared(&update.store, &update.locator(), &update.id, false, OperationWait::NoWait, false, None)
}

/// Runs the elevated child of an apply in this process, for the update as it is recorded.
fn elevated_child(update: &Update) -> anyhow::Result<()> {
    let record = update.record().unwrap();
    elevated_child_with(update, &record.FilesSHA256, &record.BaseStamp)
}

fn elevated_child_with(update: &Update, files_sha: &str, base_stamp: &str) -> anyhow::Result<()> {
    let prepared = Prepared {
        root: &update.root,
        id: &update.id,
        from: &update.dir,
        files_sha,
        base_stamp,
    };
    apply_elevated_child(&prepared, std::process::id())
}

/// Runs the update binary for the app of `update`, up to the kill point if one is given. The store of the update is
/// also the default one, which a command of old libraries uses.
fn run_update(update: &Update, args: &[&str], kill_point: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_update"));
    command
        .args(args)
        .arg("--silent")
        .arg("--rootDir")
        .arg(&update.root)
        .arg("--storeDir")
        .arg(&update.store);
    command.arg("--log").arg(update.tmp.path().join("update.log"));
    command.env("VELOPACK_TEST_STORE", &update.store).env("VELOPACK_FAILPOINT", kill_point);
    command.output().unwrap()
}

fn log_of(update: &Update) -> String {
    fs::read_to_string(update.tmp.path().join("update.log")).unwrap_or_default()
}

/// Makes `link` a junction to the directory `target`, which needs no privilege.
fn link_dir(link: &Path, target: &Path) {
    let made = Command::new("cmd.exe")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// Kills an apply at the given point. Returns the app as it was before.
fn kill_apply(update: &Update, kill_point: &str) -> Tree {
    let before = update.installed();
    let killed = run_update(update, &["apply-prepared", "--norestart", "--id", &update.id], kill_point);
    assert_eq!(killed.status.code(), Some(failpoint::EXIT_CODE), "{kill_point}: {}", log_of(update));
    before
}

/// What the next command of the updater does before anything else, and what the sweep of this app does after it.
fn sweep_command(update: &Update) {
    let swept = run_update(update, &["sweep"], "");
    assert!(swept.status.success(), "{}", log_of(update));
}

// ---- the swap

#[test]
fn an_update_replaces_the_app_its_stubs_and_its_updater() {
    let update = portable_update();
    apply(&update).unwrap();

    assert_new_version(&update);
    assert!(updater_in_root(&update) == new_updater(&update));
    assert_eq!(fs::read_to_string(update.root.join("Update.exe.old")).unwrap(), PREVIOUS_UPDATER);
    update.assert_deleted();
}

#[test]
fn the_installed_updater_applies_an_update_and_is_replaced_while_it_runs() {
    let update = portable_update();
    let updater = install_updater(update.tmp.path(), &update.root, APP);
    let mut command = Command::new(&updater);
    command.args(["apply-prepared", "--norestart", "--silent", "--id", &update.id]);
    command.arg("--rootDir").arg(&update.root).arg("--storeDir").arg(&update.store);
    command.arg("--log").arg(update.tmp.path().join("update.log"));
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", log_of(&update));

    assert_new_version(&update);
    assert!(updater_in_root(&update) == new_updater(&update));
    // the image that was running could not be replaced, so it was renamed
    assert!(fs::read(update.root.join("Update.exe.old")).unwrap() == fs::read(env!("CARGO_BIN_EXE_update")).unwrap());
    update.assert_deleted();
}

#[test]
fn an_update_for_another_version_is_not_swapped_in() {
    let update = portable_update();
    let before = update.installed();
    let record = update.record().unwrap();
    let error = elevated_child_with(&update, &record.FilesSHA256, "1:1").unwrap_err();
    assert!(format!("{error:#}").contains("prepared for another version"), "{error:#}");
    assert!(update.installed() == before, "the app was changed");
    assert!(update.dir.exists(), "an update that was not copied was deleted without being applied");
}

#[test]
fn a_previous_version_that_another_update_left_is_never_put_back() {
    let update = portable_update();
    // what an apply that was killed after its swap leaves: the version before the installed one
    let stale = update.root.join(dir::dir_name(&"c".repeat(32))).join("old");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("sq.version"), manifest_of(APP, "0.5.0")).unwrap();

    kill_apply(&update, "between-renames");
    assert!(!update.root.join("current").exists());
    sweep_command(&update);
    assert_eq!(installed_version(&update), "1.0.0");
}

// ---- kill points

#[test]
fn an_apply_that_was_killed_between_its_renames_leaves_the_previous_version_to_the_next_command() {
    let update = portable_update();
    let before = kill_apply(&update, "between-renames");
    assert!(!update.root.join("current").exists());

    sweep_command(&update);
    assert!(update.installed() == before, "the previous version is not back as it was");
    // the update is still ready for it
    apply(&update).unwrap();
    assert_new_version(&update);
    update.assert_deleted();
}

#[test]
fn an_apply_that_was_killed_after_its_swap_leaves_nothing_behind_after_a_sweep() {
    let update = portable_update();
    kill_apply(&update, "swapped");
    assert_new_version(&update);
    assert!(updater_in_root(&update) == new_updater(&update));
    assert!(update.dir.join("old").exists());

    sweep_command(&update);
    assert_new_version(&update);
    update.assert_deleted();
}

#[test]
fn an_apply_that_was_killed_while_it_replaced_the_updater_leaves_an_updater() {
    let update = portable_update();
    kill_apply(&update, "updater-moved");
    assert!(!update.root.join("Update.exe").exists());

    sweep_command(&update);
    assert_eq!(fs::read_to_string(update.root.join("Update.exe")).unwrap(), PREVIOUS_UPDATER);
    assert_new_version(&update);
    update.assert_deleted();
}

// ---- the elevated child

#[test]
fn the_elevated_child_installs_a_copy_of_what_the_user_prepared() {
    let update = in_store(portable_update());
    let other = update.root.join(dir::dir_name(&"d".repeat(32)));
    fs::create_dir_all(other.join("current")).unwrap();
    // what a process puts into the directory after the update was checked
    fs::write(update.dir.join("current").join("added.dll"), "added").unwrap();
    fs::write(update.dir.join("stubs").join("Added.exe"), "added").unwrap();

    elevated_child(&update).unwrap();
    assert_new_version(&update);
    assert!(updater_in_root(&update) == new_updater(&update));
    assert!(!update.root.join("Added.exe").exists());
    assert!(!copy_in_root(&update).exists(), "the copy is left");
    assert!(!other.exists(), "what another elevated apply left is still there");
    // the store belongs to the process that asked for the update
    assert!(update.dir.exists());
    assert_eq!(update.record().unwrap().State, RecordState::Ready);
}

/// Checks that the elevated child refuses the update after `change` was made to it, and leaves the app as it is.
fn assert_not_copied(name: &str, change: fn(&Update)) {
    let update = in_store(portable_update());
    let before = update.installed();
    change(&update);
    assert!(elevated_child(&update).is_err(), "{name}");
    assert!(update.installed() == before, "{name}: the app was changed");
    assert!(!copy_in_root(&update).exists(), "{name}: the copy is left");
}

#[test]
fn the_elevated_child_copies_only_what_the_file_list_says() {
    assert_not_copied("a changed file of the same length", |update| {
        let manifest = update.dir.join("current").join("sq.version");
        let mut content = fs::read(&manifest).unwrap();
        content[0] ^= 1;
        fs::write(manifest, content).unwrap();
    });
    assert_not_copied("a junction in the place of the tree", |update| {
        let tree = update.dir.join("current");
        fs::rename(&tree, update.dir.join("moved")).unwrap();
        link_dir(&tree, &update.root.join("current"));
    });
}

#[test]
fn the_elevated_child_refuses_another_file_list_than_the_one_that_was_checked() {
    let update = in_store(portable_update());
    let before = update.installed();
    let record = update.record().unwrap();
    let error = elevated_child_with(&update, &"0".repeat(64), &record.BaseStamp).unwrap_err();
    assert!(format!("{error:#}").contains("is not the recorded one"), "{error:#}");
    assert!(update.installed() == before, "the app was changed");
    assert!(!copy_in_root(&update).exists());
}

#[test]
fn an_update_that_an_elevated_download_left_in_the_root_is_applied_where_it_is() {
    let update = portable_update();
    elevated_child(&update).unwrap();
    assert_new_version(&update);
    assert!(!update.dir.exists());

    // such a directory is checked like any other
    let update = portable_update();
    let before = update.installed();
    fs::write(update.dir.join("current").join("added.dll"), "added").unwrap();
    let error = elevated_child(&update).unwrap_err();
    assert!(format!("{error:#}").contains("is not in the file list"), "{error:#}");
    assert!(update.installed() == before, "the app was changed");
}

#[test]
fn an_elevated_copy_that_was_killed_is_made_again_by_the_next_apply() {
    let update = in_store(portable_update());
    let before = update.installed();
    let record = update.record().unwrap();
    let (from, parent) = (update.dir.to_str().unwrap(), std::process::id().to_string());
    let child = ["apply-prepared", "--elevatedChild", "--norestart", "--id", &update.id, "--from", from];
    let checked = [
        "--filesSha",
        &record.FilesSHA256,
        "--baseStamp",
        &record.BaseStamp,
        "--parentPid",
        &parent,
    ];
    let killed = run_update(&update, &[&child[..], &checked[..]].concat(), "file-copied");
    assert_eq!(killed.status.code(), Some(failpoint::EXIT_CODE), "{}", log_of(&update));
    assert!(copy_in_root(&update).exists());
    assert!(update.installed() == before, "the app was changed");

    apply(&update).unwrap();
    assert_new_version(&update);
    update.assert_deleted();
}

// ---- the apply command of old libraries

/// Deletes the update that is ready and writes the package of the same version where an old library downloads it
/// to. Returns the packages directory of that library and the package.
fn downloaded_by_an_old_library(update: &Update) -> (PathBuf, PathBuf) {
    fs::remove_dir_all(&update.dir).unwrap();
    fs::remove_file(update.record_path()).unwrap();
    let packages = update.tmp.path().join("packages of the old library");
    fs::create_dir_all(&packages).unwrap();
    let package = packages.join(format!("{APP}-2.0.0-full.nupkg"));
    fs::write(&package, pack(APP, "2.0.0", &update.tree).bytes).unwrap();
    (packages, package)
}

fn names_in(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap().flatten();
    entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

#[test]
fn a_package_of_an_old_library_is_applied_through_a_prepared_directory() {
    for with_package in [true, false] {
        let update = portable_update();
        let (packages, package) = downloaded_by_an_old_library(&update);
        let mut args = vec!["apply", "--norestart", "--packageDir", packages.to_str().unwrap()];
        if with_package {
            args.extend(["--package", package.to_str().unwrap()]);
        }
        let applied = run_update(&update, &args, "");
        assert!(applied.status.success(), "{}", log_of(&update));

        assert_new_version(&update);
        assert!(updater_in_root(&update) == new_updater(&update));
        // the package is read where it is, and the directory of the old library never becomes the store
        assert_eq!(names_in(&packages), [format!("{APP}-2.0.0-full.nupkg")]);
        assert!(store::read_records(&update.store).is_empty(), "a record is left");
        assert!(
            !names_in(&update.root).iter().any(|name| name.starts_with(".velopack-")),
            "a directory is left"
        );
    }
}

#[test]
fn the_apply_command_without_a_package_applies_the_update_that_is_ready() {
    let update = portable_update();
    let applied = run_update(&update, &["apply", "--norestart"], "");
    assert!(applied.status.success(), "{}", log_of(&update));
    assert_new_version(&update);
    update.assert_deleted();
}

#[test]
fn a_package_that_cannot_be_used_is_deleted_and_one_that_cannot_be_applied_is_kept() {
    let update = portable_update();
    let (packages, package) = downloaded_by_an_old_library(&update);
    let before = update.installed();
    let args = ["apply", "--norestart", "--package", package.to_str().unwrap()];

    // a file of the app that is open keeps `current` from being renamed
    let open = fs::File::open(update.root.join("current").join("sq.version")).unwrap();
    assert!(!run_update(&update, &args, "").status.success());
    drop(open);
    assert!(package.exists(), "a package that can be applied later was deleted");

    fs::write(&package, "not a package").unwrap();
    assert!(!run_update(&update, &args, "").status.success());
    assert!(
        names_in(&packages).is_empty(),
        "the app would have the package applied again at every start"
    );

    assert!(update.installed() == before, "the app was changed");
    assert!(store::read_records(&update.store).is_empty(), "a record is left");
    assert!(
        !names_in(&update.root).iter().any(|name| name.starts_with(".velopack-")),
        "a directory is left"
    );
}

// ---- uninstall

#[test]
fn an_uninstall_removes_the_updates_of_the_app_from_the_store() {
    let update = in_store(portable_update());
    let other_id = "e".repeat(32);
    let mut other = update.record().unwrap();
    other.Root = update.root.with_file_name("OtherApp").to_string_lossy().into_owned();
    other.write(&store::record_path(&update.store, &other_id)).unwrap();
    drop(store::try_lock_app(&update.store, APP).unwrap());

    commands::remove_updates(&update.store, &update.root, APP);
    update.assert_deleted();
    assert!(!update.store.join("apps").join(APP).exists());
    assert!(
        store::record_path(&update.store, &other_id).exists(),
        "the update of another app was removed"
    );
}

// ---- locks

/// While an apply or Setup replaces an app, it holds the lock of the app, so nothing that another app does then
/// changes what it works with. Without that lock an app is not being replaced, and any sweep repairs it.
#[test]
fn the_sweep_of_another_app_leaves_an_app_alone_that_is_being_replaced_and_repairs_one_that_is_not() {
    let update = portable_update();
    let before = kill_apply(&update, "between-renames");
    let lock = store::try_lock_app(&update.store, APP).unwrap();
    sweep::sweep(&update.store, None, false, SystemTime::now());
    assert_eq!(update.record().unwrap().State, RecordState::Ready);
    assert!(!update.root.join("current").exists());

    drop(lock);
    sweep::sweep(&update.store, None, false, SystemTime::now());
    assert!(update.installed() == before, "the previous version is not back as it was");
    sweep::sweep(&update.store, None, false, SystemTime::now());
    update.assert_deleted();
    assert!(update.installed() == before);
}
