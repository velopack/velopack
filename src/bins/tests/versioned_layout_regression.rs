#![cfg(windows)]

use anyhow::anyhow;
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::tempdir;
use velopack::locator::{VERSIONED_ACTIVE_FILE, VERSIONED_PREVIOUS_FILE};
use velopack_bins::commands::versioned_layout::{
    activate_version, activate_version_with_observer, resolve_active_version, snapshot_legacy_with_observer, LayoutCheckpoint,
};

fn write_legacy_tree(root: &Path, version: &str, payload: &str) {
    let current = root.join("current");
    fs::create_dir_all(&current).unwrap();
    fs::write(
        current.join("sq.version"),
        format!("<package><metadata><id>Fixture</id><version>{version}</version><mainExe>App.exe</mainExe></metadata></package>"),
    )
    .unwrap();
    fs::write(current.join("App.exe"), payload).unwrap();
}

fn snapshot(root: &Path, version: &str) -> PathBuf {
    snapshot_legacy_with_observer(root, &Version::parse(version).unwrap(), "App.exe", &mut |_| Ok(())).unwrap()
}

#[test]
fn corrupt_or_incomplete_active_selection_falls_back_to_complete_previous_version() {
    let root = tempdir().unwrap();
    let root = root.path();

    write_legacy_tree(root, "1.0.0", "old");
    snapshot(root, "1.0.0");
    activate_version(root, &Version::parse("1.0.0").unwrap()).unwrap();

    write_legacy_tree(root, "2.0.0", "new");
    snapshot(root, "2.0.0");
    activate_version(root, &Version::parse("2.0.0").unwrap()).unwrap();

    fs::write(
        root.join("current").join(VERSIONED_ACTIVE_FILE),
        "not-a-version
",
    )
    .unwrap();
    let selected = resolve_active_version(root).unwrap().unwrap();
    assert!(selected.ends_with("1.0.0"));

    fs::create_dir_all(root.join("current/versions/3.0.0")).unwrap();
    fs::write(
        root.join("current").join(VERSIONED_ACTIVE_FILE),
        "3.0.0
",
    )
    .unwrap();
    let selected = resolve_active_version(root).unwrap().unwrap();
    assert!(selected.ends_with("1.0.0"));
}

#[test]
fn locator_uses_version_payload_but_keeps_current_as_working_directory() {
    let root = tempdir().unwrap();
    let root = root.path();
    write_legacy_tree(root, "1.0.0", "payload");
    let version_dir = snapshot(root, "1.0.0");
    activate_version(root, &Version::parse("1.0.0").unwrap()).unwrap();
    fs::write(root.join("Update.exe"), "updater").unwrap();

    let config = velopack::locator::create_config_from_root_dir(root);
    let locator = velopack::locator::VelopackLocator::new(&config).unwrap();
    assert_eq!(locator.get_current_bin_dir(), version_dir);
    assert_eq!(locator.get_launch_working_dir(), root.join("current"));
}

#[test]
fn active_record_failure_before_commit_keeps_old_selection_and_recovery_route() {
    let root = tempdir().unwrap();
    let root = root.path();

    write_legacy_tree(root, "1.0.0", "old");
    snapshot(root, "1.0.0");
    activate_version(root, &Version::parse("1.0.0").unwrap()).unwrap();
    write_legacy_tree(root, "2.0.0", "new");
    snapshot(root, "2.0.0");

    let mut fail_before_active = |checkpoint| {
        if checkpoint == LayoutCheckpoint::BeforeActiveSelectionWrite {
            Err(anyhow!("simulated interruption"))
        } else {
            Ok(())
        }
    };
    assert!(activate_version_with_observer(root, &Version::parse("2.0.0").unwrap(), &mut fail_before_active).is_err());

    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_ACTIVE_FILE)).unwrap().trim(),
        "1.0.0"
    );
    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_PREVIOUS_FILE)).unwrap().trim(),
        "1.0.0"
    );
    assert!(resolve_active_version(root).unwrap().unwrap().ends_with("1.0.0"));
}

#[test]
fn interruption_after_active_record_commit_selects_only_the_complete_new_version() {
    let root = tempdir().unwrap();
    let root = root.path();

    write_legacy_tree(root, "1.0.0", "old");
    snapshot(root, "1.0.0");
    activate_version(root, &Version::parse("1.0.0").unwrap()).unwrap();
    write_legacy_tree(root, "2.0.0", "new");
    snapshot(root, "2.0.0");

    let mut fail_after_commit = |checkpoint| {
        if checkpoint == LayoutCheckpoint::AfterActiveSelectionCommit {
            Err(anyhow!("simulated interruption"))
        } else {
            Ok(())
        }
    };
    assert!(activate_version_with_observer(root, &Version::parse("2.0.0").unwrap(), &mut fail_after_commit).is_err());

    let selected = resolve_active_version(root).unwrap().unwrap();
    assert!(selected.ends_with("2.0.0"));
    assert_eq!(fs::read_to_string(selected.join("App.exe")).unwrap(), "new");
}

