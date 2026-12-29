//! The store, prepared directories and the `sweep` command: what is deleted, by whom, and what never is.

mod common;
use common::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};
use tempfile::{tempdir, TempDir};
use velopack::store::{self, Record, RecordState};
use velopack::VelopackAsset;
use velopack_bins::prepared::sweep::sweep;
use velopack_bins::prepared::{dir, recover};
use velopack_bins::{commands, shared};

const APP: &str = "SweepTestApp";
const OTHER_APP: &str = "OtherSweepTestApp";
const GOLDEN_ID: &str = "0123456789abcdef0123456789abcdef";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A temporary folder with an empty store in it.
fn setup() -> (TempDir, PathBuf) {
    let tmp = tempdir().unwrap();
    let store = store::resolve_root(tmp.path()).join("store");
    (tmp, store)
}

/// A time at which everything that a test wrote is abandoned.
fn a_month_later() -> SystemTime {
    SystemTime::now() + 31 * DAY
}

fn record(root: &Path, app_id: &str, state: RecordState) -> Record {
    Record {
        Format: store::RECORD_FORMAT,
        AppId: app_id.to_owned(),
        Root: root.to_string_lossy().into_owned(),
        State: state,
        BaseStamp: store::base_stamp(root),
        FilesSHA256: String::new(),
        Asset: VelopackAsset::default(),
    }
}

fn fill(dir: &Path) {
    fs::create_dir_all(dir.join("current/sub")).unwrap();
    fs::write(dir.join("current/sub/file.bin"), "the new version").unwrap();
    fs::write(dir.join("ranges.bin"), "downloaded data").unwrap();
}

/// Records and creates a prepared directory of the app at `root`, in the given state and with something in it.
fn prepare(store: &Path, root: &Path, app_id: &str, state: RecordState) -> (String, PathBuf) {
    let (id, dir) = dir::create(store, &record(root, app_id, state), false).unwrap();
    fill(&dir);
    (id, dir)
}

/// A prepared directory in `folder` that no record knows.
fn prepare_without_record(folder: &Path, id: &str) -> PathBuf {
    let dir = folder.join(dir::dir_name(id));
    fill(&dir);
    dir
}

/// The state in the record with the given id, or `None` when there is no such record.
fn state_of(store: &Path, id: &str) -> Option<RecordState> {
    Record::read(&store::record_path(store, id)).ok().flatten().map(|record| record.State)
}

fn manifest_of_installed(root: &Path) -> PathBuf {
    store::manifest_path(&store::app_path(root))
}

fn uninstall(root: &Path) {
    if root.is_dir() {
        fs::remove_dir_all(root).unwrap();
    } else {
        fs::remove_file(root).unwrap();
    }
}

/// Makes `link` a link to the directory `target`: a junction on Windows, which needs no privilege.
fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

// ---- creating and finding

#[test]
fn a_prepared_directory_is_recorded_and_created_at_home() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = dir::create(&store, &record(&root, APP, RecordState::Downloading), false).unwrap();

    assert!(store::is_id(&id));
    assert_eq!(dir, dir::home(&root).unwrap().join(format!(".velopack-{id}")));
    assert!(dir.is_dir());
    assert_eq!(
        dir::home(&root).unwrap(),
        if cfg!(windows) {
            root.clone()
        } else {
            root.parent().unwrap().to_path_buf()
        }
    );
    assert_eq!(state_of(&store, &id), Some(RecordState::Downloading));
    assert_eq!(dir::locate(&store, &id, &root), Some(dir));
    assert!(!dir::areas(&store).exists());
    assert_eq!(dir::locate(&store, &"f".repeat(32), &root), None);
}

#[test]
fn a_directory_in_the_store_is_found_before_the_one_at_home() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, at_home) = prepare(&store, &root, APP, RecordState::Ready);
    let in_store = prepare_without_record(&dir::areas(&store), &id);
    assert_eq!(dir::locate(&store, &id, &root), Some(in_store.clone()));
    fs::remove_dir_all(in_store).unwrap();
    assert_eq!(dir::locate(&store, &id, &root), Some(at_home));
}

#[test]
fn a_missing_home_is_an_error_and_not_a_reason_to_use_the_store() {
    let (tmp, store) = setup();
    let root = tmp.path().join("missing").join("folder").join("App");
    assert!(dir::create(&store, &record(&root, APP, RecordState::Downloading), false).is_err());
    assert!(!dir::areas(&store).exists());
}

/// Makes it impossible for this user to create something in `folder`, and undoes that when dropped.
struct Protected(PathBuf);

impl Protected {
    fn new(folder: &Path) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).unwrap();
        }
        #[cfg(windows)]
        Self::icacls(folder, &["/deny", "*S-1-1-0:(AD)"]);
        Protected(folder.to_path_buf())
    }

    #[cfg(windows)]
    fn icacls(folder: &Path, args: &[&str]) {
        let changed = std::process::Command::new("icacls.exe").arg(folder).args(args).output().unwrap();
        assert!(changed.status.success(), "{changed:?}");
    }
}

impl Drop for Protected {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
        #[cfg(windows)]
        Self::icacls(&self.0, &["/remove:d", "*S-1-1-0"]);
    }
}

