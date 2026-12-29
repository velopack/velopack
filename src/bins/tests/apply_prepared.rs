//! The `apply-prepared` command up to the swap: only an update that is ready for the installed app and exactly what
//! was prepared gets that far, and what can never be applied is deleted. The swap itself has its tests per OS.

mod common;
use common::update::{prepare_update, Update};
use common::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use velopack::store::{self, Record, RecordState};
use velopack_bins::commands;
use velopack_bins::prepared::{dir, files};
use velopack_bins::shared::OperationWait;

const APP: &str = "ApplyTestApp";

/// Applies the update, without waiting for a process and without starting the app. Returns the error.
fn refused(update: &Update, elevated: bool) -> String {
    let (store, locator) = (&update.store, update.locator());
    let result = commands::apply_prepared(store, &locator, &update.id, elevated, OperationWait::NoWait, false, None);
    format!("{:#}", result.unwrap_err())
}

/// The manifest file of the new version in the prepared directory, on Linux the new AppImage.
fn new_manifest(update: &Update) -> PathBuf {
    store::manifest_path(&update.dir.join("current"))
}

#[test]
fn an_update_that_is_not_ready_for_the_app_is_left_alone() {
    let update = prepare_update(APP);
    let before = update.installed();
    let ready = update.record().unwrap();
    let not_ready = [
        Record {
            State: RecordState::Downloading,
            ..ready.clone()
        },
        Record {
            Root: update.root.with_file_name("Other").to_string_lossy().into_owned(),
            ..ready.clone()
        },
    ];
    for changed in not_ready {
        changed.write(&update.record_path()).unwrap();
        let error = refused(&update, false);
        assert!(error.contains("is not ready for the app"), "{error}");
        let record = update.record().unwrap();
        assert_eq!((record.State, record.Root), (changed.State, changed.Root));
    }
    ready.write(&update.record_path()).unwrap();

    // an update that nobody recorded
    let other_id = "a".repeat(32);
    let result = commands::apply_prepared(&update.store, &update.locator(), &other_id, false, OperationWait::NoWait, false, None);
    assert!(format!("{:#}", result.unwrap_err()).contains("cannot be read"));

    files::verify(&update.dir, &ready.FilesSHA256).unwrap();
    assert!(update.installed() == before, "the app was changed");
}

/// Checks that the update is refused and deleted after `change` was made to it, and that the app is left as it is.
fn assert_never_applied(name: &str, change: fn(&Update)) {
    let update = prepare_update(APP);
    let before = update.installed();
    change(&update);
    let error = refused(&update, false);
    assert!(error.contains("cannot be applied"), "{name}: {error}");
    update.assert_deleted();
    assert!(update.installed() == before, "{name}: the app was changed");
}

#[test]
fn a_tree_that_is_not_what_was_prepared_is_never_applied() {
    let changes: [(&str, fn(&Update)); 5] = [
        ("a changed file of the same length", |update| {
            let mut content = fs::read(new_manifest(update)).unwrap();
            content[0] ^= 1;
            fs::write(new_manifest(update), content).unwrap();
        }),
        ("a missing file", |update| fs::remove_file(new_manifest(update)).unwrap()),
        ("a file that is not listed", |update| {
            fs::create_dir_all(update.dir.join("updater")).unwrap();
            fs::write(update.dir.join("updater/added.dll"), "added").unwrap();
        }),
        ("a changed list", |update| {
            let list = update.dir.join("files.txt");
            let text = fs::read_to_string(&list).unwrap();
            fs::write(list, text + "file\t00\t0\tcurrent/added\n").unwrap();
        }),
        ("a record with another list", |update| {
            let mut record = update.record().unwrap();
            record.FilesSHA256 = "0".repeat(64);
            record.write(&update.record_path()).unwrap();
        }),
    ];
    for (name, change) in changes {
        assert_never_applied(name, change);
    }
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_a_prepared_file_is_never_applied() {
    assert_never_applied("a link", |update| {
        let file = fs::canonicalize(new_manifest(update)).unwrap();
        let moved = update.dir.join("moved");
        fs::rename(&file, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &file).unwrap();
    });
}

#[test]
fn an_update_without_its_directory_is_deleted() {
    let update = prepare_update(APP);
    fs::remove_dir_all(&update.dir).unwrap();
    let error = refused(&update, false);
    assert!(error.contains("Its directory is gone"), "{error}");
    update.assert_deleted();
}

#[test]
fn an_update_for_another_version_than_the_installed_one_is_not_applied() {
    let update = prepare_update(APP);
    // what Setup, an MSI or another user does: the app is replaced after the update was prepared for it
    let manifest = store::manifest_path(&store::app_path(&update.root));
    let mut content = fs::read(&manifest).unwrap();
    content.push(b'\n');
    fs::write(manifest, content).unwrap();
    let before = update.installed();

    let error = refused(&update, false);
    assert!(error.contains("was prepared for another version"), "{error}");
    update.assert_deleted();
    assert!(update.installed() == before, "the app was changed");
}

#[test]
fn an_elevated_process_does_not_apply_what_is_in_the_store() {
    let update = prepare_update(APP);
    let before = update.installed();
    // where the directory is when the user may not write the home of the app
    let in_store = dir::areas(&update.store).join(dir::dir_name(&update.id));
    fs::create_dir_all(in_store.parent().unwrap()).unwrap();
    fs::rename(&update.dir, &in_store).unwrap();

    let error = refused(&update, true);
    assert!(error.contains("An elevated process does not apply"), "{error}");
    update.assert_deleted();
    assert!(update.installed() == before, "the app was changed");
}

#[test]
fn an_apply_waits_while_the_app_is_busy() {
    let update = prepare_update(APP);
    fs::remove_dir_all(&update.dir).unwrap();
    let lock = store::try_lock_app(&update.store, APP).unwrap();

    std::thread::scope(|scope| {
        let apply = scope.spawn(|| refused(&update, false));
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            update.record().unwrap().State,
            RecordState::Ready,
            "changed under the lock of another process"
        );
        drop(lock);
        apply.join().unwrap();
    });
    update.assert_deleted();
}