#[test]
fn prepared_version_is_materialized_before_activation_and_activation_does_not_promote_again() {
    let root = tempdir().unwrap();
    let root = root.path();

    write_legacy_tree(root, "1.0.0", "old");
    snapshot(root, "1.0.0");
    activate_version(root, &Version::parse("1.0.0").unwrap()).unwrap();

    let source = root.join("prepared-source");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("sq.version"),
        "<package><metadata><id>Fixture</id><version>2.0.0</version><mainExe>App.exe</mainExe></metadata></package>",
    )
    .unwrap();
    fs::write(source.join("App.exe"), "new").unwrap();
    let version = Version::parse("2.0.0").unwrap();
    let digest = "a".repeat(64);
    let mut verified_contents = Vec::new();
    let mut verify = |directory: &Path| {
        assert_eq!(fs::read_to_string(directory.join("App.exe")).unwrap(), "new");
        verified_contents.push(directory.to_path_buf());
        Ok(())
    };
    let mut preparation_checkpoints = Vec::new();
    let mut prepare_observer = |checkpoint| {
        preparation_checkpoints.push(checkpoint);
        Ok(())
    };

    let version_dir =
        velopack_bins::commands::versioned_layout::prepare_versioned_update_with_observer(root, &source, &digest, &mut verify, &mut prepare_observer)
            .unwrap();

    assert_eq!(verified_contents.len(), 1);
    assert_eq!(verified_contents[0].parent(), Some(version_dir.parent().unwrap()));
    assert!(verified_contents[0].file_name().unwrap().to_string_lossy().starts_with(".stage-"));
    assert_ne!(verified_contents[0], version_dir);
    assert_eq!(fs::read_to_string(version_dir.join("App.exe")).unwrap(), "new");
    assert_eq!(
        velopack_bins::commands::versioned_layout::version_package_digest(root, &version)
            .unwrap()
            .as_deref(),
        Some(digest.as_str())
    );
    assert_eq!(
        fs::read_to_string(root.join("current").join(VERSIONED_ACTIVE_FILE)).unwrap().trim(),
        "1.0.0"
    );
    assert!(resolve_active_version(root).unwrap().unwrap().ends_with("1.0.0"));
    assert_eq!(
        preparation_checkpoints
            .iter()
            .filter(|&&checkpoint| checkpoint == LayoutCheckpoint::BeforeVersionPromotion)
            .count(),
        1
    );

    let mut activation_checkpoints = Vec::new();
    let mut activate_observer = |checkpoint| {
        activation_checkpoints.push(checkpoint);
        Ok(())
    };
    velopack_bins::commands::versioned_layout::activate_prepared_version_with_observer(root, &version, &digest, &mut activate_observer).unwrap();

    assert!(resolve_active_version(root).unwrap().unwrap().ends_with("2.0.0"));
    assert!(!activation_checkpoints.contains(&LayoutCheckpoint::BeforeVersionPromotion));
    assert_eq!(fs::read_to_string(version_dir.join("App.exe")).unwrap(), "new");
}

#[test]
fn legacy_snapshot_is_verified_before_promotion_without_selecting_a_version() {
    let root = tempdir().unwrap();
    let root = root.path();
    write_legacy_tree(root, "1.0.0", "old");
    let manifest = velopack_bins::commands::versioned_layout::active_manifest(root).unwrap().unwrap();

    let mut verified_directories = Vec::new();
    let mut verify = |directory: &Path| {
        assert_eq!(fs::read_to_string(directory.join("App.exe")).unwrap(), "old");
        verified_directories.push(directory.to_path_buf());
        Ok(())
    };
    let mut checkpoints = Vec::new();
    let mut observer = |checkpoint| {
        checkpoints.push(checkpoint);
        Ok(())
    };
    let version_dir =
        velopack_bins::commands::versioned_layout::snapshot_legacy_verified_with_observer(root, &manifest, &mut verify, &mut observer).unwrap();

    assert_eq!(verified_directories.len(), 1);
    assert!(verified_directories[0].file_name().unwrap().to_string_lossy().starts_with(".stage-"));
    assert_eq!(fs::read_to_string(version_dir.join("App.exe")).unwrap(), "old");
    assert_eq!(fs::read_to_string(root.join("current/App.exe")).unwrap(), "old");
    assert!(!root.join("current").join(VERSIONED_ACTIVE_FILE).exists());
    assert!(!root.join("current").join(VERSIONED_PREVIOUS_FILE).exists());
    assert!(resolve_active_version(root).unwrap().is_none());
    assert_eq!(
        velopack_bins::commands::versioned_layout::active_manifest(root).unwrap().unwrap().version,
        Version::parse("1.0.0").unwrap()
    );
    assert_eq!(
        checkpoints
            .iter()
            .filter(|&&checkpoint| checkpoint == LayoutCheckpoint::BeforeVersionPromotion)
            .count(),
        1
    );
}

#[test]
fn unselected_prepared_version_does_not_shadow_a_legacy_current_tree() {
    let root = tempdir().unwrap();
    let root = root.path();
    write_legacy_tree(root, "1.0.0", "old");

    let source = root.join("prepared-source");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("sq.version"),
        "<package><metadata><id>Fixture</id><version>2.0.0</version><mainExe>App.exe</mainExe></metadata></package>",
    )
    .unwrap();
    fs::write(source.join("App.exe"), "new").unwrap();
    let mut verify = |_: &Path| Ok(());
    let mut observer = |_| Ok(());

    velopack_bins::commands::versioned_layout::prepare_versioned_update_with_observer(root, &source, &"b".repeat(64), &mut verify, &mut observer)
        .unwrap();

    assert!(resolve_active_version(root).unwrap().is_none());
    assert_eq!(
        velopack_bins::commands::versioned_layout::active_manifest(root).unwrap().unwrap().version,
        Version::parse("1.0.0").unwrap()
    );
    assert_eq!(fs::read_to_string(root.join("current/App.exe")).unwrap(), "old");
}
