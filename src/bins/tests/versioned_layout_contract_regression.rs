#![cfg(windows)]

// These tests use disposable filesystem trees and a fixture archive only. They
// do not install Velopack, inspect OS shortcuts, touch the registry, or launch
// an application or updater process.
use anyhow::anyhow;
use semver::Version;
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::tempdir;
use velopack::{
    bundle::{load_bundle_from_file, Manifest},
    locator::{VERSIONED_ACTIVE_FILE, VERSIONED_PREVIOUS_FILE},
};
use velopack_bins::commands::versioned_layout::{
    activate_update, activate_update_with_observer, has_verified_launcher, initialize_install, resolve_active_version, stable_launcher_path,
    LayoutCheckpoint,
};
use zip::{write::SimpleFileOptions, ZipWriter};

const LAUNCHER_BYTES: &[u8] = b"fixture execution stub";

fn app_manifest(version: &str) -> Manifest {
    Manifest {
        id: "VersionedLayoutFixture".into(),
        version: Version::parse(version).unwrap(),
        main_exe: "App.exe".into(),
        ..Default::default()
    }
}

fn manifest_xml(version: &str) -> String {
    format!("<package><metadata><id>VersionedLayoutFixture</id><version>{version}</version><mainExe>App.exe</mainExe></metadata></package>")
}

fn write_app_tree(directory: &Path, version: &str, executable: &[u8], data: &[u8]) {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join("sq.version"), manifest_xml(version)).unwrap();
    fs::write(directory.join("App.exe"), executable).unwrap();
    fs::create_dir_all(directory.join("data")).unwrap();
    fs::write(directory.join("data/content.bin"), data).unwrap();
}

fn write_launcher_bundle(root: &Path) -> PathBuf {
    let path = root.join("fixture.nupkg");
    let mut archive = ZipWriter::new(File::create(&path).unwrap());
    archive
        .start_file("lib/app/Fixture_ExecutionStub.exe", SimpleFileOptions::default())
        .unwrap();
    archive.write_all(LAUNCHER_BYTES).unwrap();
    archive.finish().unwrap();
    path
}

fn version_directory(root: &Path, version: &str) -> PathBuf {
    root.join("current/versions").join(version)
}

fn assert_selected_payload(root: &Path, version: &str, executable: &[u8]) {
    let selected = resolve_active_version(root).unwrap().expect("a complete version must be selected");
    assert_eq!(selected, version_directory(root, version));
    assert_eq!(fs::read(selected.join("App.exe")).unwrap(), executable);
}

fn initialize_fixture_layout(root: &Path, bundle_path: &Path) {
    let source = root.join("initial-source");
    write_app_tree(&source, "1.0.0", b"application v1", b"data v1");
    let bundle = load_bundle_from_file(bundle_path).unwrap();
    assert!(initialize_install(root, &app_manifest("1.0.0"), &source, &bundle).unwrap());
}

#[test]
fn install_keeps_main_executable_path_stable_and_places_payload_in_version_directory() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let bundle_path = write_launcher_bundle(root);
    initialize_fixture_layout(root, &bundle_path);

    let stable_path = root.join("current/App.exe");
    assert_eq!(stable_launcher_path(root, "Fallback.exe"), stable_path);
    assert_eq!(fs::read(&stable_path).unwrap(), LAUNCHER_BYTES);
    assert!(has_verified_launcher(root));
    assert_selected_payload(root, "1.0.0", b"application v1");
    assert_eq!(fs::read(version_directory(root, "1.0.0").join("data/content.bin")).unwrap(), b"data v1");
    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_ACTIVE_FILE)).unwrap().trim(),
        "1.0.0"
    );
}

