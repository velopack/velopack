#![cfg(windows)]

// Exercises the preparation-to-activation seam entirely inside a disposable
// filesystem root. The fixture package is digest-bound and verified; no updater
// or application process, OS shortcut, registry, or real installation is used.
use anyhow::Result;
use semver::Version;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
};
use tempfile::tempdir;
use velopack::{
    bundle::{load_bundle_from_file, Manifest},
    locator::{VERSIONED_ACTIVE_FILE, VERSIONED_PREVIOUS_FILE},
};
use velopack_bins::commands::{
    prepared_stage::verify_prepared_package,
    versioned_layout::{
        activate_prepared_version_with_observer, has_verified_launcher, initialize_install, prepare_versioned_update_with_observer,
        resolve_active_version, version_package_digest, LayoutCheckpoint,
    },
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
};
use zip::{write::SimpleFileOptions, ZipWriter};

const STABLE_LAUNCHER_BYTES: &[u8] = b"fixture execution stub";

fn app_manifest(version: &str) -> Manifest {
    Manifest {
        id: "PreparedVersionFixture".into(),
        version: Version::parse(version).unwrap(),
        main_exe: "App.exe".into(),
        ..Default::default()
    }
}

fn manifest_xml(version: &str) -> String {
    format!("<package><metadata><id>PreparedVersionFixture</id><version>{version}</version><mainExe>App.exe</mainExe></metadata></package>")
}

fn write_app_tree(directory: &Path, version: &str, executable: &[u8], payload: &[u8]) {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join("sq.version"), manifest_xml(version)).unwrap();
    fs::write(directory.join("App.exe"), executable).unwrap();
    fs::create_dir_all(directory.join("data")).unwrap();
    fs::write(directory.join("data/content.bin"), payload).unwrap();
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_verified_package(root: &Path, version: &str, executable: &[u8], payload: &[u8]) -> (PathBuf, String) {
    let package_path = root.join("update-2.nupkg");
    let entries = vec![
        ("lib/app/sq.version", manifest_xml(version).into_bytes()),
        ("lib/app/App.exe", executable.to_vec()),
        ("lib/app/data/content.bin", payload.to_vec()),
    ];
    let records = entries
        .iter()
        .map(|(name, contents)| json!({ "path": name, "sha256": hash(contents) }))
        .collect::<Vec<_>>();

    let mut archive = ZipWriter::new(File::create(&package_path).unwrap());
    archive.start_file("Fixture.nuspec", SimpleFileOptions::default()).unwrap();
    archive.write_all(b"<package/>").unwrap();
    for (name, contents) in &entries {
        archive.start_file(*name, SimpleFileOptions::default()).unwrap();
        archive.write_all(contents).unwrap();
    }
    archive.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
    archive
        .write_all(json!({ "version": 1, "files": records }).to_string().as_bytes())
        .unwrap();
    archive.finish().unwrap();

    let digest = hash(&fs::read(&package_path).unwrap());
    (package_path, digest)
}

fn write_launcher_bundle(root: &Path) -> PathBuf {
    let path = root.join("launcher.nupkg");
    let mut archive = ZipWriter::new(File::create(&path).unwrap());
    archive
        .start_file("lib/app/Fixture_ExecutionStub.exe", SimpleFileOptions::default())
        .unwrap();
    archive.write_all(STABLE_LAUNCHER_BYTES).unwrap();
    archive.finish().unwrap();
    path
}

fn version_directory(root: &Path, version: &str) -> PathBuf {
    root.join("current/versions").join(version)
}

fn file_identity(path: &Path) -> (u32, u64) {
    let file = File::open(path).unwrap();
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information).unwrap() };
    let index = (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    (information.dwVolumeSerialNumber, index)
}

