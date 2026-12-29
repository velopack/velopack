#![allow(unused_imports)]

mod common;
use common::*;
use std::hint::assert_unchecked;
use std::{fs, path::Path, path::PathBuf};
use tempfile::tempdir;

use velopack::bundle::load_bundle_from_file;
use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack_bins::*;

/// Moves the default store, which Setup and the `apply` command of old libraries use, into a temporary folder for as
/// long as that folder lives. The tests that do this run one at a time.
#[cfg(target_os = "windows")]
fn test_store() -> tempfile::TempDir {
    let store = tempdir().unwrap();
    std::env::set_var("VELOPACK_TEST_STORE", store.path());
    store
}

/// The prepared directories that are left in the root of an app.
#[cfg(target_os = "windows")]
fn prepared_dirs(root: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root).unwrap().flatten().map(|entry| entry.path());
    entries.filter(|path| path.file_name().and_then(prepared::dir::id_of).is_some()).collect()
}

/// Runs `command`, which takes long, and checks that it held the lock of the app meanwhile: then no sweep of another
/// app touches what it works with.
#[cfg(target_os = "windows")]
fn assert_holds_app_lock<T: Send>(store: &Path, app_id: &str, command: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let running = scope.spawn(command);
        let mut was_held = false;
        while !running.is_finished() {
            was_held |= velopack::store::try_lock_app(store, app_id).is_err();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(was_held, "the lock of the app was not held");
        running.join().unwrap()
    })
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_install_apply_uninstall() {
    use velopack_bins::windows::known_path;

    dialogs::set_silent(true);
    let store = test_store();

    let fixtures = find_fixtures();

    let app_id = "AvaloniaCrossPlat";
    let pkg_name = "AvaloniaCrossPlat-1.0.11-win-full.nupkg";

    let start_menu = PathBuf::from(known_path::get_start_menu().unwrap());
    let desktop = PathBuf::from(known_path::get_user_desktop().unwrap());

    let lnk_start_1 = start_menu.join(format!("{}.lnk", app_id));
    let lnk_desktop_1 = desktop.join(format!("{}.lnk", app_id));
    let lnk_start_2 = start_menu.join(format!("{}.lnk", "AvaloniaCross Updated"));
    let lnk_desktop_2 = desktop.join(format!("{}.lnk", "AvaloniaCross Updated"));
    let _ = fs::remove_file(&lnk_start_1);
    let _ = fs::remove_file(&lnk_desktop_1);
    let _ = fs::remove_file(&lnk_start_2);
    let _ = fs::remove_file(&lnk_desktop_2);

    let nupkg = fixtures.join(pkg_name);

    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, None).unwrap();

    assert!(!lnk_desktop_1.exists()); // desktop is created during update
    assert!(lnk_start_1.exists());

    assert!(tmp_buf.join("Update.exe").exists());
    assert!(tmp_buf.join("current").join("AvaloniaCrossPlat.exe").exists());
    assert!(tmp_buf.join("current").join("sq.version").exists());
    // the package is not kept, and nothing of the install is left
    assert!(!tmp_buf.join("packages").exists());
    assert!(prepared_dirs(&tmp_buf).is_empty());
    assert!(velopack::store::read_records(store.path()).is_empty());

    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    assert_eq!(app_id, locator.get_manifest_id());
    assert_eq!(semver::Version::parse("1.0.11").unwrap(), locator.get_manifest_version());

    let pkg_name_apply = "AvaloniaCrossPlat-1.0.15-win-full.nupkg";
    let nupkg_apply = fixtures.join(pkg_name_apply);
    commands::apply(
        &locator,
        false,
        shared::OperationWait::NoWait,
        Some(&nupkg_apply),
        None,
        commands::HookRunMode::None,
    )
    .unwrap();

    // shortcuts are renamed, and desktop is created
    assert!(!lnk_desktop_1.exists());
    assert!(!lnk_start_1.exists());
    assert!(lnk_desktop_2.exists());
    assert!(lnk_start_2.exists());

    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    assert_eq!(semver::Version::parse("1.0.15").unwrap(), locator.get_manifest_version());
    assert!(prepared_dirs(&tmp_buf).is_empty());
    assert!(velopack::store::read_records(store.path()).is_empty());

    commands::uninstall(&locator, false).unwrap();
    assert!(!tmp_buf.join("current").exists());
    assert!(!store.path().join("apps").join(app_id).exists());

    assert!(!lnk_desktop_1.exists());
    assert!(!lnk_start_1.exists());
    assert!(!lnk_desktop_2.exists());
    assert!(!lnk_start_2.exists());
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_install_preserve_symlinks() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures();
    let pkg_name = "Test.Squirrel-App-1.0.0-symlinks-full.nupkg";
    let nupkg = fixtures.join(pkg_name);

    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();

    commands::install(&mut tmp_zip, Some(&tmp_buf), None, None).unwrap();

    assert!(tmp_buf.join("current").join("actual").join("file.txt").exists());
    assert!(tmp_buf.join("current").join("other").join("syml").exists());
    assert!(tmp_buf.join("current").join("other").join("sym.txt").exists());
    assert!(tmp_buf.join("current").join("other").join("syml").join("file.txt").exists());

    assert_eq!(
        "hello",
        fs::read_to_string(tmp_buf.join("current").join("actual").join("file.txt")).unwrap()
    );
    assert_eq!(
        "hello",
        fs::read_to_string(tmp_buf.join("current").join("other").join("sym.txt")).unwrap()
    );
}

