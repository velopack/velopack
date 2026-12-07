#![cfg(windows)]

use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};
use velopack_bins::commands::prepared_stage::prepare_package;
use zip::{write::SimpleFileOptions, ZipWriter};

fn root() -> TempDir {
    let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    Builder::new()
        .prefix("velopack-prepared-stage-test-")
        .tempdir_in(base)
        .expect("create isolated test root")
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn package(path: &Path, entries: &[(&str, &[u8])], version: u32, corrupt_hash: Option<&str>) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default();
    zip.start_file("Example.nuspec", options).unwrap();
    zip.write_all(b"<package/>").unwrap();

    let mut records = Vec::new();
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
        records.push(json!({
            "path": name,
            "sha256": if corrupt_hash == Some(*name) { "0".repeat(64) } else { hash(bytes) },
        }));
    }

    zip.start_file("velopack.payload.v1.json", options).unwrap();
    zip.write_all(json!({ "version": version, "files": records }).to_string().as_bytes())
        .unwrap();
    zip.finish().unwrap();
}

fn ordinary_entries() -> Vec<(&'static str, &'static [u8])> {
    vec![
        ("lib/app/sq.version", b"<version>2.0.0</version>"),
        ("lib/app/data/content.bin", b"new payload"),
        ("lib/app/Squirrel.exe", b"updater"),
        ("lib/app/App_ExecutionStub.exe", b"stub"),
    ]
}

#[test]
fn prepares_verified_payload_without_modifying_open_current_files() {
    let root = root();
    let current = root.path().join("current");
    fs::create_dir(&current).unwrap();
    let old = current.join("app.bin");
    fs::write(&old, b"old running app").unwrap();
    let open_current = OpenOptions::new().read(true).share_mode(1).open(&old).unwrap();
    let archive = root.path().join("update.nupkg");
    package(&archive, &ordinary_entries(), 1, None);
    let destination = root.path().join("stage");

    let evidence = prepare_package(&archive, &destination).unwrap();

    assert_eq!(evidence.package_sha256, hash(&fs::read(&archive).unwrap()));
    assert_eq!(evidence.extracted_files, 2);
    assert_eq!(fs::read(destination.join("sq.version")).unwrap(), b"<version>2.0.0</version>");
    assert_eq!(fs::read(destination.join("data/content.bin")).unwrap(), b"new payload");
    assert!(!destination.join("Squirrel.exe").exists());
    assert!(!destination.join("App_ExecutionStub.exe").exists());
    assert_eq!(fs::read(&old).unwrap(), b"old running app");
    drop(open_current);
}

#[test]
fn corrupt_payload_hash_is_rejected_and_partial_stage_is_removed() {
    let root = root();
    let current = root.path().join("current");
    fs::create_dir(&current).unwrap();
    fs::write(current.join("app.bin"), b"old version").unwrap();
    let archive = root.path().join("update.nupkg");
    package(&archive, &ordinary_entries(), 1, Some("lib/app/data/content.bin"));
    let destination = root.path().join("stage");

    assert!(prepare_package(&archive, &destination).is_err());

    assert!(!destination.exists());
    assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"old version");
    assert!(archive.exists());
}

#[test]
fn existing_destination_is_never_replaced_or_deleted() {
    let root = root();
    let archive = root.path().join("update.nupkg");
    package(&archive, &ordinary_entries(), 1, None);
    let destination = root.path().join("stage");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("owned.txt"), b"do not touch").unwrap();

    assert!(prepare_package(&archive, &destination).is_err());

    assert_eq!(fs::read(destination.join("owned.txt")).unwrap(), b"do not touch");
}

#[test]
fn old_manifestless_package_is_rejected_without_changing_current() {
    let root = root();
    let current = root.path().join("current");
    fs::create_dir(&current).unwrap();
    fs::write(current.join("app.bin"), b"old version").unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/AvaloniaCrossPlat-1.0.15-win-full.nupkg");
    let destination = root.path().join("stage");

    assert!(prepare_package(&fixture, &destination).is_err());

    assert!(!destination.exists());
    assert_eq!(fs::read(current.join("app.bin")).unwrap(), b"old version");
}

#[test]
fn unknown_manifest_version_is_rejected_without_creating_a_stage() {
    let root = root();
    let archive = root.path().join("update.nupkg");
    package(&archive, &ordinary_entries(), 2, None);
    let destination = root.path().join("stage");

    assert!(prepare_package(&archive, &destination).is_err());
    assert!(!destination.exists());
}

#[test]
fn unsafe_or_ambiguous_payload_paths_are_rejected_without_escape() {
    for (index, bad_names) in [
        vec!["lib/app/../outside.txt"],
        vec!["lib/app/CON.txt"],
        vec!["lib/app/link.__symlink"],
        vec!["lib/app/Foo.txt", "lib/app/foo.txt"],
    ]
    .into_iter()
    .enumerate()
    {
        let root = root();
        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside canary").unwrap();
        let archive = root.path().join(format!("update-{index}.nupkg"));
        let mut entries: Vec<(&str, &[u8])> = vec![("lib/app/sq.version", b"version")];
        entries.extend(bad_names.iter().map(|name| (*name, b"malicious" as &[u8])));
        package(&archive, &entries, 1, None);
        let destination = root.path().join("stage");

        assert!(prepare_package(&archive, &destination).is_err(), "case {index}");
        assert!(!destination.exists(), "case {index}");
        assert_eq!(fs::read(outside).unwrap(), b"outside canary", "case {index}");
    }
}
