#![cfg(windows)]

use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::symlink_file,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};
use velopack_bins::commands::prepared_stage::{prepare_verified_package, select_prepared_package, verify_prepared_package, PreparedDecision};
use zip::{write::SimpleFileOptions, ZipWriter};

fn root() -> TempDir {
    let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    Builder::new().prefix("velopack-prepared-verify-test-").tempdir_in(base).unwrap()
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn package(path: &Path, version: &str, content: &[u8]) -> String {
    let version = format!("<version>{version}</version>");
    let entries = [("lib/app/sq.version", version.as_bytes()), ("lib/app/data/content.bin", content)];
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    let mut records = Vec::new();
    for (name, bytes) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
        records.push(json!({ "path": name, "sha256": hash(bytes) }));
    }
    zip.start_file("FixtureApp.nuspec", SimpleFileOptions::default()).unwrap();
    zip.write_all(format!("<package><metadata><id>FixtureApp</id>{version}<mainExe>App.exe</mainExe></metadata></package>").as_bytes())
        .unwrap();
    zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
    zip.write_all(json!({ "version": 1, "files": records }).to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    hash(&fs::read(path).unwrap())
}

fn prepared(root: &Path) -> (PathBuf, PathBuf, String) {
    let archive = root.join("update.nupkg");
    let digest = package(&archive, "2.0.0", b"new payload");
    let stage = root.join("stage");
    prepare_verified_package(&archive, &stage, &digest).unwrap();
    (archive, stage, digest)
}

#[test]
fn wrong_authenticated_digest_is_rejected_before_stage_creation() {
    let root = root();
    let archive = root.path().join("update.nupkg");
    let actual_digest = package(&archive, "2.0.0", b"new payload");
    let stage = root.path().join("stage");
    let wrong_digest = if actual_digest == "0".repeat(64) {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    assert!(prepare_verified_package(&archive, &stage, &wrong_digest).is_err());
    assert!(!stage.exists());
    assert_eq!(hash(&fs::read(archive).unwrap()), actual_digest);
}

#[test]
fn authentic_stage_verifies_and_guard_prevents_package_replacement() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());

    let guard = verify_prepared_package(&archive, &stage, &digest).unwrap();

    assert!(OpenOptions::new().write(true).open(&archive).is_err());
    assert_eq!(fs::read(stage.join("data/content.bin")).unwrap(), b"new payload");
    drop(guard);
    assert!(OpenOptions::new().write(true).open(&archive).is_ok());
}

#[test]
fn altered_package_is_rejected_without_deleting_the_stage() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());
    OpenOptions::new().append(true).open(&archive).unwrap().write_all(b"tamper").unwrap();

    assert!(verify_prepared_package(&archive, &stage, &digest).is_err());

    assert_eq!(fs::read(stage.join("data/content.bin")).unwrap(), b"new payload");
}

#[test]
fn modified_missing_or_extra_stage_entries_are_rejected_without_cleanup() {
    for case in ["modified", "missing", "extra-file", "extra-directory"] {
        let root = root();
        let (archive, stage, digest) = prepared(root.path());
        let current = root.path().join("current");
        fs::create_dir(&current).unwrap();
        fs::write(current.join("app.bin"), b"running version").unwrap();
        match case {
            "modified" => fs::write(stage.join("data/content.bin"), b"tampered").unwrap(),
            "missing" => fs::remove_file(stage.join("data/content.bin")).unwrap(),
            "extra-file" => fs::write(stage.join("extra.bin"), b"extra").unwrap(),
            "extra-directory" => fs::create_dir(stage.join("extra")).unwrap(),
            _ => unreachable!(),
        }

        assert!(verify_prepared_package(&archive, &stage, &digest).is_err(), "{case}");

        assert!(stage.exists(), "{case}");
        assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"running version", "{case}");
    }
}

#[test]
fn stage_for_previous_release_is_not_accepted_for_new_package() {
    let root = root();
    let old_archive = root.path().join("old.nupkg");
    let new_archive = root.path().join("new.nupkg");
    let old_digest = package(&old_archive, "2.0.0", b"old payload");
    let new_digest = package(&new_archive, "3.0.0", b"new payload");
    let old_stage = root.path().join("old-stage");
    let new_stage = root.path().join("new-stage");
    prepare_verified_package(&old_archive, &old_stage, &old_digest).unwrap();
    prepare_verified_package(&new_archive, &new_stage, &new_digest).unwrap();

    assert!(verify_prepared_package(&new_archive, &old_stage, &new_digest).is_err());
    assert!(verify_prepared_package(&new_archive, &new_stage, &new_digest).is_ok());
    assert_eq!(fs::read(old_stage.join("data/content.bin")).unwrap(), b"old payload");
    assert_eq!(fs::read(new_stage.join("data/content.bin")).unwrap(), b"new payload");
}