/// Setup over an existing install replaces the app and what marks or belongs to the previous install, and leaves the
/// rest of the root alone.
#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_install_over_an_existing_install() {
    dialogs::set_silent(true);
    let store = test_store();
    let fixtures = find_fixtures();
    let tmp_dir = tempdir().unwrap();
    let root = tmp_dir.path().join("app");
    let install = |version: &str| {
        let package = fixtures.join(format!("AvaloniaCrossPlat-{version}-win-full.nupkg"));
        commands::install(&mut load_bundle_from_file(package).unwrap(), Some(&root), None, None).unwrap();
        auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.clone(), None)).unwrap()
    };
    install("1.0.11");
    for marker in [".msi-installed", ".portable"] {
        fs::write(root.join(marker), "").unwrap();
    }
    fs::create_dir_all(root.join("packages")).unwrap();
    fs::write(root.join("packages").join("AvaloniaCrossPlat-1.0.11-full.nupkg"), "a package").unwrap();
    fs::create_dir_all(root.join("app-1.0.0")).unwrap();
    fs::write(root.join("settings.json"), "of the user").unwrap();

    // while a file of the app is open, Setup cannot move the app away: it waits with its locks held, and then fails
    let open = fs::File::open(root.join("current").join("sq.version")).unwrap();
    let package = fixtures.join("AvaloniaCrossPlat-1.0.15-win-full.nupkg");
    let failed = assert_holds_app_lock(store.path(), "AvaloniaCrossPlat", || {
        commands::install(&mut load_bundle_from_file(&package).unwrap(), Some(&root), None, None)
    });
    assert!(failed.is_err(), "Setup replaced an app that has an open file");
    drop(open);

    let locator = install("1.0.15");
    assert_eq!(semver::Version::parse("1.0.15").unwrap(), locator.get_manifest_version());
    assert!(!locator.get_is_portable() && !locator.get_is_msi_install());
    assert!(!root.join("packages").exists() && !root.join("app-1.0.0").exists());
    assert_eq!(fs::read_to_string(root.join("settings.json")).unwrap(), "of the user");
    assert!(prepared_dirs(&root).is_empty());
    assert!(velopack::store::read_records(store.path()).is_empty());
    commands::uninstall(&locator, false).unwrap();
}

/// Runs Setup with the package of the given version, up to the kill point if one is given.
#[cfg(all(target_os = "windows", feature = "windows", debug_assertions))]
fn run_setup(version: &str, root: &Path, kill_point: &str) -> std::process::Output {
    let package = find_fixtures().join(format!("AvaloniaCrossPlat-{version}-win-full.nupkg"));
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_setup"));
    command.arg("--silent").arg("--debug").arg(package).arg("--installto").arg(root);
    command.env("VELOPACK_FAILPOINT", kill_point).output().unwrap()
}