#[test]
fn background_preparation_materializes_version_without_selecting_it_and_activation_does_not_recopy_payload() {
    let temp = tempdir().unwrap();
    let root = temp.path();

    // Seed a completed, selected v1 and a stable launcher in the private fixture.
    let v1_source = root.join("v1-source");
    write_app_tree(&v1_source, "1.0.0", b"application v1", b"payload v1");
    let launcher_bundle = write_launcher_bundle(root);
    let launcher_bundle = load_bundle_from_file(launcher_bundle).unwrap();
    assert!(initialize_install(root, &app_manifest("1.0.0"), &v1_source, &launcher_bundle).unwrap());
    assert!(has_verified_launcher(root));

    let v2_executable = b"application v2";
    let v2_payload: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
    let v2_source = root.join("v2-source");
    write_app_tree(&v2_source, "2.0.0", v2_executable, &v2_payload);
    let (package_path, package_sha256) = write_verified_package(root, "2.0.0", v2_executable, &v2_payload);
    let v2 = Version::parse("2.0.0").unwrap();
    let v2_dir = version_directory(root, "2.0.0");

    let mut verifier_calls = 0;
    let mut verifier = |staged_tree: &Path| -> Result<()> {
        verifier_calls += 1;
        let evidence = verify_prepared_package(&package_path, staged_tree, &package_sha256)?;
        drop(evidence);
        Ok(())
    };
    let mut preparation_events = Vec::new();
    let prepared_dir = prepare_versioned_update_with_observer(root, &v2_source, &package_sha256, &mut verifier, &mut |checkpoint| {
        preparation_events.push(checkpoint);
        Ok(())
    })
    .unwrap();
    drop(verifier);

    assert_eq!(verifier_calls, 1, "the materialized staging tree must be verified against the package");
    assert_eq!(prepared_dir, v2_dir);
    assert!(v2_dir.is_dir(), "background preparation must materialize the final version directory");
    assert_eq!(fs::read(v2_dir.join("App.exe")).unwrap(), v2_executable);
    assert_eq!(fs::read(v2_dir.join("data/content.bin")).unwrap(), v2_payload);
    assert_eq!(version_package_digest(root, &v2).unwrap().as_deref(), Some(package_sha256.as_str()));
    assert_eq!(
        preparation_events
            .iter()
            .copied()
            .filter(|point| *point == LayoutCheckpoint::BeforeVersionPromotion)
            .count(),
        1,
        "preparation promotes the completed target once"
    );
    assert_eq!(
        preparation_events
            .iter()
            .copied()
            .filter(|point| *point == LayoutCheckpoint::AfterVersionPromotion)
            .count(),
        1
    );

    let active_path = root.join("current").join(VERSIONED_ACTIVE_FILE);
    let previous_path = root.join("current").join(VERSIONED_PREVIOUS_FILE);
    assert_eq!(fs::read_to_string(&active_path).unwrap().trim(), "1.0.0");
    assert_eq!(fs::read_to_string(&previous_path).unwrap().trim(), "1.0.0");
    assert_eq!(resolve_active_version(root).unwrap().unwrap(), version_directory(root, "1.0.0"));
    assert_eq!(fs::read(version_directory(root, "1.0.0").join("App.exe")).unwrap(), b"application v1");

    // File IDs and bytes are a direct guard against copying the full prepared
    // payload to a replacement directory during restart/activation.
    let payload_paths = [v2_dir.join("App.exe"), v2_dir.join("sq.version"), v2_dir.join("data/content.bin")];
    let identities_before = payload_paths.iter().map(|path| file_identity(path)).collect::<Vec<_>>();
    let bytes_before = payload_paths.iter().map(|path| fs::read(path).unwrap()).collect::<Vec<_>>();
    let mut activation_events = Vec::new();
    let activated_dir = activate_prepared_version_with_observer(root, &v2, &package_sha256, &mut |checkpoint| {
        activation_events.push(checkpoint);
        Ok(())
    })
    .unwrap();

    assert_eq!(activated_dir, v2_dir);
    assert_eq!(fs::read_to_string(&active_path).unwrap().trim(), "2.0.0");
    assert_eq!(fs::read_to_string(&previous_path).unwrap().trim(), "1.0.0");
    assert_eq!(resolve_active_version(root).unwrap().unwrap(), v2_dir);
    assert_eq!(version_package_digest(root, &v2).unwrap().as_deref(), Some(package_sha256.as_str()));
    assert_eq!(
        activation_events
            .iter()
            .copied()
            .filter(|point| *point == LayoutCheckpoint::BeforeVersionPromotion)
            .count(),
        0,
        "activation must not promote or recopy an already materialized version"
    );
    assert_eq!(
        activation_events
            .iter()
            .copied()
            .filter(|point| *point == LayoutCheckpoint::AfterVersionPromotion)
            .count(),
        0
    );
    let total_promotions = preparation_events
        .iter()
        .chain(activation_events.iter())
        .filter(|point| **point == LayoutCheckpoint::BeforeVersionPromotion)
        .count();
    assert_eq!(total_promotions, 1, "activation must leave the preparation promotion count unchanged");
    assert_eq!(
        activation_events,
        [
            LayoutCheckpoint::BeforePreviousSelectionWrite,
            LayoutCheckpoint::AfterPreviousSelectionFlush,
            LayoutCheckpoint::AfterPreviousSelectionCommit,
            LayoutCheckpoint::BeforeActiveSelectionWrite,
            LayoutCheckpoint::AfterActiveSelectionFlush,
            LayoutCheckpoint::AfterActiveSelectionCommit,
        ]
    );
    assert_eq!(
        payload_paths.iter().map(|path| file_identity(path)).collect::<Vec<_>>(),
        identities_before,
        "payload file identities must survive activation unchanged"
    );
    assert_eq!(
        payload_paths.iter().map(|path| fs::read(path).unwrap()).collect::<Vec<_>>(),
        bytes_before,
        "payload contents must survive activation unchanged"
    );
}
