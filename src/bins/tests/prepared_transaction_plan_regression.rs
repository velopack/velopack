#![cfg(windows)]

// Pure crash-state decisions only: these tests do not acquire a real lock,
// inspect the filesystem, start a process, or establish that a tree is trusted.
use velopack_bins::commands::prepared_transaction::{plan_recovery, DirectoryIdentity, Provenance, RecoveryAction};

fn identity(volume: u32, file_index: u64) -> DirectoryIdentity {
    DirectoryIdentity { volume, file_index }
}

fn provenance() -> Provenance {
    Provenance {
        version: 1,
        package_sha256: "a1".repeat(32),
        current: identity(10, 100),
        prepared: identity(10, 200),
    }
}

#[test]
fn matching_interrupted_prepared_swap_selects_previous_for_restoration() {
    let receipt = provenance();
    assert!(matches!(
        plan_recovery(Some(&receipt), None, Some(identity(10, 100)), Some(identity(10, 200))),
        RecoveryAction::RestorePrevious
    ));
}

#[test]
fn current_and_previous_are_left_unchanged_regardless_of_receipt() {
    let valid = provenance();
    let mut invalid = provenance();
    invalid.version = 2;
    for receipt in [None, Some(&valid), Some(&invalid)] {
        assert!(matches!(
            plan_recovery(receipt, Some(identity(10, 300)), Some(identity(10, 100)), Some(identity(10, 200))),
            RecoveryAction::Unchanged
        ));
    }
}

#[test]
fn no_previous_tree_does_not_trigger_restoration() {
    let receipt = provenance();
    assert!(matches!(
        plan_recovery(Some(&receipt), None, None, Some(identity(10, 200))),
        RecoveryAction::Unchanged
    ));
    assert!(matches!(plan_recovery(None, None, None, None), RecoveryAction::Unchanged));
}

#[test]
fn previous_without_provenance_is_ambiguous_even_with_a_prepared_tree() {
    assert!(matches!(
        plan_recovery(None, None, Some(identity(10, 100)), Some(identity(10, 200))),
        RecoveryAction::Ambiguous
    ));
    assert!(matches!(
        plan_recovery(None, None, Some(identity(10, 100)), None),
        RecoveryAction::Ambiguous
    ));
}

#[test]
fn valid_provenance_without_the_matching_prepared_tree_is_ambiguous() {
    let receipt = provenance();
    for prepared in [None, Some(identity(10, 201)), Some(identity(11, 200))] {
        assert!(matches!(
            plan_recovery(Some(&receipt), None, Some(identity(10, 100)), prepared),
            RecoveryAction::Ambiguous
        ));
    }
}

#[test]
fn stale_previous_tree_is_not_restored_even_when_prepared_matches() {
    let receipt = provenance();
    for previous in [identity(10, 101), identity(11, 100), identity(10, 200)] {
        assert!(matches!(
            plan_recovery(Some(&receipt), None, Some(previous), Some(identity(10, 200))),
            RecoveryAction::Ambiguous
        ));
    }
}

#[test]
fn unsupported_receipt_versions_and_invalid_digests_are_ambiguous() {
    let mut receipt = provenance();
    for version in [0, 2, u32::MAX] {
        receipt.version = version;
        assert!(matches!(
            plan_recovery(Some(&receipt), None, Some(identity(10, 100)), Some(identity(10, 200))),
            RecoveryAction::Ambiguous
        ));
    }

    receipt.version = 1;
    for invalid in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        format!("{}g", "a".repeat(63)),
        "é".repeat(32),
    ] {
        receipt.package_sha256 = invalid;
        assert!(matches!(
            plan_recovery(Some(&receipt), None, Some(identity(10, 100)), Some(identity(10, 200))),
            RecoveryAction::Ambiguous
        ));
    }
}

#[test]
fn uppercase_hex_digest_is_well_formed_for_planning() {
    let mut receipt = provenance();
    receipt.package_sha256 = "ABCDEF0123456789".repeat(4);
    assert!(matches!(
        plan_recovery(Some(&receipt), None, Some(identity(10, 100)), Some(identity(10, 200))),
        RecoveryAction::RestorePrevious
    ));
}

#[test]
fn receipt_must_not_identify_previous_and_prepared_as_the_same_directory() {
    let mut receipt = provenance();
    receipt.prepared = identity(10, 100);
    assert!(matches!(
        plan_recovery(Some(&receipt), None, Some(identity(10, 100)), Some(identity(10, 100))),
        RecoveryAction::Ambiguous
    ));
}