/// Whatever becomes of the update, the app is started again once it has exited, and it is told that it was.
#[cfg(target_os = "linux")]
#[test]
fn the_app_is_started_again_when_its_update_is_not_applied() {
    use std::os::unix::fs::PermissionsExt;

    let update = prepare_update(APP);
    // the process that is waited for leaves a file behind when it ends
    let exited = update.tmp.path().join("exited.txt");
    let ends = format!("sleep 1; touch '{}'", exited.display());
    let mut running = Command::new("sh").args(["-c", &ends]).spawn().unwrap();
    // an app that writes down how it was started, and nothing when it is started too early; with it the update is for
    // another version than the installed one
    let started = update.tmp.path().join("started.txt");
    let script = format!(
        "#!/bin/sh\n[ -e '{1}' ] || exit 1\necho \"$VELOPACK_RESTART $*\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
        started.display(),
        exited.display()
    );
    fs::write(&update.root, script).unwrap();
    fs::set_permissions(&update.root, fs::Permissions::from_mode(0o755)).unwrap();

    let wait = OperationWait::WaitPid(running.id());
    let args = Some(vec!["--one".into(), "two".into()]);
    let result = commands::apply_prepared(&update.store, &update.locator(), &update.id, false, wait, true, args);
    assert!(result.is_err());
    assert!(running.try_wait().unwrap().is_some(), "returned while the app was still running");
    for _ in 0..100 {
        if started.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fs::read_to_string(&started).unwrap(), "true --one two\n");
    update.assert_deleted();
}

// ---- the command

/// Runs the command for the app of `update` with the update binary at `updater`. It must fail. Returns its log.
fn failed_command(update: &Update, updater: &Path, args: &[&str]) -> String {
    let log = update.tmp.path().join("update.log");
    let _ = fs::remove_file(&log);
    let mut command = Command::new(updater);
    command.arg("apply-prepared").args(args).arg("--norestart");
    command.arg("--rootDir").arg(&update.root).arg("--storeDir").arg(&update.store);
    command.arg("--log").arg(&log);
    assert!(!command.output().unwrap().status.success());
    fs::read_to_string(log).unwrap()
}

#[test]
fn the_command_needs_the_id_of_an_update() {
    let update = prepare_update(APP);
    let updater = install_updater(update.tmp.path(), &update.root, APP);
    for args in [&[][..], &["--id", "../../other"]] {
        let log = failed_command(&update, &updater, args);
        assert!(log.contains("Please provide --rootDir and --id"), "{args:?}: {log}");
    }
    assert_eq!(update.record().unwrap().State, RecordState::Ready);
    assert!(update.dir.exists());
}

#[test]
fn the_command_deletes_an_update_that_is_not_what_was_prepared() {
    let update = prepare_update(APP);
    let updater = install_updater(update.tmp.path(), &update.root, APP);
    let before = update.installed();
    fs::write(update.dir.join("files.txt"), "").unwrap();

    let log = failed_command(&update, &updater, &["--id", &update.id]);
    assert!(log.contains("file list"), "the log does not say why: {log}");
    update.assert_deleted();
    assert!(update.installed() == before, "the app was changed");
}