#[test]
fn staged_hard_link_to_another_file_is_rejected_without_touching_either() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());
    let staged_file = stage.join("data/content.bin");
    let other_link = root.path().join("other-link.bin");
    fs::hard_link(&staged_file, &other_link).unwrap();

    assert!(verify_prepared_package(&archive, &stage, &digest).is_err());
    assert_eq!(fs::read(&staged_file).unwrap(), b"new payload");
    assert_eq!(fs::read(&other_link).unwrap(), b"new payload");
}

#[test]
#[ignore = "requires unprivileged symlink creation or the Windows symlink privilege"]
fn staged_symlink_is_rejected_without_touching_its_target() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());
    let target = root.path().join("outside.bin");
    fs::write(&target, b"outside canary").unwrap();
    let staged_file = stage.join("data/content.bin");
    fs::remove_file(&staged_file).unwrap();
    symlink_file(&target, &staged_file).unwrap();

    assert!(verify_prepared_package(&archive, &stage, &digest).is_err());
    assert_eq!(fs::read(target).unwrap(), b"outside canary");
    assert!(fs::symlink_metadata(staged_file).unwrap().file_type().is_symlink());
}

#[test]
fn selection_accepts_a_verified_stage_and_pins_the_package() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());

    match select_prepared_package(&archive, &stage, &digest).unwrap() {
        PreparedDecision::Ready(package) => {
            assert!(OpenOptions::new().write(true).open(&archive).is_err());
            assert_eq!(fs::read(stage.join("data/content.bin")).unwrap(), b"new payload");
            drop(package);
        }
        PreparedDecision::LegacyFallback { reason, .. } => panic!("unexpected fallback: {reason}"),
    }

    assert!(OpenOptions::new().write(true).open(&archive).is_ok());
}

#[test]
fn selection_falls_back_for_missing_partial_modified_extra_and_stale_stages() {
    for case in ["missing", "partial", "modified", "extra", "stale"] {
        let root = root();
        let (archive, stage, digest) = prepared(root.path());
        let current = root.path().join("current");
        fs::create_dir(&current).unwrap();
        fs::write(current.join("app.bin"), b"running version").unwrap();

        match case {
            "missing" => fs::remove_dir_all(&stage).unwrap(),
            "partial" => fs::remove_file(stage.join("data/content.bin")).unwrap(),
            "modified" => fs::write(stage.join("data/content.bin"), b"tampered").unwrap(),
            "extra" => fs::write(stage.join("extra.bin"), b"extra").unwrap(),
            "stale" => {
                fs::remove_dir_all(&stage).unwrap();
                let old_archive = root.path().join("old.nupkg");
                let old_digest = package(&old_archive, "1.0.0", b"old payload");
                prepare_verified_package(&old_archive, &stage, &old_digest).unwrap();
            }
            _ => unreachable!(),
        }

        match select_prepared_package(&archive, &stage, &digest).unwrap() {
            PreparedDecision::LegacyFallback { reason, package } => {
                assert!(!reason.is_empty(), "{case}");
                assert!(OpenOptions::new().write(true).open(&archive).is_err(), "{case}");
                drop(package);
            }
            PreparedDecision::Ready(_) => panic!("{case}: unsafe stage selected"),
        }

        assert!(OpenOptions::new().write(true).open(&archive).is_ok(), "{case}");
        assert_eq!(stage.exists(), case != "missing", "{case}");
        assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"running version", "{case}");
        match case {
            "partial" => assert!(!stage.join("data/content.bin").exists()),
            "modified" => assert_eq!(fs::read(stage.join("data/content.bin")).unwrap(), b"tampered"),
            "extra" => assert_eq!(fs::read(stage.join("extra.bin")).unwrap(), b"extra"),
            "stale" => assert_eq!(fs::read(stage.join("data/content.bin")).unwrap(), b"old payload"),
            "missing" => {}
            _ => unreachable!(),
        }
    }
}

