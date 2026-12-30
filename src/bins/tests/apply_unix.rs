//! How macOS and Linux replace an app: the swap of `apply-prepared`, the `apply` command that goes through it, and the
//! scripts that do it with more rights. No test runs a script as root: the prompt of the system is the one part that
//! needs a person.
#![cfg(unix)]

mod common;
use common::package::*;
use common::update::{prepare_update, Update};
use common::*;

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};
use tempfile::tempdir;
use velopack::store::{self, RecordState};
use velopack_bins::prepared::{dir, files, sweep::sweep};
use velopack_bins::shared::{elevate_unix, failpoint, OperationWait};
use velopack_bins::{commands, dialogs};

const APP: &str = "UnixTestApp";

fn apply(update: &Update) -> anyhow::Result<()> {
    commands::apply_prepared(&update.store, &update.locator(), &update.id, false, OperationWait::NoWait, false, None)
}

fn assert_updated(update: &Update) {
    assert!(update.installed() == placed(APP, &update.tree, false), "the app is not the new version");
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn an_update_replaces_the_app() {
    let update = prepare_update(APP);
    apply(&update).unwrap();
    assert_updated(&update);
    update.assert_deleted();
}

#[cfg(target_os = "linux")]
#[test]
fn an_app_image_keeps_its_mode_and_the_links_to_it() {
    for (mode, expected) in [(0o755, 0o755), (0o700, 0o700), (0o644, 0o744)] {
        let mut update = prepare_update(APP);
        set_mode(&update.root, mode);
        let resolved = update.root.clone();
        let link = update.tmp.path().join("link to the app");
        std::os::unix::fs::symlink(&resolved, &link).unwrap();
        // the app was started through the link
        update.root = link.clone();
        apply(&update).unwrap();

        assert_eq!(fs::read_link(&link).unwrap(), resolved);
        assert_eq!(resolved.metadata().unwrap().permissions().mode() & 0o7777, expected);
        update.root = resolved;
        assert_updated(&update);
        update.assert_deleted();
    }
}

#[test]
fn an_update_killed_after_the_swap_leaves_the_new_version_and_a_sweep_removes_the_rest() {
    let update = prepare_update(APP);
    let updater = install_updater(update.tmp.path(), &update.root, APP);
    let mut command = Command::new(updater);
    command.args(["apply-prepared", "--norestart", "--id", &update.id]);
    command.arg("--rootDir").arg(&update.root).arg("--storeDir").arg(&update.store);
    command.arg("--log").arg(update.tmp.path().join("update.log"));
    let killed = command.env("VELOPACK_FAILPOINT", "swapped").output().unwrap();
    assert_eq!(killed.status.code(), Some(failpoint::EXIT_CODE), "{killed:?}");
    assert_updated(&update);
    assert_eq!(update.record().unwrap().State, RecordState::Ready);

    sweep(&update.store, None, false, SystemTime::now());
    assert_updated(&update);
    update.assert_deleted();
}

/// An app that its user may not replace: without the consent of the user it stays as it is, and so does the update.
#[test]
fn without_consent_an_app_that_needs_more_rights_is_left_alone() {
    dialogs::set_silent(true);
    let update = prepare_update(APP);
    let before = update.installed();
    let in_store = dir::areas(&update.store).join(dir::dir_name(&update.id));
    // Root may write every folder, and on Linux the tests run as root too. There the store is on another disk.
    #[cfg(target_os = "linux")]
    let other_disk = tempfile::tempdir_in("/dev/shm").unwrap();
    #[cfg(target_os = "linux")]
    std::os::unix::fs::symlink(other_disk.path(), dir::areas(&update.store)).unwrap();
    #[cfg(target_os = "macos")]
    fs::create_dir(dir::areas(&update.store)).unwrap();
    let moved = Command::new("mv").arg(&update.dir).arg(&in_store).status().unwrap();
    assert!(moved.success());
    #[cfg(target_os = "macos")]
    set_mode(update.root.parent().unwrap(), 0o555);

    let error = format!("{:#}", apply(&update).unwrap_err());
    #[cfg(target_os = "macos")]
    set_mode(update.root.parent().unwrap(), 0o755);
    assert!(error.contains("elevated permissions"), "{error}");
    assert!(update.installed() == before, "the app was changed");
    let record = update.record().unwrap();
    assert_eq!(record.State, RecordState::Ready);
    files::verify(&in_store, &record.FilesSHA256).unwrap();
}

// ---- two renames, for a macOS volume that cannot exchange directories

#[cfg(target_os = "macos")]
use velopack_bins::commands::apply_prepared_macos::rename_twice;

#[cfg(target_os = "macos")]
#[test]
fn two_renames_replace_the_bundle_or_leave_it() {
    let update = prepare_update(APP);
    let before = update.installed();
    let new = update.dir.join("current");
    let away = update.dir.join("away");
    fs::rename(&new, &away).unwrap();
    assert!(rename_twice(&update.root, &update.dir).is_err());
    assert!(update.installed() == before, "the previous version is not back");
    assert!(!update.dir.join("old").exists());

    fs::rename(&away, &new).unwrap();
    rename_twice(&update.root, &update.dir).unwrap();
    assert_updated(&update);
    assert!(update.dir.join("old").is_dir());
}

#[cfg(target_os = "macos")]
#[test]
fn a_kill_between_the_two_renames_is_repaired_by_a_sweep() {
    if let Some(root) = std::env::var_os("TEST_ROOT") {
        // the process that is killed
        rename_twice(Path::new(&root), Path::new(&std::env::var_os("TEST_DIR").unwrap())).unwrap();
        unreachable!("not killed");
    }
    let update = prepare_update(APP);
    let before = update.installed();
    let killed = this_test("a_kill_between_the_two_renames_is_repaired_by_a_sweep")
        .env("TEST_ROOT", &update.root)
        .env("TEST_DIR", &update.dir)
        .env("VELOPACK_FAILPOINT", "between-renames")
        .output()
        .unwrap();
    assert_eq!(killed.status.code(), Some(failpoint::EXIT_CODE), "{killed:?}");
    assert!(!update.root.exists());

    // the sweep of another app: the first one puts the app back, the next one finds it complete
    for _ in 0..2 {
        sweep(&update.store, None, false, SystemTime::now());
        assert!(update.installed() == before, "the previous version is not back");
    }
    update.assert_deleted();
}

/// Runs one test of this file in a process of its own.
fn this_test(name: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--nocapture"]);
    command
}

// ---- the `apply` command

struct Installed {
    tmp: tempfile::TempDir,
    root: PathBuf,
    updater: PathBuf,
    before: Tree,
    next: Tree,
    /// The package of the next version, where a library of an earlier version downloads it to.
    package: PathBuf,
}

/// Installs an app and downloads the next version of it, whose package `change` can edit.
fn download_package(change: fn(&mut Vec<u8>)) -> Installed {
    download_package_of(APP, change)
}

fn download_package_of(app_id: &str, change: fn(&mut Vec<u8>)) -> Installed {
    let tmp = tempdir().unwrap();
    let mut rng = Rng(11);
    let tree = random_tree(&mut rng, app_id, "1.0.0", 3);
    let root = install(&tmp.path().join("apps"), app_id, &tree);
    let next = next_version(&mut rng, app_id, "2.0.0", &tree);
    let mut bytes = pack(app_id, "2.0.0", &next).bytes;
    change(&mut bytes);
    let package = tmp.path().join("packages").join(format!("{app_id}-2.0.0-full.nupkg"));
    fs::create_dir_all(package.parent().unwrap()).unwrap();
    fs::write(&package, bytes).unwrap();
    let updater = install_updater(tmp.path(), &root, app_id);
    let before = read_tree(&tmp.path().join("apps"), &[root.file_name().unwrap().to_str().unwrap()]);
    Installed {
        tmp,
        root,
        updater,
        before,
        next,
        package,
    }
}

impl Installed {
    /// Runs the command as a library of an earlier version does, which names the package or leaves it to be found.
    fn apply(&self, with_package: bool) -> Output {
        let mut command = Command::new(&self.updater);
        command.args(["apply", "--silent", "--norestart"]);
        if with_package {
            command.arg("--package").arg(&self.package);
        }
        command
            .arg("--rootDir")
            .arg(&self.root)
            .arg("--packageDir")
            .arg(self.package.parent().unwrap());
        command.arg("--log").arg(self.tmp.path().join("update.log"));
        command.env("VELOPACK_TEST_STORE", self.store()).output().unwrap()
    }

    fn store(&self) -> PathBuf {
        self.tmp.path().join("store")
    }

    fn installed(&self) -> Tree {
        read_tree(&self.tmp.path().join("apps"), &[self.root.file_name().unwrap().to_str().unwrap()])
    }

    fn assert_nothing_is_left(&self) {
        assert!(store::read_records(&self.store()).is_empty(), "a record is left");
        assert_eq!(
            fs::read_dir(self.root.parent().unwrap()).unwrap().count(),
            1,
            "a directory is left beside the app"
        );
    }
}

#[test]
fn the_apply_command_installs_a_package() {
    for with_package in [true, false] {
        let app = download_package(|_| {});
        let applied = app.apply(with_package);
        assert!(applied.status.success(), "{applied:?}");
        assert!(app.installed() == placed(APP, &app.next, false), "the app is not the new version");
        app.assert_nothing_is_left();
        // the folder of the packages is not used for anything else
        let names: Vec<_> = fs::read_dir(app.package.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert!(names == [&*app.package], "{names:?}");
    }
}

#[test]
fn the_apply_command_deletes_a_package_that_cannot_be_used() {
    let changes: [(&str, fn(&mut Vec<u8>)); 3] = [
        ("not a package", |bytes| *bytes = b"not a package".to_vec()),
        ("half a package", |bytes| bytes.truncate(bytes.len() / 2)),
        // the manifest is in the first 1000 bytes, and a file of the app after them
        ("a damaged file", |bytes| bytes[2_000..2_100].fill(0xFF)),
    ];
    for (name, change) in changes {
        let app = download_package(change);
        let applied = app.apply(true);
        assert!(!applied.status.success(), "{name}: {applied:?}");
        assert!(app.installed() == app.before, "{name}: the app was changed");
        assert!(!app.package.exists(), "{name}: the package would be tried again");
        app.assert_nothing_is_left();
    }
}

/// Linux: the command has no default folder. It takes no package from where versions before this one kept them.
#[cfg(target_os = "linux")]
#[test]
fn the_apply_command_has_no_default_packages_folder_on_linux() {
    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let app_id = format!("{APP}{}", std::process::id());
    let app = download_package_of(&app_id, |_| {});
    // the real folder: this account has to be able to create it
    let folder = Folder(Path::new("/var/tmp/velopack").join(&app_id));
    let old = folder.0.join("packages").join(app.package.file_name().unwrap());
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::copy(&app.package, &old).unwrap();

    let mut command = Command::new(&app.updater);
    command.args(["apply", "--silent", "--norestart", "--rootDir"]).arg(&app.root);
    command.arg("--log").arg(app.tmp.path().join("update.log"));
    let applied = command.env("VELOPACK_TEST_STORE", app.store()).output().unwrap();
    assert!(!applied.status.success(), "{applied:?}");
    assert!(app.installed() == app.before, "the app was changed");
    assert!(old.exists());
    app.assert_nothing_is_left();
}

/// Linux: without `--log` the update binary logs to the per-user directory of Velopack.
#[cfg(target_os = "linux")]
#[test]
fn the_default_log_is_in_the_store() {
    let app = download_package(|_| {});
    let mut command = Command::new(&app.updater);
    command.args(["apply", "--silent", "--norestart", "--rootDir"]).arg(&app.root);
    let output = command.env("VELOPACK_TEST_STORE", app.store()).output().unwrap();
    assert!(app.store().join(format!("velopack_{APP}.log")).exists(), "{output:?}");
}

// ---- the scripts

const ID: &str = "0123456789abcdef0123456789abcdef";

/// Names that would do something else than name an app, if a script used them as anything but a name.
const HOSTILE: [&str; 7] = [
    "it's an app",
    "a \"quoted\" app",
    "$HOME $(touch pwned) `touch pwned`",
    "; touch pwned; #",
    "-rf",
    "a\nb",
    "back\\slash \\n *",
];

/// A folder with an app and beside it, in a folder of its own, the new version. Both are a file, which moves like a
/// bundle does.
struct Swap {
    tmp: tempfile::TempDir,
    folder: PathBuf,
    app: PathBuf,
    new: PathBuf,
}

fn swap_of(folder: &str, name: &str) -> Swap {
    let tmp = tempdir().unwrap();
    let folder = tmp.path().join(folder);
    fs::create_dir(&folder).unwrap();
    let app = folder.join(name);
    fs::write(&app, "old").unwrap();
    let new = tmp.path().join(format!("new {name}"));
    fs::write(&new, "new").unwrap();
    Swap { tmp, folder, app, new }
}

impl Swap {
    /// Runs a script with `shell` instead of what gives it more rights.
    fn run(&self, shell: &str, script: &str) -> Output {
        self.command(shell, script).output().unwrap()
    }

    fn command(&self, shell: &str, script: &str) -> Command {
        let mut command = Command::new(shell);
        command.args(["-c", script, "sh"]);
        command.arg(&self.folder).arg(ID).arg(self.app.file_name().unwrap());
        // the one script gets the new version on its standard input, the other one as its last argument
        command.arg(&self.new).stdin(File::open(&self.new).unwrap());
        command.current_dir(self.tmp.path());
        command
    }

    /// Checks that the app is the new version and that nothing else is in its folder.
    fn assert_replaced(&self, name: &str) {
        assert_eq!(fs::read_to_string(&self.app).unwrap(), "new", "{name:?}");
        assert_eq!(fs::read_dir(&self.folder).unwrap().count(), 1, "{name:?}: something is left");
        assert!(!self.tmp.path().join("pwned").exists(), "{name:?}: the name was run");
    }

    /// Puts a script with the given name before the programs of the system. Returns the `PATH` for it.
    fn fake(&self, name: &str, script: &str) -> String {
        let bin = self.tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
        set_mode(&bin.join(name), 0o755);
        format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
    }
}

#[test]
fn the_scripts_take_every_name_for_a_name() {
    for script in [elevate_unix::REPLACE_APPIMAGE, elevate_unix::REPLACE_BUNDLE] {
        for name in HOSTILE {
            for swap in [swap_of("apps", name), swap_of(name, "App"), swap_of(name, name)] {
                let output = swap.run("/bin/sh", script);
                assert!(output.status.success(), "{name:?}: {output:?}");
                swap.assert_replaced(name);
            }
        }
    }
}

/// The AppleScript as it is, only without the rights that need a password.
#[cfg(target_os = "macos")]
#[test]
fn osascript_hands_every_name_to_the_script() {
    let with_prompt = elevate_unix::RUN_AS_ADMINISTRATOR;
    let without_prompt = with_prompt.replace(" with administrator privileges", "");
    assert_ne!(without_prompt, with_prompt);
    for name in HOSTILE {
        let swap = swap_of(name, name);
        let mut command = Command::new("/usr/bin/osascript");
        command.args(["-e", &without_prompt, elevate_unix::REPLACE_BUNDLE]);
        command.arg(&swap.folder).arg(ID).arg(name).arg(&swap.new);
        let output = command.output().unwrap();
        assert!(output.status.success(), "{name:?}: {output:?}");
        swap.assert_replaced(name);
    }
}

/// A user may create the prepared directory beside the app and still not replace the app: a bundle that root installed,
/// or an AppImage of another user in a folder like `/tmp`.
#[test]
fn the_scripts_take_the_place_of_the_prepared_directory_of_the_user() {
    for script in [elevate_unix::REPLACE_APPIMAGE, elevate_unix::REPLACE_BUNDLE] {
        let mut swap = swap_of("apps", "App");
        let dir = swap.folder.join(dir::dir_name(ID));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("files.txt"), "").unwrap();
        fs::rename(&swap.new, dir.join("current")).unwrap();
        swap.new = dir.join("current");
        let output = swap.run("/bin/sh", script);
        assert!(output.status.success(), "{output:?}");
        swap.assert_replaced("App");
    }
}

#[test]
fn the_scripts_delete_what_a_killed_run_left() {
    let uid = unsafe { libc::geteuid() };
    for (script, keeps_backups) in [(elevate_unix::REPLACE_APPIMAGE, false), (elevate_unix::REPLACE_BUNDLE, true)] {
        // the user of the test in the place of root
        let as_user = script.replace("-user 0", &format!("-user {uid}"));
        assert!(script.contains("-user 0"));
        let swap = swap_of("apps", "App");
        let leave = |name: &str, content: &str, days: u64| {
            let dir = swap.folder.join(name);
            fs::create_dir_all(dir.join(content)).unwrap();
            let time = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
            File::open(&dir).unwrap().set_modified(time).unwrap();
            dir
        };
        let dead = leave(&format!(".velopack-{}", "a".repeat(32)), "new", 3);
        let recent = leave(&format!(".velopack-{}", "b".repeat(32)), "new", 0);
        let backup = leave(&format!(".velopack-{}", "c".repeat(32)), "old", 3);
        let other = leave("-other", "new", 3);

        let output = swap.run("/bin/sh", &as_user);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&swap.app).unwrap(), "new");
        assert!(!dead.exists());
        assert!(recent.exists() && other.exists());
        assert_eq!(
            backup.exists(),
            keeps_backups,
            "only macOS keeps the previous version of an app for a moment"
        );
    }
}