/// A Setup that was killed leaves an app that is whole, or that the next command of its updater makes whole, and the
/// next Setup removes what the killed one prepared.
#[cfg(all(target_os = "windows", feature = "windows", debug_assertions))]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_setup_that_was_killed() {
    use shared::failpoint::EXIT_CODE;

    dialogs::set_silent(true);
    let store = test_store();
    let tmp_dir = tempdir().unwrap();
    let root = tmp_dir.path().join("app");
    let installed_version = || {
        let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.clone(), None)).unwrap();
        locator.get_manifest_version_full_string()
    };
    let assert_nothing_left = || {
        assert!(prepared_dirs(&root).is_empty());
        assert!(velopack::store::read_records(store.path()).is_empty());
    };

    // before the swap of a first install
    assert_eq!(run_setup("1.0.11", &root, "directory-created").status.code(), Some(EXIT_CODE));
    assert!(!root.join("current").exists());
    assert_eq!(prepared_dirs(&root).len(), 1);
    assert!(run_setup("1.0.11", &root, "").status.success());
    assert_eq!(installed_version(), "1.0.11");
    assert_nothing_left();

    // before the swap of an install over that one
    assert_eq!(run_setup("1.0.15", &root, "directory-created").status.code(), Some(EXIT_CODE));
    assert_eq!(installed_version(), "1.0.11");

    // between its two renames: the next command of the updater puts the previous version back
    assert_eq!(run_setup("1.0.15", &root, "between-renames").status.code(), Some(EXIT_CODE));
    assert!(!root.join("current").exists());
    let mut sweep = std::process::Command::new(env!("CARGO_BIN_EXE_update"));
    sweep
        .args(["sweep", "--silent"])
        .arg("--rootDir")
        .arg(&root)
        .arg("--storeDir")
        .arg(store.path());
    assert!(sweep.output().unwrap().status.success());
    assert_eq!(installed_version(), "1.0.11");

    // and so does the next Setup, before it does anything else
    assert_eq!(run_setup("1.0.15", &root, "between-renames").status.code(), Some(EXIT_CODE));
    assert!(!root.join("current").exists());
    assert_eq!(run_setup("1.0.15", &root, "directory-created").status.code(), Some(EXIT_CODE));
    assert_eq!(installed_version(), "1.0.11");

    assert!(run_setup("1.0.15", &root, "").status.success());
    assert_eq!(installed_version(), "1.0.15");
    assert_nothing_left();
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.clone(), None)).unwrap();
    commands::uninstall(&locator, false).unwrap();
}

/// Copies the nupkg at `src` to `dest`, inserting `<channel>{channel}</channel>` into its nuspec.
#[cfg(target_os = "windows")]
fn repack_nupkg_with_channel(src: &Path, dest: &Path, channel: &str) {
    use std::io::{Read, Write};
    let mut src_zip = zip::ZipArchive::new(fs::File::open(src).unwrap()).unwrap();
    let mut dest_zip = zip::ZipWriter::new(fs::File::create(dest).unwrap());
    for i in 0..src_zip.len() {
        if src_zip.by_index(i).unwrap().name().unwrap().ends_with(".nuspec") {
            let mut entry = src_zip.by_index(i).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut nuspec = String::new();
            entry.read_to_string(&mut nuspec).unwrap();
            drop(entry);
            let patched = nuspec.replace("<version>", &format!("<channel>{}</channel><version>", channel));
            assert!(patched.contains("</channel>"), "fixture nuspec should gain a channel element");
            dest_zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            dest_zip.write_all(patched.as_bytes()).unwrap();
        } else {
            dest_zip.raw_copy_file(src_zip.by_index_raw(i).unwrap()).unwrap();
        }
    }
    dest_zip.finish().unwrap();
}