#[test]
fn ordinary_update_migrates_legacy_payload_and_retains_the_shortcut_target_path() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let legacy_target = root.join("current/App.exe");
    write_app_tree(&root.join("current"), "1.0.0", b"legacy application v1", b"legacy data");
    let target_source = root.join("update-source");
    write_app_tree(&target_source, "2.0.0", b"application v2", b"data v2");
    let bundle_path = write_launcher_bundle(root);
    let bundle = load_bundle_from_file(&bundle_path).unwrap();

    let target = activate_update(root, &target_source, &app_manifest("1.0.0"), &app_manifest("2.0.0"), &bundle).unwrap();

    assert_eq!(target, version_directory(root, "2.0.0"));
    assert_eq!(legacy_target, stable_launcher_path(root, "App.exe"));
    assert_eq!(fs::read(&legacy_target).unwrap(), LAUNCHER_BYTES);
    assert!(has_verified_launcher(root));
    assert_eq!(
        fs::read(version_directory(root, "1.0.0").join("App.exe")).unwrap(),
        b"legacy application v1"
    );
    assert_eq!(
        fs::read(version_directory(root, "1.0.0").join("data/content.bin")).unwrap(),
        b"legacy data"
    );
    assert_selected_payload(root, "2.0.0", b"application v2");
    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_PREVIOUS_FILE)).unwrap().trim(),
        "1.0.0"
    );
    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_ACTIVE_FILE)).unwrap().trim(),
        "2.0.0"
    );
}

#[test]
fn migration_write_interruptions_preserve_a_launchable_route_and_only_select_complete_versions() {
    let checkpoints = [
        LayoutCheckpoint::BeforeLegacySnapshot,
        LayoutCheckpoint::AfterLegacySnapshot,
        LayoutCheckpoint::BeforeVersionPromotion,
        LayoutCheckpoint::AfterVersionPromotion,
        LayoutCheckpoint::BeforePreviousSelectionWrite,
        LayoutCheckpoint::AfterPreviousSelectionFlush,
        LayoutCheckpoint::AfterPreviousSelectionCommit,
        LayoutCheckpoint::BeforeActiveSelectionWrite,
        LayoutCheckpoint::AfterActiveSelectionFlush,
        LayoutCheckpoint::AfterActiveSelectionCommit,
        LayoutCheckpoint::BeforeLauncherReplacement,
        LayoutCheckpoint::AfterLauncherReplacement,
        LayoutCheckpoint::BeforeLauncherReceiptWrite,
        LayoutCheckpoint::AfterLauncherReceiptFlush,
        LayoutCheckpoint::AfterLauncherReceiptCommit,
    ];

    for checkpoint in checkpoints {
        let temp = tempdir().unwrap();
        let root = temp.path();
        write_app_tree(&root.join("current"), "1.0.0", b"legacy application v1", b"legacy data");
        let target_source = root.join("update-source");
        write_app_tree(&target_source, "2.0.0", b"application v2", b"data v2");
        let bundle_path = write_launcher_bundle(root);
        let bundle = load_bundle_from_file(&bundle_path).unwrap();
        let mut reached = false;
        let mut observer = |point| {
            if point == checkpoint {
                reached = true;
                Err(anyhow!("injected interruption at {point:?}"))
            } else {
                Ok(())
            }
        };

        let result = activate_update_with_observer(
            root,
            &target_source,
            &app_manifest("1.0.0"),
            &app_manifest("2.0.0"),
            &bundle,
            &mut observer,
        );
        drop(observer);

        assert!(reached, "checkpoint {checkpoint:?} was not exercised");
        assert!(result.is_err(), "injected interruption at {checkpoint:?} must surface");
        let launch_path = root.join("current/App.exe");
        assert!(launch_path.is_file(), "legacy or stable launcher route lost at {checkpoint:?}");
        let bytes = fs::read(&launch_path).unwrap();
        assert!(
            bytes == b"legacy application v1" || bytes == LAUNCHER_BYTES,
            "unexpected launch target contents at {checkpoint:?}"
        );

        if let Some(selected) = resolve_active_version(root).unwrap() {
            assert_eq!(
                selected,
                version_directory(root, "1.0.0"),
                "migration must not select target v2 at {checkpoint:?}"
            );
            assert_eq!(fs::read(selected.join("App.exe")).unwrap(), b"legacy application v1");
        }
        assert!(
            !version_directory(root, "2.0.0").exists(),
            "interrupted migration selected or promoted target v2 at {checkpoint:?}"
        );
        assert_eq!(
            has_verified_launcher(root),
            checkpoint == LayoutCheckpoint::AfterLauncherReceiptCommit,
            "launcher receipt state at {checkpoint:?}"
        );
    }
}

