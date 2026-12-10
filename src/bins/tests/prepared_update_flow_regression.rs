#![cfg(windows)]

// The real gate checks the running token, filesystem and every ancestor.
// Run --ignored only on a qualified non-elevated local NTFS runner; an
// ineligible baseline is INCONCLUSIVE, not a successful security test.
#[path = "support/private_root_acl.rs"]
#[allow(dead_code)]
mod private_root_acl;

use private_root_acl::{OtherPrincipalRight, PrivateRootFixture, Target};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use velopack::{
    bundle::{load_bundle_from_file, read_manifest_from_string},
    lockfile::LockFile,
};
use velopack_bins::commands::{
    prepared_stage::PreparedDecision,
    prepared_transaction::begin,
    prepared_update::{prepare, prepared_directory, recover, select},
    private_root::PrivateRoot,
    versioned_layout::initialize_install,
};
use zip::{write::SimpleFileOptions, ZipWriter};

struct FlowFixture {
    tree: PrivateRootFixture,
    package: PathBuf,
    digest: String,
}

impl FlowFixture {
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
        let package = root.join("packages/update-2.nupkg");
        let digest = write_package(&package, "2.0.0", b"version 2");
        drop(
            PrivateRoot::open(&root).unwrap_or_else(|error| panic!("INCONCLUSIVE: private fixture or an external ancestor is ineligible: {error:#}")),
        );
        Self { tree, package, digest }
    }

    fn root(&self) -> PathBuf {
        self.tree.ancestor()
    }

    fn stage(&self) -> PathBuf {
        prepared_directory(&self.root())
    }

    fn receipt(&self) -> PathBuf {
        self.root().join(".velopack-prepared.receipt")
    }

    fn lock(&self) -> LockFile {
        LockFile::try_acquire_lock(self.root().join("packages/.velopack_lock")).expect("uncontended fixture package lock")
    }

    fn assert_current_unchanged(&self) {
        assert_eq!(fs::read(self.root().join("current/app.bin")).unwrap(), b"running version");
    }
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn write_package(path: &Path, version: &str, data: &[u8]) -> String {
    write_package_with_stub(path, version, data, true)
}

fn write_package_with_stub(path: &Path, version: &str, data: &[u8], with_execution_stub: bool) -> String {
    write_package_with_options(path, version, data, with_execution_stub, true)
}