/// Deletes the start menu shortcut created by installing the AvaloniaCrossPlat fixture.
#[cfg(target_os = "windows")]
fn remove_avalonia_shortcut() {
    use velopack_bins::windows::known_path;
    let start_menu = PathBuf::from(known_path::get_start_menu().unwrap());
    let _ = fs::remove_file(start_menu.join("AvaloniaCrossPlat.lnk"));
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_install_channel_override_patches_manifest() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures();

    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().join("install");
    let nupkg = tmp_dir.path().join("AvaloniaCrossPlat-1.0.11-win-full.nupkg");
    repack_nupkg_with_channel(&fixtures.join("AvaloniaCrossPlat-1.0.11-win-full.nupkg"), &nupkg, "win-stable");

    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, Some("beta")).unwrap();
    remove_avalonia_shortcut();

    let manifest = fs::read_to_string(tmp_buf.join("current").join("sq.version")).unwrap();
    assert!(manifest.contains("<channel>beta</channel>"));
    assert!(!manifest.contains("win-stable"));

    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    assert_eq!("beta", locator.get_manifest_channel());
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_install_channel_override_without_channel_element_is_non_fatal() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures();
    // this fixture's nuspec has no <channel> element; the override cannot apply but the
    // install must still succeed
    let nupkg = fixtures.join("AvaloniaCrossPlat-1.0.11-win-full.nupkg");

    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, Some("beta")).unwrap();
    remove_avalonia_shortcut();

    assert!(tmp_buf.join("current").join("AvaloniaCrossPlat.exe").exists());
    let manifest = fs::read_to_string(tmp_buf.join("current").join("sq.version")).unwrap();
    assert!(!manifest.contains("<channel>"));
}

#[test]
pub fn test_patch_apply() {
    dialogs::set_silent(true);
    let fixtures = find_fixtures();

    let old_file = fixtures.join("obs29.1.2.dll");
    let new_file = fixtures.join("obs30.0.2.dll");
    let p1 = fixtures.join("obs-size.patch");
    let p2 = fixtures.join("obs-speed.patch");

    fn get_sha1(file: &PathBuf) -> String {
        let file_bytes = fs::read(file).unwrap();
        let mut sha1 = sha1_smol::Sha1::new();
        sha1.update(&file_bytes);
        sha1.digest().to_string()
    }

    let expected_sha1 = get_sha1(&new_file);
    let tmp_file = Path::new("temp.patch").to_path_buf();

    velopack_bins::commands::zstd_patch_single(&old_file, &p1, &tmp_file).unwrap();
    let tmp_sha1 = get_sha1(&tmp_file);
    fs::remove_file(&tmp_file).unwrap();
    assert_eq!(expected_sha1, tmp_sha1);

    velopack_bins::commands::zstd_patch_single(&old_file, &p2, &tmp_file).unwrap();
    let tmp_sha1 = get_sha1(&tmp_file);
    fs::remove_file(&tmp_file).unwrap();
    assert_eq!(expected_sha1, tmp_sha1);
}