#[test]
fn a_home_that_may_not_be_written_sends_the_directory_to_the_store() {
    if cfg!(unix) && shared::is_elevated() {
        eprintln!("not run: root may write everywhere, so nothing is ever denied");
        return;
    }
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let home = dir::home(&root).unwrap();
    let _protected = Protected::new(&home);

    let (id, dir) = dir::create(&store, &record(&root, APP, RecordState::Downloading), false).unwrap();
    assert_eq!(dir, dir::areas(&store).join(dir::dir_name(&id)));
    assert!(dir.is_dir());
    assert_eq!(dir::locate(&store, &id, &root), Some(dir));

    // an elevated process never works in the store: for it the denial is an error
    let before = fs::read_dir(dir::areas(&store)).unwrap().count();
    assert!(dir::create(&store, &record(&root, APP, RecordState::Downloading), true).is_err());
    assert_eq!(fs::read_dir(dir::areas(&store)).unwrap().count(), before);
}

// ---- removing

#[test]
fn remove_deletes_the_directory_in_both_places_and_then_the_record() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, at_home) = prepare(&store, &root, APP, RecordState::Garbage);
    let in_store = prepare_without_record(&dir::areas(&store), &id);

    dir::remove(&store, &id, &root, false).unwrap();
    assert!(!at_home.exists() && !in_store.exists());
    assert_eq!(state_of(&store, &id), None);
    assert!(recover::is_complete(&root));
    // again, as a second sweep at the same time would
    dir::remove(&store, &id, &root, false).unwrap();
}

#[test]
fn only_names_of_prepared_directories_are_deleted() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let home = dir::home(&root).unwrap();
    let names = [
        ".velopack-legacy".to_owned(),
        ".velopack-".to_owned(),
        ".velopack-0123456789abcdef".to_owned(),
        format!(".velopack-{}", "ABCDEF0123456789ABCDEF0123456789"),
        format!(".velopack-{GOLDEN_ID}0"),
        format!(".velopack-{GOLDEN_ID}.bak"),
        format!("velopack-{GOLDEN_ID}"),
        format!("x.velopack-{GOLDEN_ID}"),
        "data".to_owned(),
    ];
    for folder in [&home, &dir::areas(&store)] {
        for name in &names {
            fill(&folder.join(name));
            assert!(dir::remove_dir(&folder.join(name), Some(&root), false).is_err(), "{name}");
        }
    }

    sweep(&store, Some(&root), false, a_month_later());
    for folder in [&home, &dir::areas(&store)] {
        for name in &names {
            assert!(folder.join(name).join("ranges.bin").exists(), "{name}");
        }
    }
    assert!(recover::is_complete(&root));
}

#[test]
fn a_link_in_the_place_of_a_prepared_directory_is_not_followed() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let outside = tmp.path().join("outside");
    fill(&outside);

    // one that a record names, one without a record, one in the store
    let (id, dir) = prepare(&store, &root, APP, RecordState::Garbage);
    fs::remove_dir_all(&dir).unwrap();
    link_dir(&dir, &outside);
    let unrecorded = dir::home(&root).unwrap().join(dir::dir_name(&"a".repeat(32)));
    link_dir(&unrecorded, &outside);
    fs::create_dir_all(dir::areas(&store)).unwrap();
    let in_store = dir::areas(&store).join(dir::dir_name(&"b".repeat(32)));
    link_dir(&in_store, &outside);

    assert!(dir::remove(&store, &id, &root, false).is_err());
    sweep(&store, Some(&root), false, a_month_later());
    sweep(&store, Some(&root), true, a_month_later());

    assert!(outside.join("current/sub/file.bin").exists() && outside.join("ranges.bin").exists());
    for link in [&dir, &unrecorded, &in_store] {
        assert!(fs::symlink_metadata(link).is_ok(), "{link:?} is not a directory of Velopack and stays");
    }
    assert_eq!(
        state_of(&store, &id),
        Some(RecordState::Garbage),
        "the record stays while something is in the place"
    );
}

#[test]
fn a_tampered_record_deletes_nothing_but_a_prepared_directory() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    // a record that points at a folder which is not an app
    let victim = tmp.path().join("victim").join("documents");
    fill(&victim);
    fill(&victim.parent().unwrap().join("more"));
    let id = "c".repeat(32);
    record(&victim, APP, RecordState::Garbage)
        .write(&store::record_path(&store, &id))
        .unwrap();
    // records with a root that is not a full path
    for (id, tampered_root) in [("d", ""), ("e", "relative/path"), ("f", "..")] {
        let id = id.repeat(32);
        record(Path::new(tampered_root), APP, RecordState::Garbage)
            .write(&store::record_path(&store, &id))
            .unwrap();
        assert!(dir::remove(&store, &id, Path::new(tampered_root), false).is_err());
    }

    sweep(&store, Some(&root), false, a_month_later());

    assert!(victim.join("current/sub/file.bin").exists() && victim.join("ranges.bin").exists());
    assert!(victim.parent().unwrap().join("more/ranges.bin").exists());
    assert_eq!(state_of(&store, &id), None, "nothing was there to delete, so the record is done");
    assert_eq!(state_of(&store, &"e".repeat(32)), Some(RecordState::Garbage));
    assert!(recover::is_complete(&root));
}

// ---- the table of the sweep

