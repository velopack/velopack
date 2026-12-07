#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::Builder;
use velopack_bins::commands::prepared_stage::prepare_package;
use walkdir::WalkDir;
use zip::ZipArchive;

// This opt-in integration test requires an already-built Debug vpk.exe and native
// helpers. It never builds, installs, applies updates, or contacts an update feed.
#[test]
#[ignore = "requires prebuilt Debug vpk and native Windows helpers"]
fn real_windows_package_can_be_prepared_without_touching_current() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vpk = repo.join("build/Debug/net8.0/vpk.exe");
    let test_app = repo.join("target/debug/testapp.exe");
    let update = repo.join("target/debug/update.exe");
    assert!(vpk.is_file(), "prebuilt vpk not found: {}", vpk.display());
    assert!(test_app.is_file(), "prebuilt testapp not found: {}", test_app.display());
    assert!(update.is_file(), "prebuilt update not found: {}", update.display());

    let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let root = Builder::new().prefix("velopack-real-pack-prepare-").tempdir_in(base).unwrap();
    let pack_dir = root.path().join("input");
    let releases = root.path().join("releases");
    let private_temp = root.path().join("vpk-temp");
    let current = root.path().join("current");
    fs::create_dir(&pack_dir).unwrap();
    fs::create_dir(&releases).unwrap();
    fs::create_dir(&private_temp).unwrap();
    fs::create_dir(&current).unwrap();
    fs::copy(test_app, pack_dir.join("testapp.exe")).unwrap();
    fs::create_dir(pack_dir.join("data")).unwrap();
    fs::write(pack_dir.join("data/payload.bin"), b"\0real package payload\xff").unwrap();
    fs::write(current.join("app.bin"), b"old current application").unwrap();

    let mut command = Command::new(vpk);
    command
        .current_dir(root.path())
        .env("VELOPACK_TEMP", &private_temp)
        .args(["pack", "--packId", "RealPrepareRegression", "--packVersion", "2.0.0", "--packDir"])
        .arg(&pack_dir)
        .args(["--runtime", "win-x64", "--mainExe", "testapp.exe", "--outputDir"])
        .arg(&releases)
        .args(["--noInst", "--noStub", "--skipVeloAppCheck", "--skip-updates", "--legacyConsole"]);
    // Do not allow machine-specific VPK configuration to add signing or other work.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_ascii_uppercase().starts_with("VPK_") {
            command.env_remove(name);
        }
    }
    let output = command.output().expect("launch prebuilt vpk");
    assert!(
        output.status.success(),
        "vpk failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let package = releases.join("RealPrepareRegression-2.0.0-full.nupkg");
    assert!(package.is_file(), "vpk did not produce the full package");
    let stage = root.path().join("stage");
    let evidence = prepare_package(&package, &stage).expect("prepare real generated package");
    let package_hash: String = Sha256::digest(fs::read(&package).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(evidence.package_sha256, package_hash);
    assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"old current application");
    assert!(!stage.join("Squirrel.exe").exists());
    assert_eq!(fs::read(stage.join("data/payload.bin")).unwrap(), b"\0real package payload\xff");

    let mut archive = ZipArchive::new(File::open(package).unwrap()).unwrap();
    let mut expected_files = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        if entry.is_dir() {
            continue;
        }
        let Some(relative) = name.strip_prefix("lib/app/") else {
            continue;
        };
        if relative == "Squirrel.exe" || relative.ends_with("_ExecutionStub.exe") {
            continue;
        }
        let mut expected = Vec::new();
        entry.read_to_end(&mut expected).unwrap();
        assert_eq!(fs::read(stage.join(relative)).unwrap(), expected, "staged file {name}");
        expected_files += 1;
    }
    assert_eq!(evidence.extracted_files, expected_files);
    assert_eq!(
        WalkDir::new(&stage)
            .into_iter()
            .map(Result::unwrap)
            .filter(|e| e.file_type().is_file())
            .count(),
        expected_files
    );
}