/// The `patch` command of old libraries works in a scratch directory of the store, which it leaves empty.
#[test]
pub fn test_patch_command() {
    let fixtures = find_fixtures();
    let tmp_dir = tempdir().unwrap();
    let store = tmp_dir.path().join("store");
    let output = tmp_dir.path().join("Clowd-3.4.293-full.nupkg");
    let mut patch = std::process::Command::new(env!("CARGO_BIN_EXE_update"));
    patch.arg("patch").arg("--old").arg(fixtures.join("Clowd-3.4.287-full.nupkg"));
    // only the last package names the main exe, which a manifest needs on Windows
    for version in ["3.4.288", "3.4.291", "3.4.292", "3.4.293"] {
        patch.arg("--delta").arg(fixtures.join(format!("Clowd-{version}-delta.nupkg")));
    }
    patch
        .arg("--output")
        .arg(&output)
        .arg("--log")
        .arg(tmp_dir.path().join("update.log"))
        .env("VELOPACK_TEST_STORE", &store);
    assert!(patch.output().unwrap().status.success());

    let manifest = load_bundle_from_file(&output).unwrap().read_manifest().unwrap();
    assert_eq!(manifest.version, semver::Version::parse("3.4.293").unwrap());
    assert_eq!(fs::read_dir(store.join("tmp")).unwrap().count(), 0);
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_apply_corrupt_package_is_deleted() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures();

    // 1. Install a valid app so we have a working locator
    let nupkg = fixtures.join("AvaloniaCrossPlat-1.0.11-win-full.nupkg");
    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, None).unwrap();

    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();

    // 2. Create a corrupt package file (not a valid zip)
    let corrupt_pkg = tmp_buf.join("packages").join("corrupt-1.0.0-full.nupkg");
    fs::create_dir_all(corrupt_pkg.parent().unwrap()).unwrap();
    fs::write(&corrupt_pkg, b"THIS_IS_NOT_A_VALID_ZIP_FILE").unwrap();
    assert!(corrupt_pkg.exists());

    // 3. Apply should fail because the package is corrupt
    let result = commands::apply(
        &locator,
        false,
        shared::OperationWait::NoWait,
        Some(&corrupt_pkg),
        None,
        commands::HookRunMode::None,
    );
    assert!(result.is_err(), "Apply should fail with a corrupt package");

    // 4. The corrupt package should have been deleted to prevent an update loop
    assert!(!corrupt_pkg.exists(), "Corrupt package should be deleted after failed apply");
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_apply_locked_dir_does_not_delete_package() {
    dialogs::set_silent(true);
    let store = test_store();
    let fixtures = find_fixtures();

    // 1. Install a valid app so we have a working locator
    let nupkg = fixtures.join("AvaloniaCrossPlat-1.0.11-win-full.nupkg");
    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(nupkg).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, None).unwrap();

    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();

    // 2. Copy the update package to a temp location (don't use the fixture directly)
    let update_pkg = tmp_buf.join("packages").join("AvaloniaCrossPlat-1.0.15-win-full.nupkg");
    fs::create_dir_all(update_pkg.parent().unwrap()).unwrap();
    fs::copy(fixtures.join("AvaloniaCrossPlat-1.0.15-win-full.nupkg"), &update_pkg).unwrap();
    assert!(update_pkg.exists());

    // 3. Hold a file handle open in the current dir to prevent the rename during install phase.
    //    On Windows, an open handle without FILE_SHARE_DELETE prevents the parent directory rename.
    let locked_file = tmp_buf.join("current").join("AvaloniaCrossPlat.exe");
    let _handle = fs::File::open(&locked_file).expect("should be able to open file to lock it");

    // 4. Apply should fail because the directory rename is blocked by the locked file. It waits with its locks held.
    let result = assert_holds_app_lock(store.path(), "AvaloniaCrossPlat", || {
        commands::apply(
            &locator,
            false,
            shared::OperationWait::NoWait,
            Some(&update_pkg),
            None,
            commands::HookRunMode::None,
        )
    });
    assert!(result.is_err(), "Apply should fail when current dir is locked");

    // 5. The package should NOT be deleted — the failure was in the install phase, not staging
    assert!(update_pkg.exists(), "Valid package should be preserved when install phase fails");
}

/// The `apply` command holds the swap lock across its renames, so the recovery of another command cannot put a
/// previous version back while `current` is missing for a moment.
#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_apply_holds_the_swap_lock() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures();
    let tmp_dir = tempdir().unwrap();
    let tmp_buf = tmp_dir.path().to_path_buf();
    let mut tmp_zip = load_bundle_from_file(fixtures.join("AvaloniaCrossPlat-1.0.11-win-full.nupkg")).unwrap();
    commands::install(&mut tmp_zip, Some(&tmp_buf), None, None).unwrap();
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    let update_pkg = fixtures.join("AvaloniaCrossPlat-1.0.15-win-full.nupkg");
    let apply = |locator: &velopack::locator::VelopackLocator| {
        commands::apply(
            locator,
            false,
            shared::OperationWait::NoWait,
            Some(&update_pkg),
            None,
            commands::HookRunMode::None,
        )
    };

    // another process is swapping (or recovering) the application directory
    let lock = velopack::lockfile::LockFile::try_acquire_lock(tmp_buf.join(prepared::recover::SWAP_LOCK_NAME)).unwrap();
    assert!(apply(&locator).is_err(), "apply must not swap while the swap lock is held");
    let still = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    assert_eq!(semver::Version::parse("1.0.11").unwrap(), still.get_manifest_version());
    drop(lock);

    apply(&locator).unwrap();
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(tmp_buf.clone(), None)).unwrap();
    assert_eq!(semver::Version::parse("1.0.15").unwrap(), locator.get_manifest_version());
    // the lock is released once the swap is done
    drop(velopack::lockfile::LockFile::try_acquire_lock_once(tmp_buf.join(prepared::recover::SWAP_LOCK_NAME)).unwrap());
    commands::uninstall(&locator, false).unwrap();
}

