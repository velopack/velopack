#![cfg(windows)]

// The tests use only unique temporary roots and in-process handles. Run the
// ignored cases on a qualified non-elevated local-NTFS runner with trusted
// ancestors. An ineligible baseline is INCONCLUSIVE.
#[path = "support/private_root_acl.rs"]
#[allow(dead_code)]
mod private_root_acl;

use private_root_acl::{OtherPrincipalRight, PrivateRootFixture, Target};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use velopack::lockfile::LockFile;
use velopack_bins::commands::{
    prepared_update::{cleanup_abandoned_workspaces, prepare, try_cleanup_abandoned_workspaces},
    private_root::PrivateRoot,
};
use zip::{write::SimpleFileOptions, ZipWriter};

struct Fixture {
    tree: PrivateRootFixture,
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
        fs::write(root.join("current/App.exe"), b"running executable").unwrap();
        fs::write(root.join("current/app.bin"), b"running version").unwrap();
        let gate =
            PrivateRoot::open(&root).unwrap_or_else(|error| panic!("INCONCLUSIVE: private root or external ancestor is ineligible: {error:#}"));
        gate.open_child_directory(&root.join("packages"))
            .unwrap_or_else(|error| panic!("INCONCLUSIVE: package directory is ineligible: {error:#}"));
        drop(gate);
        Self { tree }
    }

    fn root(&self) -> PathBuf {
        self.tree.ancestor()
    }

    fn directory(&self, name: &str) -> PathBuf {
        let dir = self.root().join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("canary"), b"workspace content").unwrap();
        dir
    }

    fn lock(&self) -> LockFile {
        LockFile::try_acquire_lock(self.root().join("packages/.velopack_lock")).expect("uncontended test lock")
    }

    fn cleanup(&self) {
        let _lock = self.lock();
        let gate = PrivateRoot::open(&self.root()).expect("private fixture baseline");
        cleanup_abandoned_workspaces(&gate).expect("cleanup of private test root");
    }

    fn assert_current_unchanged(&self) {
        assert_eq!(fs::read(self.root().join("current/app.bin")).unwrap(), b"running version");
    }
}