/// The next start of the app runs the script again with the same id.
#[test]
fn the_scripts_do_not_use_an_incomplete_copy_of_a_killed_run() {
    for script in [elevate_unix::REPLACE_APPIMAGE, elevate_unix::REPLACE_BUNDLE] {
        let swap = swap_of("apps", "App");
        fs::create_dir_all(swap.folder.join(dir::dir_name(ID)).join("new")).unwrap();
        let output = swap.run("/bin/sh", script);
        assert!(output.status.success(), "{output:?}");
        swap.assert_replaced("App");
    }
}

#[test]
fn an_app_image_that_cannot_be_copied_leaves_nothing() {
    let swap = swap_of("apps", "App");
    let path = swap.fake("cat", "echo incomplete; exit 1");
    let output = swap
        .command("/bin/sh", elevate_unix::REPLACE_APPIMAGE)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&swap.app).unwrap(), "old");
    assert_eq!(fs::read_dir(&swap.folder).unwrap().count(), 1, "the incomplete copy is left");
}

#[test]
fn a_failed_cleanup_does_not_stop_an_update() {
    for script in [elevate_unix::REPLACE_APPIMAGE, elevate_unix::REPLACE_BUNDLE] {
        let swap = swap_of("apps", "App");
        let path = swap.fake("find", "exit 1");
        let output = swap.command("/bin/sh", script).env("PATH", path).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        swap.assert_replaced("App");
    }
}

