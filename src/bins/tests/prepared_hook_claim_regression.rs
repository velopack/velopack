#![cfg(windows)]

// Ignored real-ACL tests for a qualified non-elevated local-NTFS runner.
// Only fixture paths are touched; no updater, application, or hook is started.
#[path = "support/private_root_acl.rs"]
#[allow(dead_code)]
mod private_root_acl;

use private_root_acl::{OtherPrincipalRight, PrivateRootFixture, Target};
use std::{fs, os::windows::fs::symlink_file, path::PathBuf};
use velopack::lockfile::LockFile;
use velopack_bins::commands::{
    prepared_transaction::{begin, claim_hook, HookPhase},
    private_root::PrivateRoot,
};

struct Fixture {
    tree: PrivateRootFixture,
}

impl Fixture {
    fn new() -> Self {
        let tree = PrivateRootFixture::new();
        let root = tree.ancestor();
        fs::create_dir(root.join("packages")).unwrap();
        fs::create_dir(root.join("current")).unwrap();
        fs::write(root.join("current/app.bin"), b"version 1").unwrap();
        let guard =
            PrivateRoot::open(&root).unwrap_or_else(|error| panic!("INCONCLUSIVE: private root or external ancestor is ineligible: {error:#}"));
        guard
            .open_child_directory(&root.join("packages"))
            .unwrap_or_else(|error| panic!("INCONCLUSIVE: package directory is ineligible: {error:#}"));
        drop(guard);
        Self { tree }
    }

    fn root(&self) -> PathBuf {
        self.tree.ancestor()
    }

    fn lock(&self) -> LockFile {
        LockFile::try_acquire_lock(self.root().join("packages/.velopack_lock")).expect("uncontended fixture lock")
    }

    fn guard(&self) -> PrivateRoot {
        PrivateRoot::open(&self.root()).expect("private fixture baseline")
    }

    fn claim_path(&self, phase: HookPhase) -> PathBuf {
        let name = match phase {
            HookPhase::Obsolete => ".velopack-obsolete-claim",
            HookPhase::Updated => ".velopack-updated-claim",
        };
        self.root().join(name)
    }

    fn archives(&self, phase: HookPhase) -> Vec<PathBuf> {
        let prefix = format!("{}-", self.claim_path(phase).file_name().unwrap().to_string_lossy());
        fs::read_dir(self.root())
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .map(|entry| entry.path())
            .collect()
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn each_hook_phase_is_claimed_at_most_once_for_the_same_current_identity() {
    let fixture = Fixture::new();
    let _lock = fixture.lock();
    let guard = fixture.guard();

    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        assert!(claim_hook(&guard, phase).unwrap());
        let original = fs::read(fixture.claim_path(phase)).unwrap();
        assert!(!claim_hook(&guard, phase).unwrap());
        assert!(!claim_hook(&guard, phase).unwrap());
        assert_eq!(fs::read(fixture.claim_path(phase)).unwrap(), original);
        assert!(fixture.archives(phase).is_empty());
    }
    assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 1");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn new_current_identity_gets_its_own_claim_and_preserves_old_claim() {
    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        let fixture = Fixture::new();
        let _lock = fixture.lock();
        let guard = fixture.guard();
        assert!(claim_hook(&guard, phase).unwrap());
        let original = fs::read(fixture.claim_path(phase)).unwrap();

        fs::rename(fixture.root().join("current"), fixture.root().join("retained-v1")).unwrap();
        fs::create_dir(fixture.root().join("current")).unwrap();
        fs::write(fixture.root().join("current/app.bin"), b"version 2").unwrap();
        assert!(claim_hook(&guard, phase).unwrap());
        assert!(!claim_hook(&guard, phase).unwrap());

        let archives = fixture.archives(phase);
        assert_eq!(archives.len(), 1);
        assert_eq!(fs::read(&archives[0]).unwrap(), original);
        assert_ne!(fs::read(fixture.claim_path(phase)).unwrap(), original);
        assert_eq!(fs::read(fixture.root().join("retained-v1/app.bin")).unwrap(), b"version 1");
        assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 2");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn different_target_after_interruption_still_suppresses_obsolete_for_same_current() {
    let fixture = Fixture::new();
    let _lock = fixture.lock();
    let guard = fixture.guard();
    let stage = fixture.root().join(".velopack-prepared");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("target.bin"), b"target A").unwrap();