#[test]
fn selection_rejects_an_unauthenticated_or_tampered_package_instead_of_falling_back() {
    let root = root();
    let (archive, stage, digest) = prepared(root.path());
    let wrong_digest = if digest == "0".repeat(64) {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    assert!(select_prepared_package(&archive, &stage, &wrong_digest).is_err());
    fs::remove_dir_all(&stage).unwrap();
    assert!(select_prepared_package(&archive, &stage, &wrong_digest).is_err());
    OpenOptions::new().append(true).open(&archive).unwrap().write_all(b"tamper").unwrap();
    assert!(select_prepared_package(&archive, &stage, &digest).is_err());
    assert!(!stage.exists());
}

#[test]
fn selected_package_handle_stays_pinned_and_can_be_read_without_reopening_the_path() {
    for case in ["ready", "fallback"] {
        let root = root();
        let (archive, stage, digest) = prepared(root.path());
        if case == "fallback" {
            fs::remove_dir_all(&stage).unwrap();
        }
        let decision = select_prepared_package(&archive, &stage, &digest).unwrap();
        let mut file = match decision {
            PreparedDecision::Ready(package) if case == "ready" => package.into_file(),
            PreparedDecision::LegacyFallback { package, .. } if case == "fallback" => package.into_file(),
            _ => panic!("{case}: wrong selection"),
        };
        let renamed = root.path().join("replacement.nupkg");
        assert!(OpenOptions::new().write(true).open(&archive).is_err(), "{case}");
        assert!(fs::rename(&archive, &renamed).is_err(), "{case}");

        file.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(hash(&bytes), digest, "{case}");
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut version = String::new();
        zip.by_name("lib/app/sq.version").unwrap().read_to_string(&mut version).unwrap();
        assert_eq!(version, "<version>2.0.0</version>", "{case}");
        assert!(fs::rename(&archive, &renamed).is_err(), "{case}");
        drop(zip);
        fs::rename(&archive, &renamed).unwrap();
    }
}

#[test]
fn selected_handle_can_load_and_copy_the_authenticated_bundle_without_reopening() {
    for case in ["ready", "fallback"] {
        let root = root();
        let (archive, stage, digest) = prepared(root.path());
        if case == "fallback" {
            fs::remove_dir_all(&stage).unwrap();
        }
        let decision = select_prepared_package(&archive, &stage, &digest).unwrap();
        let file = match decision {
            PreparedDecision::Ready(package) if case == "ready" => package.into_file(),
            PreparedDecision::LegacyFallback { package, .. } if case == "fallback" => package.into_file(),
            _ => panic!("{case}: wrong selection"),
        };
        let mut bundle = velopack::bundle::load_bundle_from_file_handle(file).unwrap();
        let renamed = root.path().join("replacement.nupkg");
        assert!(fs::rename(&archive, &renamed).is_err(), "{case}");
        assert!(OpenOptions::new().write(true).open(&archive).is_err(), "{case}");

        let manifest = bundle.read_manifest().unwrap();
        assert_eq!(manifest.id, "FixtureApp", "{case}");
        assert_eq!(manifest.version.to_string(), "2.0.0", "{case}");
        assert_eq!(manifest.main_exe, "App.exe", "{case}");
        let copy = root.path().join("copied.nupkg");
        bundle.copy_bundle_to_file(&copy).unwrap();
        assert_eq!(hash(&fs::read(&copy).unwrap()), digest, "{case}");

        let payload = root.path().join("extracted.bin");
        let index = bundle.find_zip_file(|name| name == "lib/app/data/content.bin").unwrap();
        bundle.extract_zip_idx_to_path(index, &payload).unwrap();
        assert_eq!(fs::read(payload).unwrap(), b"new payload", "{case}");
        assert!(fs::rename(&archive, &renamed).is_err(), "{case}");
        drop(bundle);
        fs::rename(&archive, &renamed).unwrap();
    }
}

#[test]
fn selection_falls_back_for_safe_legacy_unsupported_or_malformed_manifest_and_pins_package() {
    for case in [
        "missing-manifest",
        "unsupported-manifest",
        "malformed-json",
        "malformed-schema",
        "invalid-hash",
        "missing-record",
        "duplicate-record",
        "extra-record",
        "unsafe-record",
        "oversized-manifest",
    ] {
        let root = root();
        let archive = root.path().join("update.nupkg");
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("lib/app/sq.version", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"<version>2.0.0</version>").unwrap();
        if case != "missing-manifest" {
            zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
            let record = json!({"path": "lib/app/sq.version", "sha256": hash(b"<version>2.0.0</version>")});
            let manifest = match case {
                "unsupported-manifest" => json!({"version":999,"files":[]}).to_string(),
                "malformed-json" => "{not json".to_owned(),
                "malformed-schema" => json!({"version":1,"files":"not-an-array"}).to_string(),
                "invalid-hash" => json!({"version":1,"files":[{"path":"lib/app/sq.version","sha256":"invalid"}]}).to_string(),
                "missing-record" => json!({"version":1,"files":[]}).to_string(),
                "duplicate-record" => json!({"version":1,"files":[record.clone(),record]}).to_string(),
                "extra-record" => json!({"version":1,"files":[record,{"path":"lib/app/missing.bin","sha256":"0".repeat(64)}]}).to_string(),
                "unsafe-record" => json!({"version":1,"files":[{"path":"../escape","sha256":"0".repeat(64)}]}).to_string(),
                "oversized-manifest" => json!({"version":1,"files":[record]}).to_string(),
                _ => unreachable!(),
            };
            zip.write_all(manifest.as_bytes()).unwrap();
            if case == "oversized-manifest" {
                // A valid JSON manifest padded beyond the current 16 MiB limit.
                for _ in 0..257 {
                    zip.write_all(&[b' '; 64 * 1024]).unwrap();
                }
            }
        }
        zip.finish().unwrap();
        let digest = hash(&fs::read(&archive).unwrap());
        let current = root.path().join("current");
        write_canary(&current);
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("sq.version"), b"<version>2.0.0</version>").unwrap();

        match select_prepared_package(&archive, &stage, &digest).unwrap() {
            PreparedDecision::LegacyFallback { reason, package } => {
                assert!(!reason.is_empty(), "{case}");
                assert!(OpenOptions::new().write(true).open(&archive).is_err(), "{case}");
                drop(package);
            }
            PreparedDecision::Ready(_) => panic!("{case}: invalid manifest selected for prepared activation"),
        }

        assert!(OpenOptions::new().write(true).open(&archive).is_ok(), "{case}");
        assert_eq!(fs::read(stage.join("sq.version")).unwrap(), b"<version>2.0.0</version>", "{case}");
        assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"running version", "{case}");
        let wrong_digest = if digest == "0".repeat(64) {
            "1".repeat(64)
        } else {
            "0".repeat(64)
        };
        assert!(select_prepared_package(&archive, &stage, &wrong_digest).is_err(), "{case}");
    }
}