/// `sh` of macOS is bash. Another shell may not run the trap when a signal ends it.
#[test]
fn the_bundle_is_put_back_when_the_script_ends_between_its_moves() {
    for ending in ["exit 1", "kill -TERM $PPID"] {
        let swap = swap_of("apps", "it's an app");
        let path = swap.fake("mv", &format!("case \"$1\" in */new) {ending}; exit 1;; esac\nexec /bin/mv \"$@\""));
        let output = swap
            .command("/bin/bash", elevate_unix::REPLACE_BUNDLE)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{ending}: {output:?}");
        assert_eq!(fs::read_to_string(&swap.app).unwrap(), "old", "{ending}");
    }
}

/// Root copies the new image to a file beside the old one. When the updater is killed meanwhile, the copy still gets
/// the whole image, and the old one is there until it did.
#[test]
fn an_updater_killed_during_the_elevated_copy_leaves_a_whole_app_image() {
    if let Some(root) = std::env::var_os("TEST_ROOT") {
        // the updater that is killed
        let new = std::env::var_os("TEST_NEW").unwrap();
        let _ = elevate_unix::replace_appimage(Path::new(&root), ID, Path::new(&new));
        return;
    }
    let swap = swap_of("apps", "it's an app");
    let image = Rng(3).bytes(3_000_000);
    fs::write(&swap.new, &image).unwrap();
    let (started, go) = (swap.tmp.path().join("started"), swap.tmp.path().join("go"));
    // a prompt that is answered once the updater is gone
    let pkexec = format!(
        "touch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\nexec \"$@\"",
        started.display(),
        go.display()
    );
    let mut updater = this_test("an_updater_killed_during_the_elevated_copy_leaves_a_whole_app_image")
        .env("TEST_ROOT", &swap.app)
        .env("TEST_NEW", &swap.new)
        .env("PATH", swap.fake("pkexec", &pkexec))
        .spawn()
        .unwrap();
    wait_until("the prompt is there", || started.exists());
    updater.kill().unwrap();
    updater.wait().unwrap();
    assert_eq!(fs::read_to_string(&swap.app).unwrap(), "old");

    File::create(go).unwrap();
    wait_until("the app is replaced", || fs::read(&swap.app).unwrap() != b"old");
    assert!(fs::read(&swap.app).unwrap() == image, "the AppImage is not complete");
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    for _ in 0..200 {
        if is_so() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("Waited too long until {what}.");
}