#[test]
fn a_download_is_garbage_only_when_nobody_continued_it_for_a_month() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Downloading);

    sweep(&store, Some(&root), false, SystemTime::now() + 29 * DAY);
    assert!(dir.join("ranges.bin").exists());
    assert_eq!(state_of(&store, &id), Some(RecordState::Downloading));

    // the sweep of any app removes it
    sweep(&store, None, false, a_month_later());
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
}

#[test]
fn a_download_that_was_killed_before_its_directory_existed_leaves_only_a_record() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let id = "a".repeat(32);
    record(&root, APP, RecordState::Downloading)
        .write(&store::record_path(&store, &id))
        .unwrap();

    sweep(&store, None, false, SystemTime::now());
    assert_eq!(state_of(&store, &id), Some(RecordState::Downloading));
    sweep(&store, None, false, a_month_later());
    assert_eq!(state_of(&store, &id), None);
}

#[test]
fn a_ready_update_of_an_installed_app_is_never_touched() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);

    for sweeper in [None, Some(&other_root), Some(&root)] {
        sweep(&store, sweeper.map(|root| root.as_path()), false, a_month_later());
        assert!(dir.join("current/sub/file.bin").exists());
        assert_eq!(state_of(&store, &id), Some(RecordState::Ready));
    }
    assert_eq!(store::find_pending(&store, &root).unwrap().0, id);
}

#[test]
fn a_ready_update_goes_when_the_app_is_not_the_one_it_was_made_for() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    // applied, or the app was replaced by an installer
    fs::write(manifest_of_installed(&root), manifest_of(APP, "2.0.0-replaced")).unwrap();

    sweep(&store, None, false, SystemTime::now());
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
    assert!(recover::is_complete(&root));
}

#[test]
fn garbage_is_deleted_wherever_it_is() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, at_home) = prepare(&store, &root, APP, RecordState::Garbage);
    let in_store = prepare_without_record(&dir::areas(&store), &id);

    sweep(&store, None, false, SystemTime::now());
    assert!(!at_home.exists() && !in_store.exists());
    assert_eq!(state_of(&store, &id), None);
}

#[test]
fn an_app_whose_lock_is_held_is_skipped() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let (downloading, downloading_dir) = prepare(&store, &root, APP, RecordState::Downloading);
    let (garbage, garbage_dir) = prepare(&store, &root, APP, RecordState::Garbage);
    let (other, other_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Garbage);

    // the app is downloading, applying or removing
    let lock = store::try_lock_app(&store, APP).unwrap();
    sweep(&store, Some(&other_root), false, a_month_later());
    assert!(downloading_dir.join("ranges.bin").exists() && garbage_dir.join("ranges.bin").exists());
    assert_eq!(state_of(&store, &downloading), Some(RecordState::Downloading));
    assert_eq!(state_of(&store, &garbage), Some(RecordState::Garbage));
    assert!(!other_dir.exists(), "the other app is swept all the same");
    assert_eq!(state_of(&store, &other), None);

    drop(lock);
    sweep(&store, Some(&other_root), false, a_month_later());
    assert!(!downloading_dir.exists() && !garbage_dir.exists());
    assert_eq!(fs::read_dir(store.join("updates")).unwrap().count(), 0);
}

#[test]
fn the_update_of_an_app_that_was_deleted_is_gone_after_one_sweep_of_another_app() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let (ready, ready_dir) = prepare(&store, &root, APP, RecordState::Ready);
    let (downloading, downloading_dir) = prepare(&store, &root, APP, RecordState::Downloading);
    uninstall(&root);

    sweep(&store, Some(&other_root), false, SystemTime::now());
    assert!(!ready_dir.exists() && !downloading_dir.exists());
    assert_eq!(state_of(&store, &ready), None);
    assert_eq!(state_of(&store, &downloading), None);
}

#[test]
fn an_update_on_a_disk_that_is_not_connected_is_kept() {
    let (tmp, store) = setup();
    // neither the root nor its folder is there
    let root = tmp.path().join("unplugged").join("App");
    let ready = "a".repeat(32);
    let downloading = "b".repeat(32);
    record(&root, APP, RecordState::Ready).write(&store::record_path(&store, &ready)).unwrap();
    record(&root, APP, RecordState::Downloading)
        .write(&store::record_path(&store, &downloading))
        .unwrap();
    let in_store = prepare_without_record(&dir::areas(&store), &downloading);

    sweep(&store, None, false, SystemTime::now());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
    assert_eq!(state_of(&store, &downloading), Some(RecordState::Downloading));
    assert!(in_store.exists());

    // after a month only what is in the store goes; the record stays, because nobody can look at the disk
    sweep(&store, None, false, a_month_later());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
    assert_eq!(state_of(&store, &downloading), Some(RecordState::Garbage));
    assert!(!in_store.exists());
}

/// Only "not found" says that an app or a directory is gone. Here the folder of the app is a file, which is another
/// error.
#[cfg(unix)]
#[test]
fn what_cannot_be_looked_at_is_not_taken_for_gone() {
    let (tmp, store) = setup();
    let folder = store::resolve_root(tmp.path()).join("apps");
    fs::write(&folder, "not a folder").unwrap();
    let root = folder.join(APP);
    for state in [RecordState::Ready, RecordState::Garbage] {
        let id = store::new_id();
        record(&root, APP, state).write(&store::record_path(&store, &id)).unwrap();
        sweep(&store, None, false, a_month_later());
        assert_eq!(state_of(&store, &id), Some(state));
    }
}

