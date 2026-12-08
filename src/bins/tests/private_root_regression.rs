#![cfg(windows)]

// These tests are opt-in because the real gate checks the running token, volume,
// and every ancestor of the temporary fixture. An ineligible runner is not
// evidence that an ACL case passed. Run --ignored only on a non-elevated local
// NTFS runner with trusted ancestors; baseline failures are INCONCLUSIVE.
#[path = "support/private_root_acl.rs"]
#[allow(dead_code)]
mod private_root_acl;

use private_root_acl::{OtherPrincipalRight as Right, PrivateRootFixture, Target};
use std::fs;
use velopack_bins::commands::private_root::PrivateRoot;

fn eligible_root(fixture: &PrivateRootFixture) -> PrivateRoot {
    PrivateRoot::open(&fixture.ancestor())
        .unwrap_or_else(|error| panic!("INCONCLUSIVE: private fixture or an external ancestor is ineligible: {error:#}"))
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn private_user_tree_is_accepted_and_new_direct_child_can_be_checked() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    gate.check_tree(&fixture.stage()).expect("private inherited child must be accepted");
    let created = fixture.ancestor().join("created-stage");

    gate.create_directory(&created).expect("create protected direct child");
    fs::write(created.join("new.bin"), b"new content").unwrap();
    gate.check_tree(&created).expect("created private child must be accepted");
    assert!(gate.create_directory(&fixture.stage()).is_err());
    assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn root_rejects_other_principal_write_and_acl_control() {
    for right in [
        Right::DeleteChild,
        Right::WriteDacl,
        Right::WriteOwner,
        Right::AddFile,
        Right::AddDirectory,
    ] {
        let fixture = PrivateRootFixture::new();
        drop(eligible_root(&fixture));
        fixture.grant_everyone(Target::Ancestor, right);

        assert!(PrivateRoot::open(&fixture.ancestor()).is_err());
        assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn ancestor_rejects_other_principal_deletion_metadata_or_acl_control() {
    for right in [
        Right::Delete,
        Right::DeleteChild,
        Right::WriteDacl,
        Right::WriteOwner,
        Right::WriteAttributes,
        Right::WriteExtendedAttributes,
        // The Windows Sandbox root's effective 0x1301bf ACE is Modify.
        Right::Modify,
    ] {
        let fixture = PrivateRootFixture::new();
        drop(eligible_root(&fixture));
        fixture.grant_everyone(Target::Root, right);

        let error = PrivateRoot::open(&fixture.ancestor()).err().expect("untrusted ancestor must be rejected");
        assert!(format!("{error:#}").contains("DACL grants incompatible rights"));
        assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn ancestor_allows_add_directory_and_inherit_only_write_when_child_is_private() {
    let fixture = PrivateRootFixture::new();
    fixture.protect_ancestor();
    drop(eligible_root(&fixture));
    fixture.grant_everyone(Target::Root, Right::AddDirectory);
    fixture.grant_everyone_inherit_only(Target::Root, Right::GenericWrite);

    let gate = eligible_root(&fixture);
    gate.check_tree(&fixture.stage()).expect("protected child must remain private");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn root_rejects_inheritable_other_principal_write_grants() {
    let fixture = PrivateRootFixture::new();
    drop(eligible_root(&fixture));
    fixture.grant_everyone_inheritable(Target::Ancestor, Right::AddFile);

    assert!(PrivateRoot::open(&fixture.ancestor()).is_err());
    assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn stage_tree_rejects_other_principal_directory_and_file_write_or_acl_control() {
    for (target, right) in [
        (Target::Stage, Right::DeleteChild),
        (Target::Stage, Right::WriteDacl),
        (Target::Stage, Right::WriteOwner),
        (Target::Stage, Right::AddFile),
        (Target::Stage, Right::AddDirectory),
        (Target::ContentFile, Right::WriteDacl),
        (Target::ContentFile, Right::WriteOwner),
        (Target::ContentFile, Right::AddFile),
    ] {
        let fixture = PrivateRootFixture::new();
        let gate = eligible_root(&fixture);
        gate.check_tree(&fixture.stage()).expect("private baseline tree");
        fixture.grant_everyone(target, right);

        assert!(gate.check_tree(&fixture.stage()).is_err());
        assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn create_and_check_reject_paths_outside_a_direct_child_without_modification() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    let outside = fixture.root().join("outside");
    let nested = fixture.stage().join("nested");

    for path in [&outside, &nested] {
        assert!(gate.create_directory(path).is_err());
        assert!(gate.check_tree(path).is_err());
        assert!(!path.exists());
    }
    assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn nested_tree_checks_private_parents_and_rejects_untrusted_rights() {
    for right in [
        Right::Delete,
        Right::DeleteChild,
        Right::WriteDacl,
        Right::WriteOwner,
        Right::WriteAttributes,
        Right::WriteExtendedAttributes,
        Right::AddFile,
        Right::AddDirectory,
    ] {
        let fixture = PrivateRootFixture::new();
        let nested = fixture.stage().join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("canary"), b"untouched").unwrap();
        let gate = eligible_root(&fixture);
        assert!(gate.check_tree(&nested).is_err(), "the direct-child check must remain strict");
        gate.check_descendant_tree(&nested).expect("private nested tree");
        fixture.grant_everyone(Target::Stage, right);

        let error = gate.check_descendant_tree(&nested).expect_err("untrusted intermediate directory");
        assert!(format!("{error:#}").contains("DACL grants incompatible rights"));
        assert_eq!(fs::read(nested.join("canary")).unwrap(), b"untouched");
    }
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn nested_tree_rejects_parent_traversal_and_junctions_without_touching_target() {
    let fixture = PrivateRootFixture::new();
    let outside = fixture.root().join("outside");
    let target = outside.join("nested");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("canary"), b"untouched").unwrap();
    let junction = fixture.stage().join("redirected");
    private_root_acl::create_junction(&junction, &outside).expect("create isolated NTFS junction");
    let gate = eligible_root(&fixture);

    assert!(gate.check_descendant_tree(&junction.join("nested")).is_err());
    assert!(gate
        .check_descendant_tree(&fixture.stage().join("..").join("..").join("outside/nested"))
        .is_err());
    assert!(gate.check_descendant_tree(&target).is_err());
    assert_eq!(fs::read(target.join("canary")).unwrap(), b"untouched");
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn descendant_directory_pins_every_parent_until_the_gate_is_dropped() {
    let fixture = PrivateRootFixture::new();
    let nested = fixture.stage().join("nested");
    fs::create_dir(&nested).unwrap();
    let mut gate = eligible_root(&fixture);
    gate.pin_descendant_directory(&nested).expect("pin private descendants");

    assert!(fs::rename(&nested, fixture.stage().join("renamed-nested")).is_err());
    assert!(fs::rename(fixture.stage(), fixture.ancestor().join("renamed-stage")).is_err());
    drop(gate);
    fs::rename(fixture.stage(), fixture.ancestor().join("renamed-stage")).unwrap();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn open_gate_pins_root_against_replacement_until_dropped() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    let renamed = fixture.root().join("renamed-ancestor");

    assert!(fs::rename(fixture.ancestor(), &renamed).is_err());
    assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
    drop(gate);
    fs::rename(fixture.ancestor(), &renamed).unwrap();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn open_gate_pins_ancestor_against_replacement_until_dropped() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    let renamed = fixture.root().with_extension("renamed");

    assert!(fs::rename(fixture.root(), &renamed).is_err());
    assert_eq!(fs::read(fixture.stage().join("content.bin")).unwrap(), b"fixture content");
    drop(gate);
    fs::rename(fixture.root(), &renamed).unwrap();
    fs::rename(&renamed, fixture.root()).unwrap();
}

#[test]
#[ignore = "requires qualified non-elevated local-NTFS runner with trusted ancestors"]
fn stage_and_root_junctions_are_rejected_without_touching_target() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    gate.check_tree(&fixture.stage()).expect("private baseline tree");
    let target = fixture.replace_stage_with_junction().expect("create isolated NTFS junction");

    assert!(gate.check_tree(&fixture.stage()).is_err());
    assert!(PrivateRoot::open(&fixture.stage()).is_err());
    assert_eq!(fs::read(target.join("canary")).unwrap(), b"untouched target");
}

#[test]
#[ignore = "also requires unprivileged symlink creation or the Windows symlink privilege"]
fn stage_and_root_reparse_points_are_rejected_without_touching_target() {
    let fixture = PrivateRootFixture::new();
    let gate = eligible_root(&fixture);
    gate.check_tree(&fixture.stage()).expect("private baseline tree");
    let target = fixture.replace_stage_with_symlink().expect("Windows symlink privilege");

    assert!(gate.check_tree(&fixture.stage()).is_err());
    assert!(PrivateRoot::open(&fixture.stage()).is_err());
    assert_eq!(fs::read(target.join("canary")).unwrap(), b"untouched target");
}