#[test]
pub fn test_delta_apply_legacy() {
    dialogs::set_silent(true);
    let fixtures = find_fixtures();
    let base = fixtures.join("Clowd-3.4.287-full.nupkg");
    let d1 = fixtures.join("Clowd-3.4.288-delta.nupkg");
    let d2 = fixtures.join("Clowd-3.4.291-delta.nupkg");
    let d3 = fixtures.join("Clowd-3.4.292-delta.nupkg");
    let d4 = fixtures.join("Clowd-3.4.293-delta.nupkg");

    let deltas = vec![&d1, &d2, &d3, &d4];

    let tmp_dir = tempdir().unwrap();
    let temp_output = tmp_dir.path().join("Clowd-3.4.293-full.nupkg");
    commands::delta(&base, deltas, tmp_dir.path(), &temp_output).unwrap();

    let mut bundle = load_bundle_from_file(temp_output).unwrap();
    let manifest = bundle.read_manifest().unwrap();

    assert_eq!(manifest.id, "Clowd");
    assert_eq!(manifest.version, semver::Version::parse("3.4.293").unwrap());

    #[cfg(not(target_os = "linux"))]
    {
        let extract_dir = tmp_dir.path().join("_extracted");
        bundle.extract_lib_contents_to_path(&extract_dir, |_| {}).unwrap();

        let extracted = extract_dir.join("Clowd.dll");
        assert!(extracted.exists());
    }
}

/// A package produced by the chunk-aligned writer (golden fixture from the vpk side) must install and
/// apply as a whole exactly like an EasyZip package: `sq.chunks` lands in `current/` and the metadata
/// trailer entry is ignored.
#[cfg(target_os = "windows")]
#[test]
#[serial_test::file_serial(shortcuts)]
pub fn test_apply_v2_fixture_with_classic_apply() {
    dialogs::set_silent(true);
    let _store = test_store();
    let fixtures = find_fixtures().join("delta-v2");
    let v1 = fixtures.join("ChunkTestApp-1.0.0-win-full.nupkg");
    let v2 = fixtures.join("ChunkTestApp-1.1.0-win-full.nupkg");

    let tmp_dir = tempdir().unwrap();
    let root = tmp_dir.path().join("app");
    let mut v1_zip = load_bundle_from_file(&v1).unwrap();
    commands::install(&mut v1_zip, Some(&root), None, None).unwrap();
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.clone(), None)).unwrap();
    assert_eq!(locator.get_manifest_version(), semver::Version::parse("1.0.0").unwrap());
    assert!(root.join("current").join("sq.chunks").exists());

    commands::apply(
        &locator,
        false,
        shared::OperationWait::NoWait,
        Some(&v2),
        None,
        commands::HookRunMode::None,
    )
    .unwrap();
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.clone(), None)).unwrap();
    assert_eq!(locator.get_manifest_version(), semver::Version::parse("1.1.0").unwrap());

    // the installed tree equals the package's lib/app contents, byte for byte
    let extracted = tmp_dir.path().join("extracted");
    let v2_zip = load_bundle_from_file(&v2).unwrap();
    v2_zip.extract_lib_contents_to_path(&extracted, |_| {}).unwrap();
    for entry in walkdir::WalkDir::new(&extracted) {
        let entry = entry.unwrap();
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(&extracted).unwrap();
            assert_eq!(
                fs::read(entry.path()).unwrap(),
                fs::read(root.join("current").join(rel)).unwrap(),
                "{:?}",
                rel
            );
        }
    }
    assert!(root.join("current").join("sq.chunks").exists());
    assert!(!root.join("current").join("package").exists());
    commands::uninstall(&locator, false).unwrap();
}