#[test]
fn a_record_of_another_format_and_its_directories_are_left_alone() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let id = "fedcba9876543210fedcba9876543210";
    let later_format = find_fixtures().join("store-v1/updates").join(format!("{id}.json"));
    fs::create_dir_all(store.join("updates")).unwrap();
    fs::copy(&later_format, store::record_path(&store, id)).unwrap();
    let at_home = prepare_without_record(&dir::home(&root).unwrap(), id);
    let in_store = prepare_without_record(&dir::areas(&store), id);

    sweep(&store, Some(&root), false, a_month_later());
    assert!(at_home.join("ranges.bin").exists() && in_store.join("ranges.bin").exists());
    assert_eq!(fs::read(store::record_path(&store, id)).unwrap(), fs::read(later_format).unwrap());
}

#[test]
fn a_directory_without_a_record_goes_after_a_month_by_the_sweep_of_its_own_app() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let at_home = prepare_without_record(&dir::home(&root).unwrap(), &"a".repeat(32));
    let in_store = prepare_without_record(&dir::areas(&store), &"b".repeat(32));

    sweep(&store, Some(&root), false, SystemTime::now() + 29 * DAY);
    assert!(at_home.exists() && in_store.exists());

    // another app looks only in its own store and around itself
    sweep(&store, Some(&other_root), false, a_month_later());
    assert!(at_home.exists());
    assert!(!in_store.exists());

    sweep(&store, Some(&root), false, a_month_later());
    assert!(!at_home.exists());
    assert!(recover::is_complete(&root));
}

/// A killed elevated update of an AppImage leaves the new image as a file with the name of a prepared directory.
#[cfg(target_os = "linux")]
#[test]
fn a_file_with_the_name_of_a_prepared_directory_is_deleted_on_linux() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let file = dir::home(&root).unwrap().join(dir::dir_name(&"a".repeat(32)));
    fs::write(&file, "half an AppImage").unwrap();
    sweep(&store, Some(&root), false, a_month_later());
    assert!(!file.exists());
}

#[test]
fn an_elevated_sweep_keeps_to_the_records_of_its_own_root() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let (own, own_dir) = prepare(&store, &root, APP, RecordState::Garbage);
    let (other, other_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Garbage);
    let (abandoned, abandoned_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Downloading);
    let in_store = prepare_without_record(&dir::areas(&store), &"a".repeat(32));

    sweep(&store, None, true, a_month_later());
    assert!(own_dir.exists());

    sweep(&store, Some(&root), true, a_month_later());
    assert!(!own_dir.exists());
    assert_eq!(state_of(&store, &own), None);
    assert!(other_dir.join("ranges.bin").exists() && abandoned_dir.join("ranges.bin").exists());
    assert_eq!(state_of(&store, &other), Some(RecordState::Garbage));
    assert_eq!(state_of(&store, &abandoned), Some(RecordState::Downloading));
    assert!(
        in_store.join("ranges.bin").exists(),
        "an elevated process leaves what is in the store alone"
    );
}

/// One app id installed twice, as for this user and for the machine: one lock, but two apps.
#[test]
fn two_installs_of_one_app_id_do_not_take_each_others_updates() {
    let (tmp, store) = setup();
    let per_user = install_app(&tmp.path().join("user"), APP);
    let per_machine = install_app(&tmp.path().join("machine"), APP);
    let (user_ready, user_dir) = prepare(&store, &per_user, APP, RecordState::Ready);
    let (machine_ready, machine_dir) = prepare(&store, &per_machine, APP, RecordState::Ready);
    let (machine_garbage, machine_garbage_dir) = prepare(&store, &per_machine, APP, RecordState::Garbage);

    sweep(&store, Some(&per_user), false, a_month_later());
    assert!(user_dir.exists() && machine_dir.exists());
    assert!(!machine_garbage_dir.exists());
    assert_eq!(state_of(&store, &machine_garbage), None);
    assert_eq!(store::find_pending(&store, &per_user).unwrap().0, user_ready);
    assert_eq!(store::find_pending(&store, &per_machine).unwrap().0, machine_ready);

    // the install for the machine is updated by an installer
    fs::write(manifest_of_installed(&per_machine), manifest_of(APP, "3.0.0-replaced")).unwrap();
    sweep(&store, Some(&per_user), true, a_month_later());
    assert!(machine_dir.exists(), "elevated, the other install is not this one's business");
    sweep(&store, Some(&per_user), false, a_month_later());
    assert!(!machine_dir.exists());
    assert_eq!(state_of(&store, &machine_ready), None);
    assert!(user_dir.join("current/sub/file.bin").exists());
    assert_eq!(state_of(&store, &user_ready), Some(RecordState::Ready));
}

