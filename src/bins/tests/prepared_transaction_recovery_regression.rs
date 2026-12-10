#![cfg(windows)]

// Real filesystem-only orchestration. Run ignored tests only on a qualified
// non-elevated local-NTFS runner with trusted ancestors. No app, updater, hook,
// shortcut, or registry operation is performed.
#[path = "support/private_root_acl.rs"]
#[allow(dead_code)]
mod private_root_acl;

use private_root_acl::{OtherPrincipalRight, PrivateRootFixture, Target};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use velopack::lockfile::LockFile;
use velopack_bins::commands::{
    prepared_transaction::begin,
    prepared_update::{prepare, recover, try_recover},
    private_root::PrivateRoot,
};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipWriter};

struct Fixture {
    tree: PrivateRootFixture,
    package: PathBuf,
    digest: String,
}

impl Fixture {
    fn new() -> Self {
        let tree = PrivateRootFixture::new();
        let root = tree.ancestor();
        fs::create_dir(root.join("packages")).unwrap();
        fs::create_dir(root.join("current")).unwrap();
        fs::write(
            root.join("current/sq.version"),
            "<package><metadata><id>FixtureApp</id><version>1.0.0</version><mainExe>App.exe</mainExe></metadata></package>",
        )
        .unwrap();
        fs::write(root.join("current/App.exe"), b"version 1 executable").unwrap();
        fs::write(root.join("current/app.bin"), b"version 1").unwrap();
        let package = root.join("packages/update-2.nupkg");
        let digest = write_package(&package, "2.0.0", b"version 2");
        drop(PrivateRoot::open(&root).unwrap_or_else(|error| panic!("INCONCLUSIVE: private fixture or external ancestor is ineligible: {error:#}")));
        Self { tree, package, digest }
    }

    fn root(&self) -> PathBuf {
        self.tree.ancestor()
    }

    fn stage(&self) -> PathBuf {
        self.root().join(".velopack-prepared")
    }

    fn previous(&self) -> PathBuf {
        self.root().join(".velopack-previous")
    }

    fn record(&self) -> PathBuf {
        self.root().join(".velopack-transaction")
    }

    fn receipt(&self) -> PathBuf {
        self.root().join(".velopack-prepared.receipt")
    }

    fn lock(&self) -> LockFile {
        LockFile::try_acquire_lock(self.root().join("packages/.velopack_lock")).expect("uncontended fixture lock")
    }

    fn begin_and_move_current(&self) {
        let _lock = self.lock();
        let private = PrivateRoot::open(&self.root()).expect("private fixture baseline");
        // begin records provenance; prepare authenticated the package and
        // stage before this call. begin itself does not authenticate either.
        begin(&private, &self.digest).unwrap();
        fs::rename(self.root().join("current"), self.previous()).unwrap();
    }