fn write_canary(current: &Path) {
    fs::create_dir(current).unwrap();
    fs::write(current.join("app.bin"), b"running version").unwrap();
}

#[test]
fn selection_rejects_invalid_zip_or_unsafe_paths_instead_of_falling_back() {
    for case in [
        "invalid-zip",
        "unsafe-legacy",
        "unsafe-unsupported",
        "unsafe-malformed",
        "duplicate-archive",
    ] {
        let root = root();
        let archive = root.path().join("update.nupkg");
        if case == "invalid-zip" {
            fs::write(&archive, b"not a zip file").unwrap();
        } else {
            let mut zip = ZipWriter::new(File::create(&archive).unwrap());
            zip.start_file("lib/app/sq.version", SimpleFileOptions::default()).unwrap();
            zip.write_all(b"<version>2.0.0</version>").unwrap();
            if case.starts_with("unsafe-") {
                zip.start_file("lib/app/../escape", SimpleFileOptions::default()).unwrap();
                zip.write_all(b"unsafe").unwrap();
            }
            if case == "duplicate-archive" {
                zip.start_file("lib/app/SQ.version", SimpleFileOptions::default()).unwrap();
                zip.write_all(b"duplicate on Windows").unwrap();
            }
            if case == "unsafe-malformed" {
                zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
                zip.write_all(b"{not json").unwrap();
            } else if case == "unsafe-unsupported" {
                zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
                zip.write_all(br#"{"version":999,"files":[]}"#).unwrap();
            }
            zip.finish().unwrap();
        }
        let digest = hash(&fs::read(&archive).unwrap());
        let stage = root.path().join("missing-stage");

        assert!(select_prepared_package(&archive, &stage, &digest).is_err(), "{case}");
        assert!(!stage.exists(), "{case}");
    }
}