#[test]
fn two_apps_sweeping_at_once_leave_nothing_and_take_nothing_they_should_not() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let mut garbage = Vec::new();
    for _ in 0..20 {
        garbage.push(prepare(&store, &root, APP, RecordState::Garbage));
        garbage.push(prepare(&store, &other_root, OTHER_APP, RecordState::Downloading));
        prepare_without_record(&dir::areas(&store), &store::new_id());
    }
    let (ready, ready_dir) = prepare(&store, &root, APP, RecordState::Ready);
    let (other_ready, other_ready_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Ready);

    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for sweeper in [&root, &other_root] {
            let (store, start) = (&store, &start);
            scope.spawn(move || {
                start.wait();
                sweep(store, Some(sweeper), false, a_month_later());
            });
        }
    });
    // what one sweep skipped because the other held the lock of the app
    sweep(&store, Some(&root), false, a_month_later());

    for (id, dir) in &garbage {
        assert!(!dir.exists(), "{dir:?}");
        assert_eq!(state_of(&store, id), None);
    }
    assert_eq!(fs::read_dir(dir::areas(&store)).unwrap().count(), 0);
    assert!(ready_dir.exists() && other_ready_dir.exists());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
    assert_eq!(state_of(&store, &other_ready), Some(RecordState::Ready));
    assert_eq!(fs::read_dir(store.join("updates")).unwrap().count(), 2);
}

// ---- the previous version of an app is never lost

/// Leaves the app at `root` and `dir` as a swap that was killed between its two renames does.
#[cfg(not(target_os = "linux"))]
fn interrupt_swap(root: &Path, dir: &Path) {
    fs::rename(store::app_path(root), dir.join("old")).unwrap();
    assert!(recover::has_backup(dir) && !recover::is_complete(root));
}

#[cfg(not(target_os = "linux"))]
#[test]
fn the_only_copy_of_an_app_is_put_back_instead_of_deleted() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let manifest = fs::read(manifest_of_installed(&root)).unwrap();
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    interrupt_swap(&root, &dir);

    // the sweep of another app: the app is not the recorded one any more, so the update is garbage
    sweep(&store, None, false, SystemTime::now());
    assert!(recover::is_complete(&root));
    assert_eq!(fs::read(manifest_of_installed(&root)).unwrap(), manifest);
    assert!(
        dir.join("current/sub/file.bin").exists(),
        "nothing is deleted in the run that puts the app back"
    );
    assert_eq!(state_of(&store, &id), Some(RecordState::Garbage));

    sweep(&store, None, false, SystemTime::now());
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
    assert_eq!(fs::read(manifest_of_installed(&root)).unwrap(), manifest);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn an_incomplete_app_moves_aside_when_the_previous_version_is_put_back() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Garbage);
    interrupt_swap(&root, &dir);
    // half of a new version, without its manifest
    fs::create_dir_all(store::app_path(&root).join("half")).unwrap();

    dir::remove(&store, &id, &root, false).unwrap();
    assert!(recover::is_complete(&root));
    assert!(!store::app_path(&root).join("half").exists());
    assert!(dir.join("failed").join("half").is_dir());
    assert_eq!(state_of(&store, &id), Some(RecordState::Garbage));

    dir::remove(&store, &id, &root, false).unwrap();
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
}

/// A kill after the swap: the new version is installed, the previous one is still in the directory.
#[cfg(not(target_os = "linux"))]
#[test]
fn the_previous_version_goes_with_its_directory_once_the_app_is_complete() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    interrupt_swap(&root, &dir);
    let manifest = manifest_of_installed(&root);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(&manifest, manifest_of(APP, "2.0.0-new")).unwrap();

    sweep(&store, None, false, SystemTime::now());
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
    assert!(fs::read_to_string(&manifest).unwrap().contains("2.0.0-new"));
}

/// The golden directory pins what the guard of every version looks for: `old` and the manifest file in it.
#[cfg(not(target_os = "linux"))]
#[test]
fn recover_puts_back_the_previous_version_from_the_golden_directory() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let os = if cfg!(windows) {
        "windows"
    } else {
        "macos"
    };
    let golden = find_fixtures().join("store-v1/prepared").join(os).join(dir::dir_name(GOLDEN_ID));
    let dir = dir::home(&root).unwrap().join(dir::dir_name(GOLDEN_ID));
    for file in walkdir::WalkDir::new(&golden)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
    {
        let target = dir.join(file.path().strip_prefix(&golden).unwrap());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(file.path(), target).unwrap();
    }
    record(&root, APP, RecordState::Ready)
        .write(&store::record_path(&store, GOLDEN_ID))
        .unwrap();

    // nothing to do for a complete app
    recover::recover(Some(&store), &root, Duration::ZERO).unwrap();
    assert!(recover::has_backup(&dir));
    assert!(fs::read_to_string(manifest_of_installed(&root)).unwrap().contains("1.0.0"));

    fs::remove_dir_all(store::app_path(&root)).unwrap();
    recover::recover(Some(&store), &root, Duration::ZERO).unwrap();
    assert!(recover::is_complete(&root));
    assert!(fs::read_to_string(manifest_of_installed(&root)).unwrap().contains("1.2.2"));
    assert!(!dir.join("old").exists());
}

/// Without a record nobody knows whose previous version a directory beside the app holds. Inside a root it is the
/// app's own.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_directory_without_a_record_never_takes_the_only_copy_of_an_app_with_it() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    interrupt_swap(&root, &dir);
    fs::remove_file(store::record_path(&store, &id)).unwrap();

    sweep(&store, Some(&root), false, a_month_later());
    if cfg!(windows) {
        assert!(recover::is_complete(&root));
        assert!(dir.join("current/sub/file.bin").exists());
        sweep(&store, Some(&root), false, a_month_later());
        assert!(!dir.exists());
        assert!(recover::is_complete(&root));
    } else {
        assert!(recover::has_backup(&dir));
        assert!(dir.join("current/sub/file.bin").exists());
    }
}