fn assert_canary(path: &Path) {
    assert_eq!(fs::read(path.join("canary")).unwrap(), b"workspace content");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn abandoned_private_preparation_and_patch_workspaces_are_removed() {
    let fixture = Fixture::new();
    let preparing = fixture.directory(".velopack-preparing-0123456789ABCDEF");
    let patching = fixture.directory(".velopack-patching-FEDCBA9876543210");

    fixture.cleanup();

    assert!(!preparing.exists());
    assert!(!patching.exists());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn next_preparation_collects_abandoned_workspaces_before_staging() {
    let fixture = Fixture::new();
    let abandoned = fixture.directory(".velopack-preparing-0123456789ABCDEF");
    let package = fixture.root().join("packages/full.nupkg");
    let app_manifest = "<package><metadata><id>FixtureApp</id><version>2.0.0</version><mainExe>App.exe</mainExe></metadata></package>";
    let entries: Vec<(&str, &[u8])> = vec![
        ("lib/app/sq.version", app_manifest.as_bytes()),
        ("lib/app/App.exe", b"new executable"),
        ("lib/app/data.bin", b"payload"),
        ("lib/app/Fixture_ExecutionStub.exe", b"stub"),
    ];
    let mut zip = ZipWriter::new(File::create(&package).unwrap());
    zip.start_file("FixtureApp.nuspec", SimpleFileOptions::default()).unwrap();
    zip.write_all(app_manifest.as_bytes()).unwrap();
    let mut records = Vec::new();
    for (name, bytes) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
        let payload_hash: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        records.push(json!({"path": name, "sha256": payload_hash}));
    }
    zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
    zip.write_all(json!({"version": 1, "files": records}).to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    let digest: String = Sha256::digest(fs::read(&package).unwrap()).iter().map(|b| format!("{b:02x}")).collect();

    prepare(&fixture.root(), &package, &digest).expect("next preparation");

    assert!(!abandoned.exists());
    assert_eq!(
        fs::read(fixture.root().join(".velopack-prepared/sq.version")).unwrap(),
        app_manifest.as_bytes()
    );
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn contended_package_lock_prevents_cleanup_until_released() {
    let fixture = Fixture::new();
    let abandoned = fixture.directory(".velopack-patching-0123456789ABCDEF");
    let lock = fixture.lock();

    assert!(try_cleanup_abandoned_workspaces(&fixture.root()).is_err());
    assert_canary(&abandoned);
    drop(lock);

    assert_eq!(try_cleanup_abandoned_workspaces(&fixture.root()).unwrap(), 1);
    assert!(!abandoned.exists());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn live_patch_lease_defers_cleanup_until_the_owner_releases_it() {
    let fixture = Fixture::new();
    let patching = fixture.directory(".velopack-patching-0123456789ABCDEF");
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(patching.join(".velopack-lease"))
        .unwrap();

    fixture.cleanup();
    assert_canary(&patching);
    drop(lease);
    fixture.cleanup();

    assert!(!patching.exists());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn cleanup_never_removes_unrelated_or_malformed_workspace_names() {
    let fixture = Fixture::new();
    let survivors: Vec<_> = [
        ".velopack-preparing-short",
        ".velopack-patching-0123456789ABCDE",
        ".velopack-patching-0123456789ABCDEF0",
        ".velopack-patching-0123456789ABCDE_",
        "unrelated",
        ".velopack-prepared",
        ".velopack-previous",
    ]
    .into_iter()
    .map(|name| fixture.directory(name))
    .collect();
    let abandoned = fixture.directory(".velopack-patching-ABCDEF0123456789");

    fixture.cleanup();

    assert!(!abandoned.exists());
    for path in &survivors {
        assert_canary(path);
    }
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn cleanup_never_deletes_an_ordinary_file_with_a_workspace_name() {
    let fixture = Fixture::new();
    let file = fixture.root().join(".velopack-preparing-0123456789ABCDEF");
    fs::write(&file, b"not a workspace directory").unwrap();
    let abandoned = fixture.directory(".velopack-patching-ABCDEF0123456789");

    fixture.cleanup();

    assert!(!abandoned.exists());
    assert_eq!(fs::read(file).unwrap(), b"not a workspace directory");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn cleanup_skips_an_untrusted_workspace_without_deleting_it() {
    let fixture = Fixture::new();
    let unsafe_dir = fixture.root().join(".velopack-preparing-0123456789ABCDEF");
    fixture.tree.grant_everyone(Target::Stage, OtherPrincipalRight::AddFile);
    fs::rename(fixture.tree.stage(), &unsafe_dir).unwrap();
    let safe_dir = fixture.directory(".velopack-patching-ABCDEF0123456789");

    fixture.cleanup();

    assert!(!safe_dir.exists());
    assert_eq!(fs::read(unsafe_dir.join("content.bin")).unwrap(), b"fixture content");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn cleanup_skips_a_workspace_junction_and_its_target() {
    let fixture = Fixture::new();
    let target = fixture.tree.root().join("outside-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("canary"), b"outside untouched").unwrap();
    let link = fixture.root().join(".velopack-patching-0123456789ABCDEF");
    private_root_acl::create_junction(&link, &target).expect("create isolated NTFS junction");

    fixture.cleanup();

    assert!(fs::symlink_metadata(&link).is_ok());
    assert_eq!(fs::read(target.join("canary")).unwrap(), b"outside untouched");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "also requires unprivileged symlink creation or Windows symlink privilege"]
fn cleanup_skips_a_workspace_symlink_and_its_target() {
    use std::os::windows::fs::symlink_dir;
    let fixture = Fixture::new();
    let target = fixture.tree.root().join("outside-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("canary"), b"outside untouched").unwrap();
    let link = fixture.root().join(".velopack-patching-0123456789ABCDEF");
    symlink_dir(&target, &link).expect("INCONCLUSIVE: Windows symlink privilege required");

    fixture.cleanup();

    assert!(fs::symlink_metadata(&link).is_ok());
    assert_eq!(fs::read(target.join("canary")).unwrap(), b"outside untouched");
    fixture.assert_current_unchanged();
}
