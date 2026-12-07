#![cfg(windows)]

// Filesystem-only tests. The test process never starts an updater, app, shell,
// hooks, or operating-system integration; all paths are under one unique root.
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};
use velopack::{
    bundle::Manifest,
    locator::{VelopackLocator, VelopackLocatorConfig},
};
use velopack_bins::commands::{prepared_update::recover, private_root::PrivateRoot};
use walkdir::WalkDir;

fn root() -> TempDir {
    let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let root = Builder::new().prefix("velopack-crash-recovery-test-").tempdir_in(base).unwrap();
    fs::create_dir(root.path().join("packages")).unwrap();
    let guard = PrivateRoot::open(root.path()).unwrap_or_else(|error| panic!("INCONCLUSIVE: fixture or external ancestor is ineligible: {error:#}"));
    guard
        .open_child_directory(&root.path().join("packages"))
        .unwrap_or_else(|error| panic!("INCONCLUSIVE: package directory is ineligible: {error:#}"));
    drop(guard);
    root
}

fn write_version(dir: &Path, version: &[u8]) {
    fs::create_dir(dir).unwrap();
    fs::write(dir.join("app.bin"), version).unwrap();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn repeated_startup_recovery_preserves_current_and_previous_after_swap() {
    let root = root();
    let current = root.path().join("current");
    let previous = root.path().join(".velopack-previous");
    write_version(&current, b"version 2");
    write_version(&previous, b"version 1");

    // Both directories can exist whether the interrupted post-update hook
    // never ran, partly ran, or finished. Do not infer completion from them.
    for _ in 0..2 {
        recover(root.path()).expect("filesystem-only startup recovery");
        assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"version 2");
        assert_eq!(fs::read(previous.join("app.bin")).unwrap(), b"version 1");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn later_legacy_swap_interruption_never_restores_stale_previous_over_newer_version() {
    let root = root();
    let current = root.path().join("current");
    let previous = root.path().join(".velopack-previous");
    let legacy_temp = root.path().join("packages/VelopackTemp");
    let legacy_old = legacy_temp.join("tmp_0123456789ABCDEF");
    fs::create_dir(&legacy_temp).unwrap();
    write_version(&current, b"version 2");
    write_version(&previous, b"version 1");

    // A previous prepared swap succeeded, but a subsequent legacy apply was
    // interrupted after moving v2 out and before moving v3 into current.
    // Calling filesystem recovery must not mistake the v1 backup for v2.
    fs::rename(&current, &legacy_old).unwrap();
    let _outcome = recover(root.path());

    if current.exists() {
        assert_eq!(
            fs::read(current.join("app.bin")).unwrap(),
            b"version 2",
            "recovery must not install stale version 1 as current"
        );
    }
    let versions: Vec<_> = WalkDir::new(root.path())
        .follow_links(false)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file() && entry.file_name() == "app.bin")
        .map(|entry| fs::read(entry.path()).unwrap())
        .collect();
    assert!(versions.iter().any(|bytes| bytes == b"version 1"), "previous version was lost");
    assert!(versions.iter().any(|bytes| bytes == b"version 2"), "last current version was lost");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn missing_current_directory_strands_existing_direct_launch_target() {
    let root = root();
    let current = root.path().join("current");
    let previous = root.path().join(".velopack-previous");
    let stage = root.path().join(".velopack-prepared");
    fs::create_dir(&current).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(current.join("App.exe"), b"version 1").unwrap();
    fs::write(stage.join("App.exe"), b"version 2").unwrap();

    let config = VelopackLocatorConfig {
        RootAppDir: root.path().to_path_buf(),
        PackagesDir: root.path().join("packages"),
        CurrentBinaryDir: current.clone(),
        ..Default::default()
    };
    let manifest = Manifest {
        // Keep even the locator's unexpected unwritable-root fallback inside
        // this disposable fixture instead of writing to shared LocalAppData.
        id: root.path().to_string_lossy().into_owned(),
        main_exe: "App.exe".into(),
        ..Default::default()
    };
    let locator = VelopackLocator::new_with_manifest(config, manifest);
    // Shortcut creation and start_package both use this existing direct target.
    let direct_target = locator.get_main_exe_path();
    assert_eq!(direct_target, current.join("App.exe"));
    assert!(direct_target.is_file());

    // A crash leaves this precise state before any recovery code can run.
    fs::rename(&current, &previous).unwrap();
    assert_eq!(fs::read(previous.join("App.exe")).unwrap(), b"version 1");
    assert_eq!(fs::read(stage.join("App.exe")).unwrap(), b"version 2");
    // Characterization of this crash window, not a passing recovery criterion:
    // filesystem recovery cannot run if the direct target never starts.
    assert!(!direct_target.exists());
}