/// A previous version is only ever at home. What looks like one in the store is not put in the place of the app.
#[cfg(not(target_os = "linux"))]
#[test]
fn nothing_is_put_back_from_a_directory_in_the_store() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, at_home) = prepare(&store, &root, APP, RecordState::Garbage);
    let in_store = dir::areas(&store).join(dir::dir_name(&id));
    fs::create_dir_all(dir::areas(&store)).unwrap();
    fs::rename(&at_home, &in_store).unwrap();
    interrupt_swap(&root, &in_store);

    assert!(dir::remove(&store, &id, &root, false).is_err());
    assert!(!recover::is_complete(&root));
    assert!(recover::has_backup(&in_store));
    assert_eq!(state_of(&store, &id), Some(RecordState::Garbage));
}

/// Beside a bundle are the directories of other apps too.
#[cfg(target_os = "macos")]
#[test]
fn recover_looks_only_at_the_directories_of_its_own_records() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("apps"), OTHER_APP);
    let (_, other_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Ready);
    interrupt_swap(&other_root, &other_dir);
    fs::remove_dir_all(&root).unwrap();

    recover::recover(Some(&store), &root, Duration::ZERO).unwrap();
    assert!(!root.exists(), "the previous version of another app is not this app");
    assert!(recover::has_backup(&other_dir));

    recover::recover(Some(&store), &other_root, Duration::ZERO).unwrap();
    assert!(recover::is_complete(&other_root));
    assert!(fs::read_to_string(manifest_of_installed(&other_root)).unwrap().contains(OTHER_APP));
}

/// A link with the name of a prepared directory is not one: nothing is taken out of what it points at.
#[cfg(not(target_os = "linux"))]
#[test]
fn recover_takes_nothing_through_a_link() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let other_root = install_app(&tmp.path().join("other"), OTHER_APP);
    let (_, other_dir) = prepare(&store, &other_root, OTHER_APP, RecordState::Ready);
    interrupt_swap(&other_root, &other_dir);
    // the app is gone, and where its directory would be is a link to the directory of another app
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(store::app_path(&root)).unwrap();
    link_dir(&dir, &other_dir);
    assert!(dir.join("old").is_dir() && !recover::has_backup(&dir));

    recover::recover(Some(&store), &root, Duration::ZERO).unwrap();
    assert!(dir::remove(&store, &id, &root, false).is_err());
    assert!(!recover::is_complete(&root));
    assert!(recover::has_backup(&other_dir));
}

/// An install of a version that had no `current` directory, which `start` migrates: nothing is written into it.
#[cfg(windows)]
#[test]
fn recover_takes_no_lock_when_there_is_nothing_to_put_back() {
    let (tmp, _store) = setup();
    let root = tmp.path().join("LegacyApp");
    fs::create_dir_all(root.join("app-1.0.0")).unwrap();
    fs::write(root.join("Update.exe"), "the updater").unwrap();

    recover::recover(None, &root, recover::SWAP_LOCK_WAIT).unwrap();
    assert!(!root.join(recover::SWAP_LOCK_NAME).exists());
    assert!(!recover::is_complete(&root));
}

#[cfg(windows)]
#[test]
fn recover_waits_for_a_swap_of_another_process_to_end() {
    use velopack::lockfile::LockFile;
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (_, dir) = prepare(&store, &root, APP, RecordState::Ready);
    interrupt_swap(&root, &dir);

    let swapping = LockFile::try_acquire_lock_once(root.join(recover::SWAP_LOCK_NAME)).unwrap();
    assert!(recover::recover(None, &root, Duration::ZERO).is_err());
    assert!(!recover::is_complete(&root) && recover::has_backup(&dir));

    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            drop(swapping);
        });
        recover::recover(None, &root, recover::SWAP_LOCK_WAIT).unwrap();
    });
    assert!(recover::is_complete(&root));
}

/// An apply that was killed while it replaced the updater.
#[cfg(windows)]
#[test]
fn recover_puts_a_lost_updater_back() {
    let (tmp, _store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    fs::rename(root.join("Update.exe"), root.join("Update.exe.old")).unwrap();

    recover::recover(None, &root, Duration::ZERO).unwrap();
    assert_eq!(fs::read_to_string(root.join("Update.exe")).unwrap(), "the updater");
    assert!(!root.join("Update.exe.old").exists());
}

// ---- the command

fn run_update(args: &[&str], paths: &[(&str, &Path)], envs: &[(&str, &Path)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_update"));
    command.args(args);
    for (name, path) in paths {
        command.arg(name).arg(path);
    }
    command.envs(envs.iter().copied()).output().unwrap()
}

/// The record, the home and the sweep all use the path with links resolved.
#[cfg(unix)]
#[test]
fn an_app_started_through_a_link_leaves_nothing_that_a_sweep_does_not_find() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let link = tmp.path().join("desktop").join("App link");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&root, &link).unwrap();

    let started_as = store::resolve_root(&link);
    assert_eq!(started_as, root);
    let (id, dir) = prepare(&store, &started_as, APP, RecordState::Garbage);
    assert_eq!(dir.parent(), root.parent(), "beside the app, not beside the link");
    let unrecorded = prepare_without_record(&dir::home(&started_as).unwrap(), &"a".repeat(32));
    let long_ago = SystemTime::now() - 40 * DAY;
    fs::File::open(&unrecorded).unwrap().set_modified(long_ago).unwrap();

    commands::sweep(&store, Some(&link)).unwrap();
    assert!(!dir.exists() && !unrecorded.exists());
    assert_eq!(state_of(&store, &id), None);
    assert_eq!(fs::read_dir(tmp.path().join("desktop")).unwrap().count(), 1);
}