    fn simulate_first_rename(&self) {
        prepare(&self.root(), &self.package, &self.digest).unwrap();
        self.begin_and_move_current();
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        WalkDir::new(self.root())
            .follow_links(false)
            .into_iter()
            .map(Result::unwrap)
            .map(|entry| {
                let relative = entry.path().strip_prefix(self.root()).unwrap().to_path_buf();
                let bytes = entry.file_type().is_file().then(|| fs::read(entry.path()).unwrap());
                (relative, bytes)
            })
            .collect()
    }
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn write_package(path: &Path, version: &str, data: &[u8]) -> String {
    let manifest = format!("<package><metadata><id>FixtureApp</id><version>{version}</version><mainExe>App.exe</mainExe></metadata></package>");
    let entries: Vec<(&str, &[u8])> = vec![
        ("lib/app/sq.version", manifest.as_bytes()),
        ("lib/app/App.exe", b"new executable"),
        ("lib/app/data.bin", data),
        ("lib/app/Fixture_ExecutionStub.exe", b"stub"),
    ];
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    zip.start_file("FixtureApp.nuspec", SimpleFileOptions::default()).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    let mut records = Vec::new();
    for (name, bytes) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
        records.push(json!({"path": name, "sha256": hash(bytes)}));
    }
    zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
    zip.write_all(json!({"version": 1, "files": records}).to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    hash(&fs::read(path).unwrap())
}

fn edit_json(path: &Path, edit: impl FnOnce(&mut Value)) {
    let mut value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    edit(&mut value);
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn genuine_first_rename_recovers_old_tree_once_and_keeps_prepared_tree() {
    let fixture = Fixture::new();
    fixture.simulate_first_rename();

    assert!(recover(&fixture.root()).unwrap());
    assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    assert!(!fixture.previous().exists());
    let after_recovery = fixture.snapshot();
    assert!(!recover(&fixture.root()).unwrap());
    assert_eq!(fixture.snapshot(), after_recovery);
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn missing_corrupt_or_mismatched_evidence_never_restores_the_backup() {
    for case in [
        "missing-record",
        "corrupt-record",
        "mismatched-record",
        "missing-receipt",
        "corrupt-receipt",
        "mismatched-receipt",
        "receipt-escape",
        "missing-package",
        "altered-package",
        "missing-stage",
        "altered-stage",
        "replaced-stage",
    ] {
        let fixture = Fixture::new();
        fixture.simulate_first_rename();
        match case {
            "missing-record" => fs::remove_file(fixture.record()).unwrap(),
            "corrupt-record" => fs::write(fixture.record(), b"{").unwrap(),
            "mismatched-record" => edit_json(&fixture.record(), |record| {
                let index = record["current"]["file_index"].as_u64().unwrap();
                record["current"]["file_index"] = json!(index ^ 1);
            }),
            "missing-receipt" => fs::remove_file(fixture.receipt()).unwrap(),
            "corrupt-receipt" => fs::write(fixture.receipt(), b"{").unwrap(),
            "mismatched-receipt" => edit_json(&fixture.receipt(), |receipt| {
                receipt["sha256"] = json!("0".repeat(64));
            }),
            "receipt-escape" => edit_json(&fixture.receipt(), |receipt| {
                receipt["package"] = json!("../outside.nupkg");
            }),
            "missing-package" => fs::remove_file(&fixture.package).unwrap(),
            "altered-package" => fs::write(&fixture.package, b"tampered package").unwrap(),
            "missing-stage" => fs::remove_dir_all(fixture.stage()).unwrap(),
            "altered-stage" => fs::write(fixture.stage().join("data.bin"), b"tampered payload").unwrap(),
            "replaced-stage" => {
                fs::rename(fixture.stage(), fixture.root().join("retained-stage")).unwrap();
                fs::create_dir(fixture.stage()).unwrap();
                fs::write(fixture.stage().join("data.bin"), b"version 2").unwrap();
                fs::write(fixture.stage().join("sq.version"), b"<version>2.0.0</version>").unwrap();
            }
            _ => unreachable!(),
        }
        let before = fixture.snapshot();

        assert!(recover(&fixture.root()).is_err(), "{case}: recovery must fail closed");
        assert_eq!(fixture.snapshot(), before, "{case}: evidence or versions were changed");
        assert!(!fixture.root().join("current").exists(), "{case}");
        assert_eq!(fs::read(fixture.previous().join("app.bin")).unwrap(), b"version 1", "{case}");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn backup_with_untrusted_write_acl_is_not_restored_or_deleted() {
    let fixture = Fixture::new();
    fixture.simulate_first_rename();
    fixture.tree.grant_everyone(Target::Backup, OtherPrincipalRight::AddFile);
    let before = fixture.snapshot();

    assert!(recover(&fixture.root()).is_err());
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.root().join("current").exists());
    assert_eq!(fs::read(fixture.previous().join("app.bin")).unwrap(), b"version 1");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn held_package_lock_blocks_recovery_without_changing_either_tree() {
    let fixture = Fixture::new();
    fixture.simulate_first_rename();
    let before = fixture.snapshot();
    let lock = fixture.lock();

    assert!(try_recover(&fixture.root()).is_err());
    drop(lock);
    assert_eq!(fixture.snapshot(), before);
    assert!(try_recover(&fixture.root()).unwrap());
    assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn interrupted_later_legacy_swap_does_not_restore_stale_first_backup() {
    let fixture = Fixture::new();
    fixture.simulate_first_rename();
    fs::rename(fixture.stage(), fixture.root().join("current")).unwrap();
    let legacy_temp = fixture.root().join("packages/VelopackTemp");
    fs::create_dir(&legacy_temp).unwrap();
    let newer = legacy_temp.join("tmp_0123456789ABCDEF");
    fs::rename(fixture.root().join("current"), &newer).unwrap();
    let before = fixture.snapshot();

    assert!(recover(&fixture.root()).is_err());
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.root().join("current").exists());
    assert_eq!(fs::read(fixture.previous().join("app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(newer.join("data.bin")).unwrap(), b"version 2");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn next_preparation_quarantines_previous_and_recovers_the_newer_current() {
    let fixture = Fixture::new();
    fixture.simulate_first_rename();
    fs::rename(fixture.stage(), fixture.root().join("current")).unwrap();
    let next_package = fixture.root().join("packages/update-3.nupkg");
    let next_digest = write_package(&next_package, "3.0.0", b"version 3");

    prepare(&fixture.root(), &next_package, &next_digest).unwrap();
    assert!(!fixture.previous().exists());
    let quarantine: Vec<_> = fs::read_dir(fixture.root())
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".velopack-quarantine-"))
        .map(|entry| entry.path())
        .collect();
    assert_eq!(quarantine.len(), 1);
    assert_eq!(fs::read(quarantine[0].join("app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(fixture.root().join("current/data.bin")).unwrap(), b"version 2");
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 3");
    {
        let _lock = fixture.lock();
        let private = PrivateRoot::open(&fixture.root()).unwrap();
        begin(&private, &next_digest).unwrap();
        fs::rename(fixture.root().join("current"), fixture.previous()).unwrap();
    }

    assert!(recover(&fixture.root()).unwrap());
    assert_eq!(fs::read(fixture.root().join("current/data.bin")).unwrap(), b"version 2");
    assert_eq!(fs::read(quarantine[0].join("app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 3");
    assert!(!recover(&fixture.root()).unwrap());
}