#[test]
fn activation_record_interruptions_keep_old_or_new_complete_selection_and_stable_launcher() {
    let checkpoints = [
        LayoutCheckpoint::BeforePreviousSelectionWrite,
        LayoutCheckpoint::AfterPreviousSelectionFlush,
        LayoutCheckpoint::AfterPreviousSelectionCommit,
        LayoutCheckpoint::BeforeActiveSelectionWrite,
        LayoutCheckpoint::AfterActiveSelectionFlush,
        LayoutCheckpoint::AfterActiveSelectionCommit,
    ];

    for checkpoint in checkpoints {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let bundle_path = write_launcher_bundle(root);
        initialize_fixture_layout(root, &bundle_path);
        let stable_path = root.join("current/App.exe");
        let target_source = root.join("update-source");
        write_app_tree(&target_source, "2.0.0", b"application v2", b"data v2");
        let bundle = load_bundle_from_file(&bundle_path).unwrap();
        let mut reached = false;
        let mut observer = |point| {
            if point == checkpoint {
                reached = true;
                Err(anyhow!("injected interruption at {point:?}"))
            } else {
                Ok(())
            }
        };

        let result = activate_update_with_observer(
            root,
            &target_source,
            &app_manifest("1.0.0"),
            &app_manifest("2.0.0"),
            &bundle,
            &mut observer,
        );
        drop(observer);

        assert!(reached, "checkpoint {checkpoint:?} was not exercised");
        assert!(result.is_err(), "injected interruption at {checkpoint:?} must surface");
        let expected = if checkpoint == LayoutCheckpoint::AfterActiveSelectionCommit {
            ("2.0.0", b"application v2".as_slice())
        } else {
            ("1.0.0", b"application v1".as_slice())
        };
        assert_selected_payload(root, expected.0, expected.1);
        assert_eq!(stable_launcher_path(root, "Fallback.exe"), stable_path);
        assert_eq!(fs::read(&stable_path).unwrap(), LAUNCHER_BYTES);
        assert!(has_verified_launcher(root));
        assert_eq!(
            fs::read_to_string(root.join("current").join(VERSIONED_PREVIOUS_FILE)).unwrap().trim(),
            "1.0.0"
        );
    }
}

#[test]
fn interrupted_target_promotion_retains_old_selection_and_a_verified_launcher() {
    for checkpoint in [LayoutCheckpoint::BeforeVersionPromotion, LayoutCheckpoint::AfterVersionPromotion] {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let bundle_path = write_launcher_bundle(root);
        initialize_fixture_layout(root, &bundle_path);
        let target_source = root.join("update-source");
        write_app_tree(&target_source, "2.0.0", b"application v2", b"data v2");
        let bundle = load_bundle_from_file(&bundle_path).unwrap();
        let mut reached = false;
        let mut observer = |point| {
            if point == checkpoint {
                reached = true;
                Err(anyhow!("injected interruption at {point:?}"))
            } else {
                Ok(())
            }
        };

        let result = activate_update_with_observer(
            root,
            &target_source,
            &app_manifest("1.0.0"),
            &app_manifest("2.0.0"),
            &bundle,
            &mut observer,
        );
        drop(observer);

        assert!(reached, "checkpoint {checkpoint:?} was not exercised");
        assert!(result.is_err());
        assert_selected_payload(root, "1.0.0", b"application v1");
        assert_eq!(fs::read(root.join("current/App.exe")).unwrap(), LAUNCHER_BYTES);
        assert!(has_verified_launcher(root));
        let target_dir = version_directory(root, "2.0.0");
        assert_eq!(
            target_dir.exists(),
            checkpoint == LayoutCheckpoint::AfterVersionPromotion,
            "only a fully promoted target directory may remain"
        );
        if target_dir.exists() {
            assert_eq!(fs::read(target_dir.join("App.exe")).unwrap(), b"application v2");
            assert!(fs::read_to_string(target_dir.join("sq.version"))
                .unwrap()
                .contains("<version>2.0.0</version>"));
        }
    }
}