#[test]
fn the_sweep_command_cleans_the_store_and_stamps_it() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (garbage, garbage_dir) = prepare(&store, &root, APP, RecordState::Garbage);
    let (ready, ready_dir) = prepare(&store, &root, APP, RecordState::Ready);
    // a temporary directory of a process that was killed
    let scratch = store.join("tmp").join(store::new_id());
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.with_extension("lock"), "").unwrap();
    // the stamp of an earlier sweep
    let stamp = fs::File::create(store.join("sweep.stamp")).unwrap();
    stamp.set_modified(SystemTime::now() - 2 * DAY).unwrap();
    drop(stamp);

    let log = tmp.path().join("update.log");
    let output = run_update(&["sweep"], &[("--storeDir", &store), ("--rootDir", &root), ("--log", &log)], &[]);
    assert!(output.status.success(), "{output:?}");

    assert!(!garbage_dir.exists());
    assert_eq!(state_of(&store, &garbage), None);
    assert!(ready_dir.exists());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
    assert_eq!(fs::read_dir(store.join("tmp")).unwrap().count(), 0);
    let stamped = fs::metadata(store.join("sweep.stamp")).unwrap().modified().unwrap();
    assert!(stamped.elapsed().unwrap() < Duration::from_secs(60));
}

/// Puts the update binary where the app at `root` has its updater, so that it finds the manifest of the app.
fn install_updater(tmp: &Path, root: &Path) -> PathBuf {
    let updater = if cfg!(windows) {
        root.join("Update.exe")
    } else if cfg!(target_os = "macos") {
        root.join("Contents/MacOS/UpdateMac")
    } else {
        // the updater of an AppImage runs from where the image is mounted
        let mounted = tmp.join("mount/usr/bin");
        fs::create_dir_all(&mounted).unwrap();
        fs::write(mounted.join("sq.version"), manifest_of(APP, "1.0.0")).unwrap();
        mounted.join("UpdateNix")
    };
    fs::copy(env!("CARGO_BIN_EXE_update"), &updater).unwrap();
    updater
}

/// An updater that sweeps is one that prepares updates itself: what legacy mode kept for an older one is not needed.
#[test]
fn the_sweep_command_removes_the_legacy_folder_of_its_app() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let legacy = store.join("apps").join(APP).join("legacy");
    let other_legacy = store.join("apps").join(OTHER_APP).join("legacy");
    for folder in [&legacy, &other_legacy] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("App-1.0.0-full.nupkg"), "a package").unwrap();
    }
    fs::write(store.join("apps").join(APP).join(".betaId"), "an id").unwrap();

    let updater = install_updater(tmp.path(), &root);
    let log = tmp.path().join("update.log");
    let output = Command::new(updater)
        .arg("sweep")
        .arg("--storeDir")
        .arg(&store)
        .arg("--rootDir")
        .arg(&root)
        .arg("--log")
        .arg(&log)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    assert!(!legacy.exists());
    assert!(store.join("apps").join(APP).join(".betaId").exists());
    assert!(other_legacy.join("App-1.0.0-full.nupkg").exists());
    assert!(recover::is_complete(&root));
}

/// What versions with a packages directory left in a store that is such a directory.
#[test]
fn the_sweep_command_removes_old_packages_from_its_store() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    fs::create_dir_all(store.join("staged").join("abc")).unwrap();
    fs::create_dir_all(store.join("VelopackTemp").join("tmp_1")).unwrap();
    fs::write(store.join("SweepTestApp-1.0.0-full.nupkg"), "a package").unwrap();
    fs::write(store.join(".betaId"), "an id").unwrap();
    let (ready, ready_dir) = prepare(&store, &root, APP, RecordState::Ready);

    commands::sweep(&store, Some(&root)).unwrap();
    for gone in ["staged", "VelopackTemp", "SweepTestApp-1.0.0-full.nupkg"] {
        assert!(!store.join(gone).exists(), "{gone}");
    }
    assert!(store.join(".betaId").exists());
    assert!(ready_dir.exists());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
}

/// An app with its own `PackagesDir` at the old default place, however it spells the path: the store is in use there
/// and must not go with the old packages.
#[cfg(windows)]
#[test]
fn the_sweep_command_removes_old_state_but_never_the_store_in_use() {
    for spelling in ["PACKAGES", r"current\..\packages", "./packages/"] {
        old_state_goes_but_not_the_store_in_use(spelling);
    }
}