    // This characterizes claim identity, not package authentication: begin
    // records supplied digests but does not itself verify package contents.
    begin(&guard, &"a".repeat(64)).unwrap();
    assert!(claim_hook(&guard, HookPhase::Obsolete).unwrap());
    let original = fs::read(fixture.claim_path(HookPhase::Obsolete)).unwrap();

    // The first transaction was interrupted while current remained v1.
    // A distinct target is prepared in a new directory.
    fs::rename(&stage, fixture.root().join("retained-target-a")).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("target.bin"), b"target B").unwrap();
    begin(&guard, &"b".repeat(64)).unwrap();

    assert!(!claim_hook(&guard, HookPhase::Obsolete).unwrap());
    assert_eq!(fs::read(fixture.claim_path(HookPhase::Obsolete)).unwrap(), original);
    assert!(fixture.archives(HookPhase::Obsolete).is_empty());
    assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 1");
    assert_eq!(fs::read(fixture.root().join("retained-target-a/target.bin")).unwrap(), b"target A");
    assert_eq!(fs::read(stage.join("target.bin")).unwrap(), b"target B");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn incomplete_corrupt_or_unsupported_claim_fails_closed_without_replacement() {
    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        for invalid in [Vec::new(), b"{".to_vec(), b"{}".to_vec(), vec![b'x'; 4097]] {
            let fixture = Fixture::new();
            let _lock = fixture.lock();
            let guard = fixture.guard();
            fs::write(fixture.claim_path(phase), &invalid).unwrap();

            assert!(claim_hook(&guard, phase).is_err());
            assert_eq!(fs::read(fixture.claim_path(phase)).unwrap(), invalid);
            assert!(fixture.archives(phase).is_empty());
            assert_eq!(fs::read(fixture.root().join("current/app.bin")).unwrap(), b"version 1");
        }
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner and file-symlink privilege"]
fn symlinked_claim_fails_closed_without_changing_the_link_or_target() {
    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        let fixture = Fixture::new();
        let _lock = fixture.lock();
        let guard = fixture.guard();
        let target = fixture.root().join("canary");
        let claim = fixture.claim_path(phase);
        fs::write(&target, b"target content").unwrap();
        symlink_file(&target, &claim).unwrap_or_else(|error| panic!("INCONCLUSIVE: cannot create fixture symlink: {error}"));

        assert!(claim_hook(&guard, phase).is_err());
        assert_eq!(fs::read_link(&claim).unwrap(), target);
        assert_eq!(fs::read(target).unwrap(), b"target content");
        assert!(fixture.archives(phase).is_empty());
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn claim_with_untrusted_write_acl_fails_closed_without_replacement() {
    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        let fixture = Fixture::new();
        let _lock = fixture.lock();
        let guard = fixture.guard();
        assert!(claim_hook(&guard, phase).unwrap());
        let claim = fixture.claim_path(phase);
        let original = fs::read(&claim).unwrap();
        drop(guard);

        // Move only within the unique fixture so the shared helper can grant
        // its targeted untrusted write ACE to this exact claim file.
        let acl_target = fixture.tree.stage().join("content.bin");
        fs::remove_file(&acl_target).unwrap();
        fs::rename(&claim, &acl_target).unwrap();
        fixture.tree.grant_everyone(Target::ContentFile, OtherPrincipalRight::AddFile);
        fs::rename(&acl_target, &claim).unwrap();

        let guard = fixture.guard();
        assert!(claim_hook(&guard, phase).is_err());
        assert_eq!(fs::read(&claim).unwrap(), original);
        assert!(fixture.archives(phase).is_empty());
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn hard_linked_claim_fails_closed_without_changing_either_name() {
    for phase in [HookPhase::Obsolete, HookPhase::Updated] {
        let fixture = Fixture::new();
        let _lock = fixture.lock();
        let guard = fixture.guard();
        assert!(claim_hook(&guard, phase).unwrap());
        let claim = fixture.claim_path(phase);
        let original = fs::read(&claim).unwrap();
        let alias = fixture.root().join("claim-alias");
        fs::hard_link(&claim, &alias).unwrap();

        assert!(claim_hook(&guard, phase).is_err());
        assert_eq!(fs::read(&claim).unwrap(), original);
        assert_eq!(fs::read(alias).unwrap(), original);
        assert!(fixture.archives(phase).is_empty());
    }
}