fn write_package_with_options(path: &Path, version: &str, data: &[u8], with_execution_stub: bool, with_nuspec: bool) -> String {
    let manifest = format!("<package><metadata><id>FixtureApp</id><version>{version}</version><mainExe>App.exe</mainExe></metadata></package>");
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("lib/app/sq.version", manifest.as_bytes()),
        ("lib/app/App.exe", b"new executable"),
        ("lib/app/data.bin", data),
    ];
    if with_execution_stub {
        entries.push(("lib/app/Fixture_ExecutionStub.exe", b"stub"));
    }
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    if with_nuspec {
        zip.start_file("FixtureApp.nuspec", SimpleFileOptions::default()).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
    }
    let mut records = Vec::new();
    for (name, bytes) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
        records.push(json!({"path":name,"sha256":hash(bytes)}));
    }
    zip.start_file("velopack.payload.v1.json", SimpleFileOptions::default()).unwrap();
    zip.write_all(json!({"version":1,"files":records}).to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    hash(&fs::read(path).unwrap())
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn authenticated_package_without_nuspec_is_rejected_without_committing_a_stage() {
    let mut fixture = FlowFixture::new();
    fixture.digest = write_package_with_options(&fixture.package, "2.0.0", b"version 2", true, false);
    let package_bytes = fs::read(&fixture.package).unwrap();

    let error = prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap_err();

    assert!(format!("{error:#}").contains("No .nuspec manifest found"));
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    assert_eq!(fs::read(&fixture.package).unwrap(), package_bytes);
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn non_versioned_install_is_not_prepared_and_full_package_remains_for_ordinary_apply() {
    let fixture = FlowFixture::new();
    let package_bytes = fs::read(&fixture.package).unwrap();
    fs::remove_file(fixture.root().join("current/sq.version")).unwrap();

    let error = prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap_err();

    assert!(error.to_string().contains("eligible versioned application layout"));
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    assert_eq!(fs::read(&fixture.package).unwrap(), package_bytes);
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn package_without_execution_stub_is_not_prepared_and_remains_for_ordinary_apply() {
    let mut fixture = FlowFixture::new();
    fixture.digest = write_package_with_stub(&fixture.package, "2.0.0", b"version 2", false);
    let package_bytes = fs::read(&fixture.package).unwrap();

    let error = prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap_err();

    assert!(error.to_string().contains("eligible versioned application layout"));
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    assert_eq!(fs::read(&fixture.package).unwrap(), package_bytes);
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn preparation_records_a_ready_stage_without_changing_the_running_version() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();

    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    let current = fixture.root().join("current");
    let old_version = current.join("versions/1.0.0");
    let new_version = current.join("versions/2.0.0");
    assert_eq!(fs::read(old_version.join("app.bin")).unwrap(), b"running version");
    assert_eq!(fs::read(new_version.join("data.bin")).unwrap(), b"version 2");
    let completion = fs::read_to_string(new_version.join(".velopack-complete")).unwrap();
    assert_eq!(completion.lines().collect::<Vec<_>>(), vec!["2.0.0", fixture.digest.as_str()]);
    assert!(!current.join(".velopack-active").exists());
    assert!(fixture.receipt().is_file());
    fixture.assert_current_unchanged();
    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("completed preparation");
    assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    assert_eq!(candidate.sha256, fixture.digest);
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn versioned_install_prepares_target_without_changing_active_selection() {
    let fixture = FlowFixture::new();
    let root = fixture.root();
    let current = root.join("current");
    let manifest = read_manifest_from_string(&fs::read_to_string(current.join("sq.version")).unwrap()).unwrap();
    {
        let bundle = load_bundle_from_file(&fixture.package).unwrap();
        assert!(initialize_install(&root, &manifest, &current, &bundle).unwrap());
    }
    let active = current.join(".velopack-active");
    assert_eq!(fs::read_to_string(&active).unwrap().trim(), "1.0.0");

    prepare(&root, &fixture.package, &fixture.digest).unwrap();

    assert_eq!(fs::read_to_string(&active).unwrap().trim(), "1.0.0");
    assert_eq!(fs::read(current.join("versions/1.0.0/app.bin")).unwrap(), b"running version");
    let new_version = current.join("versions/2.0.0");
    assert_eq!(fs::read(new_version.join("data.bin")).unwrap(), b"version 2");
    let completion = fs::read_to_string(new_version.join(".velopack-complete")).unwrap();
    assert_eq!(completion.lines().collect::<Vec<_>>(), vec!["2.0.0", fixture.digest.as_str()]);
    assert!(fixture.receipt().is_file());
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn preparation_rejects_an_untrusted_current_before_materializing_versions() {
    for right in [OtherPrincipalRight::AddFile, OtherPrincipalRight::ReadData] {
        let fixture = FlowFixture::new();
        fixture.tree.grant_everyone(Target::Current, right);

        let error = prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap_err();

        assert!(format!("{error:#}").contains("DACL grants incompatible rights"));
        assert!(!fixture.root().join("current/versions").exists());
        assert!(!fixture.receipt().exists());
        assert!(!fixture.stage().exists());
        fixture.assert_current_unchanged();
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn preparation_rejects_a_versions_junction_before_materializing_versions() {
    let fixture = FlowFixture::new();
    let outside = fixture.tree.root().join("outside-versions");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("canary"), b"untouched").unwrap();
    private_root_acl::create_junction(&fixture.root().join("current").join("versions"), &outside).expect("create isolated NTFS junction");

    let error = prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap_err();

    assert!(format!("{error:#}").contains("Reparse point"));
    assert_eq!(fs::read(outside.join("canary")).unwrap(), b"untouched");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn consuming_candidate_keeps_authenticated_package_and_directories_pinned() {
    for case in ["ready", "fallback"] {
        let fixture = FlowFixture::new();
        prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
        if case == "fallback" {
            fs::remove_dir_all(fixture.stage()).unwrap();
        }
        let lock = fixture.lock();
        let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated candidate");
        let (decision, digest, root_guard, packages_guard) = candidate.into_parts();
        assert_eq!(digest, fixture.digest, "{case}");
        assert!(
            matches!(
                (&decision, case),
                (PreparedDecision::Ready(_), "ready") | (PreparedDecision::LegacyFallback { .. }, "fallback")
            ),
            "{case}"
        );
        assert!(fs::rename(&fixture.package, fixture.root().join("packages/replacement.nupkg")).is_err());
        assert!(fs::rename(fixture.root().join("packages"), fixture.root().join("packages-renamed")).is_err());
        assert!(fs::rename(fixture.root(), fixture.tree.root().join("root-renamed")).is_err());
        if case == "ready" {
            assert!(fs::rename(fixture.root().join("current"), fixture.root().join("current-renamed")).is_err());
            assert!(fs::rename(fixture.root().join("current/versions"), fixture.root().join("current/versions-renamed")).is_err());
        }
        fixture.assert_current_unchanged();
        drop(decision);
        drop(packages_guard);
        drop(root_guard);
        drop(lock);
        fs::rename(fixture.root(), fixture.tree.root().join("root-renamed")).unwrap();
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn incomplete_stage_without_receipt_is_not_selected_and_can_be_reprepared() {
    let fixture = FlowFixture::new();
    fs::create_dir(fixture.stage()).unwrap();
    fs::write(fixture.stage().join("partial.bin"), b"partial").unwrap();
    {
        let _lock = fixture.lock();
        assert!(select(&fixture.root(), &fixture.package).unwrap().is_none());
    }
    fixture.assert_current_unchanged();

    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    assert!(!fixture.stage().join("partial.bin").exists());
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("completed preparation");
    assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn invalid_digest_never_commits_a_receipt_or_prepared_stage() {
    let fixture = FlowFixture::new();
    let wrong = if fixture.digest == "0".repeat(64) {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    assert!(prepare(&fixture.root(), &fixture.package, &wrong).is_err());
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    let _lock = fixture.lock();
    assert!(select(&fixture.root(), &fixture.package).unwrap().is_none());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn missing_partial_modified_or_extra_stage_selects_fallback_without_cleanup() {
    for case in ["missing", "partial", "modified", "extra"] {
        let fixture = FlowFixture::new();
        prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
        match case {
            "missing" => fs::remove_dir_all(fixture.stage()).unwrap(),
            "partial" => fs::remove_file(fixture.stage().join("data.bin")).unwrap(),
            "modified" => fs::write(fixture.stage().join("data.bin"), b"tampered").unwrap(),
            "extra" => fs::write(fixture.stage().join("extra.bin"), b"extra").unwrap(),
            _ => unreachable!(),
        }

        let _lock = fixture.lock();
        let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated fallback");
        assert!(matches!(&candidate.decision, PreparedDecision::LegacyFallback { .. }), "{case}");
        assert!(fixture.receipt().exists(), "{case}");
        assert_eq!(fixture.stage().exists(), case != "missing", "{case}");
        match case {
            "partial" => assert!(!fixture.stage().join("data.bin").exists()),
            "modified" => assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"tampered"),
            "extra" => assert_eq!(fs::read(fixture.stage().join("extra.bin")).unwrap(), b"extra"),
            "missing" => {}
            _ => unreachable!(),
        }
        fixture.assert_current_unchanged();
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn untrusted_stage_acl_falls_back_without_removing_it() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    fixture.tree.grant_everyone(Target::PreparedStage, OtherPrincipalRight::AddFile);

    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated fallback");
    assert!(matches!(&candidate.decision, PreparedDecision::LegacyFallback { .. }));
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn untrusted_stage_does_not_turn_a_tampered_package_into_fallback() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    fixture.tree.grant_everyone(Target::PreparedStage, OtherPrincipalRight::AddFile);
    OpenOptions::new()
        .append(true)
        .open(&fixture.package)
        .unwrap()
        .write_all(b"tamper")
        .unwrap();

    let _lock = fixture.lock();
    assert!(select(&fixture.root(), &fixture.package).is_err());
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn untrusted_materialized_version_acl_is_not_authorized_for_activation() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    {
        let _lock = fixture.lock();
        let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("private version baseline");
        assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    }
    fixture.tree.grant_everyone(Target::MaterializedVersion, OtherPrincipalRight::AddFile);

    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated fallback");
    assert!(
        matches!(&candidate.decision, PreparedDecision::LegacyFallback { .. }),
        "a version writable by another principal must not be authorized"
    );
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn materialized_version_ancestor_junction_is_not_authorized_for_activation() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    {
        let _lock = fixture.lock();
        let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("private version baseline");
        assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    }
    let versions = fixture.root().join("current").join("versions");
    let target = fixture.tree.root().join("redirected-versions");
    fs::rename(&versions, &target).unwrap();
    private_root_acl::create_junction(&versions, &target).expect("create isolated NTFS junction");

    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated fallback");
    assert!(
        matches!(&candidate.decision, PreparedDecision::LegacyFallback { .. }),
        "a junction in the version path must not be authorized"
    );
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn existing_read_access_to_current_selects_fallback_instead_of_changing_access() {
    for target in [Target::Current, Target::CurrentFile] {
        let fixture = FlowFixture::new();
        prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
        {
            let _lock = fixture.lock();
            let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("private current baseline");
            assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
        }
        fixture.tree.grant_everyone(target, OtherPrincipalRight::ReadData);

        let _lock = fixture.lock();
        let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("authenticated fallback");
        assert!(matches!(&candidate.decision, PreparedDecision::LegacyFallback { .. }));
        assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
        fixture.assert_current_unchanged();
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn packages_outside_the_default_directory_cannot_be_prepared_or_selected() {
    let fixture = FlowFixture::new();
    let outside = fixture.root().join("outside.nupkg");
    let digest = write_package(&outside, "2.0.0", b"outside");

    assert!(prepare(&fixture.root(), &outside, &digest).is_err());
    assert!(!fixture.receipt().exists());
    assert!(!fixture.stage().exists());
    let _lock = fixture.lock();
    assert!(select(&fixture.root(), &outside).unwrap().is_none());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn tampered_package_errors_but_bad_receipt_or_untrusted_root_is_unavailable() {
    for case in ["package", "receipt", "root-acl"] {
        let fixture = FlowFixture::new();
        prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
        match case {
            "package" => OpenOptions::new()
                .append(true)
                .open(&fixture.package)
                .unwrap()
                .write_all(b"tamper")
                .unwrap(),
            "receipt" => fs::write(fixture.receipt(), b"{malformed").unwrap(),
            "root-acl" => fixture.tree.grant_everyone(Target::Ancestor, OtherPrincipalRight::WriteDacl),
            _ => unreachable!(),
        }

        let _lock = fixture.lock();
        let result = select(&fixture.root(), &fixture.package);
        if case == "package" {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_none(), "{case}");
        }
        assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2", "{case}");
        fixture.assert_current_unchanged();
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn preparing_a_new_version_invalidates_the_old_package_selection() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    let new_package = fixture.root().join("packages/update-3.nupkg");
    let new_digest = write_package(&new_package, "3.0.0", b"version 3");
    prepare(&fixture.root(), &new_package, &new_digest).unwrap();

    let _lock = fixture.lock();
    assert!(select(&fixture.root(), &fixture.package).unwrap().is_none());
    let candidate = select(&fixture.root(), &new_package).unwrap().expect("new preparation");
    assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    assert_eq!(candidate.sha256, new_digest);
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 3");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn failed_new_preparation_preserves_the_previous_completed_stage_and_receipt() {
    let fixture = FlowFixture::new();
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    let original_receipt = fs::read(fixture.receipt()).unwrap();
    let new_package = fixture.root().join("packages/update-3.nupkg");
    let actual_digest = write_package(&new_package, "3.0.0", b"version 3");
    let wrong = if actual_digest == "0".repeat(64) {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    assert!(prepare(&fixture.root(), &new_package, &wrong).is_err());
    assert_eq!(fs::read(fixture.receipt()).unwrap(), original_receipt);
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package)
        .unwrap()
        .expect("previous completed preparation");
    assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    assert!(select(&fixture.root(), &new_package).unwrap().is_none());
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn interrupted_private_partial_is_never_selected_as_a_completed_stage() {
    let fixture = FlowFixture::new();
    let partial = fixture.root().join(".velopack-preparing-interrupted");
    fs::create_dir(&partial).unwrap();
    fs::write(partial.join("data.bin"), b"incomplete").unwrap();
    {
        let gate = PrivateRoot::open(&fixture.root()).unwrap();
        gate.check_tree(&partial).expect("private partial baseline");
    }
    {
        let _lock = fixture.lock();
        assert!(select(&fixture.root(), &fixture.package).unwrap().is_none());
    }

    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    let _lock = fixture.lock();
    let candidate = select(&fixture.root(), &fixture.package).unwrap().expect("completed preparation");
    assert!(matches!(&candidate.decision, PreparedDecision::Ready(_)));
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    assert_eq!(fs::read(partial.join("data.bin")).unwrap(), b"incomplete");
    fixture.assert_current_unchanged();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn orphan_backup_without_provenance_is_never_restored() {
    let fixture = FlowFixture::new();
    let backup = fixture.root().join(".velopack-previous");
    fs::create_dir(&backup).unwrap();
    fs::write(backup.join("app.bin"), b"previous version").unwrap();

    assert!(!recover(&fixture.root()).unwrap());
    fixture.assert_current_unchanged();
    assert_eq!(fs::read(backup.join("app.bin")).unwrap(), b"previous version");
    let retained_current = fixture.root().join("retained-current");
    fs::rename(fixture.root().join("current"), &retained_current).unwrap();
    let error = recover(&fixture.root()).unwrap_err();
    assert!(format!("{error:#}").contains("Retained backup does not identify a recoverable transaction"));
    assert!(!fixture.root().join("current").exists());
    assert_eq!(fs::read(backup.join("app.bin")).unwrap(), b"previous version");
    assert_eq!(fs::read(retained_current.join("app.bin")).unwrap(), b"running version");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn recovery_rejects_an_untrusted_backup_and_preserves_it() {
    let fixture = FlowFixture::new();
    let backup = fixture.root().join(".velopack-previous");
    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();
    {
        let _lock = fixture.lock();
        let gate = PrivateRoot::open(&fixture.root()).unwrap();
        begin(&gate, &fixture.digest).unwrap();
        fs::rename(fixture.root().join("current"), &backup).unwrap();
    }
    {
        let gate = PrivateRoot::open(&fixture.root()).unwrap();
        gate.check_tree(&backup).expect("private baseline backup");
    }
    fixture.tree.grant_everyone(Target::Backup, OtherPrincipalRight::WriteDacl);

    let error = recover(&fixture.root()).unwrap_err();
    assert!(format!("{error:#}").contains("DACL grants incompatible rights"));
    assert!(!fixture.root().join("current").exists());
    assert_eq!(fs::read(backup.join("app.bin")).unwrap(), b"running version");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn retained_backup_is_quarantined_before_preparation_without_changing_its_contents() {
    let fixture = FlowFixture::new();
    let backup = fixture.root().join(".velopack-previous");
    fs::create_dir(&backup).unwrap();
    fs::write(backup.join("app.bin"), b"previous version").unwrap();

    prepare(&fixture.root(), &fixture.package, &fixture.digest).unwrap();

    assert!(!backup.exists());
    let quarantines: Vec<_> = fs::read_dir(fixture.root())
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".velopack-quarantine-"))
        .map(|entry| entry.path())
        .collect();
    assert_eq!(quarantines.len(), 1);
    assert_eq!(fs::read(quarantines[0].join("app.bin")).unwrap(), b"previous version");
    assert!(fixture.receipt().is_file());
    assert_eq!(fs::read(fixture.stage().join("data.bin")).unwrap(), b"version 2");
    fixture.assert_current_unchanged();
}