#[cfg(windows)]
fn old_state_goes_but_not_the_store_in_use(spelling: &str) {
    let tmp = tempdir().unwrap();
    let root = install_app(&tmp.path().join("apps"), APP);
    let store = PathBuf::from(format!(r"{}\{spelling}", root.display()));
    let (ready, ready_dir) = prepare(&store, &root, APP, RecordState::Ready);
    fs::write(store.join("SweepTestApp-1.0.0-full.nupkg"), "a package").unwrap();
    fs::create_dir_all(root.join(".velopack-legacy")).unwrap();
    fs::write(root.join(".velopack-legacy").join("SweepTestApp-0.9.0-full.nupkg"), "a package").unwrap();
    fs::create_dir_all(store.join("apps").join(APP).join("legacy")).unwrap();
    fs::write(root.join("Update.exe.old"), "the previous updater").unwrap();

    commands::sweep(&store, Some(&root)).unwrap();
    assert!(ready_dir.exists());
    assert_eq!(state_of(&store, &ready), Some(RecordState::Ready));
    assert!(!store.join("SweepTestApp-1.0.0-full.nupkg").exists());
    assert!(!root.join(".velopack-legacy").exists());
    assert!(!store.join("apps").join(APP).join("legacy").exists());
    assert!(!root.join("Update.exe.old").exists());
    assert!(root.join("Update.exe").exists());

    // with the store elsewhere, the old packages directory goes
    let other_store = tmp.path().join("store");
    commands::sweep(&other_store, Some(&root)).unwrap();
    assert!(!store.exists());
    assert!(recover::is_complete(&root));
}

/// A kill while a directory is being deleted: the previous version in it is not complete any more, the app is.
#[test]
fn a_sweep_that_was_killed_while_deleting_is_finished_by_the_next_one() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Garbage);
    #[cfg(not(target_os = "linux"))]
    {
        interrupt_swap(&root, &dir);
        let manifest = manifest_of_installed(&root);
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(&manifest, manifest_of(APP, "2.0.0")).unwrap();
    }

    let log = tmp.path().join("update.log");
    let failpoint = [("VELOPACK_FAILPOINT", Path::new("mid-delete"))];
    let paths = [("--storeDir", store.as_path()), ("--rootDir", &root), ("--log", &log)];
    let killed = run_update(&["sweep"], &paths, &failpoint);
    assert_eq!(killed.status.code(), Some(shared::failpoint::EXIT_CODE), "{killed:?}");
    assert!(dir.join("ranges.bin").exists());
    assert_eq!(state_of(&store, &id), Some(RecordState::Garbage));
    assert!(!recover::has_backup(&dir), "the manifest of the previous version goes first");
    assert!(!store.join("sweep.stamp").exists());

    let output = run_update(&["sweep"], &paths, &[]);
    assert!(output.status.success(), "{output:?}");
    assert!(!dir.exists());
    assert_eq!(state_of(&store, &id), None);
    assert!(recover::is_complete(&root));
}

/// Kill points and the test store exist in debug builds only.
#[test]
fn only_a_debug_build_reads_the_test_variables() {
    let binary = fs::read(env!("CARGO_BIN_EXE_update")).unwrap();
    for variable in ["VELOPACK_FAILPOINT", "VELOPACK_TEST_STORE"] {
        let found = binary.windows(variable.len()).any(|window| window == variable.as_bytes());
        assert_eq!(found, cfg!(debug_assertions), "{variable}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn the_default_store_of_a_debug_build_can_be_moved_for_tests() {
    let (tmp, store) = setup();
    let log = tmp.path().join("update.log");
    let output = run_update(&["sweep"], &[("--log", &log)], &[("VELOPACK_TEST_STORE", &store)]);
    assert!(output.status.success(), "{output:?}");
    assert!(store.join("sweep.stamp").exists());
}

#[cfg(unix)]
#[test]
fn the_sweep_command_refuses_the_store_of_another_user() {
    let (tmp, store) = setup();
    let log = tmp.path().join("update.log");
    // as root, a store that was given to somebody else; otherwise a folder of root that this user cannot write anyway
    let foreign = if shared::is_elevated() {
        fs::create_dir_all(&store).unwrap();
        std::os::unix::fs::chown(&store, Some(12345), None).unwrap();
        store.as_path()
    } else {
        Path::new("/")
    };
    let output = run_update(&["sweep"], &[("--storeDir", foreign), ("--log", &log)], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(fs::read_to_string(&log).unwrap().contains("belongs to another user"));
    assert!(!foreign.join("sweep.stamp").exists());
}

#[test]
fn the_elevated_sweep_command_needs_a_root() {
    let (tmp, store) = setup();
    let log = tmp.path().join("update.log");
    let output = run_update(&["sweep", "--elevatedChild"], &[("--storeDir", &store), ("--log", &log)], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!store.exists(), "it opens no store");
}

/// The repair of an app whose user may not write its root. The elevation itself is not part of this test.
#[cfg(windows)]
#[test]
fn the_elevated_sweep_command_repairs_the_app_inside_its_root() {
    let (tmp, store) = setup();
    let root = install_app(&tmp.path().join("apps"), APP);
    let (id, dir) = prepare(&store, &root, APP, RecordState::Ready);
    interrupt_swap(&root, &dir);
    fs::write(root.join("Update.exe.old"), "the previous updater").unwrap();

    commands::sweep_elevated_child(&root).unwrap();
    assert!(recover::is_complete(&root));
    assert!(!root.join("Update.exe.old").exists());
    assert!(dir.exists());
    assert_eq!(state_of(&store, &id), Some(RecordState::Ready));
}
