//! Opt-in per-user preparation, receipt and recovery orchestration.
//!
//! The caller supplying the digest must have authenticated the package using
//! its update source. A digest computed from an untrusted file is not enough.

use super::{
    prepared_stage::{self, PreparedDecision},
    prepared_transaction::{self, RecoveryAction},
    private_root::PrivateRoot,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use velopack::{bundle::load_bundle_from_file_handle, locator::LocationContext, lockfile::LockFile};

const RECEIPT: &str = ".velopack-prepared.receipt";
const BACKUP: &str = ".velopack-previous";
const PREPARED_DIRECTORY: &str = ".velopack-prepared";
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Return the authenticated extracted package directory used by preparation.
pub fn prepared_directory(root: &Path) -> PathBuf {
    root.join(PREPARED_DIRECTORY)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    package: String,
    sha256: String,
}

fn package_name<'a>(root: &Path, package: &'a Path) -> Result<&'a str> {
    if package.parent() != Some(root.join("packages").as_path()) {
        bail!("Prepared updates require the default packages directory");
    }
    package.file_name().and_then(|name| name.to_str()).context("Package name is not Unicode")
}

fn read_receipt(root: &PrivateRoot, path: &Path) -> Result<Receipt> {
    let file = root.open_child_file(path)?;
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        bail!("Preparation receipt is too large");
    }
    let receipt: Receipt = serde_json::from_slice(&bytes)?;
    if receipt.version != 1 || receipt.sha256.len() != 64 || !receipt.sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
        bail!("Invalid preparation receipt");
    }
    Ok(receipt)
}

fn package_lock(root: &Path) -> Result<LockFile> {
    Ok(LockFile::try_acquire_lock(root.join("packages").join(".velopack_lock"))?)
}

fn package_lock_once(root: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .share_mode(0)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(root.join("packages").join(".velopack_lock"))?;
    if lock.metadata()?.file_attributes() & 0x400 != 0 {
        bail!("Package lock is a reparse point");
    }
    Ok(lock)
}

fn workspace_name(name: &str) -> bool {
    let suffix = name
        .strip_prefix(".velopack-preparing-")
        .or_else(|| name.strip_prefix(".velopack-patching-"));
    matches!(suffix, Some(value) if value.len() == 16 && value.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Remove abandoned, checked private workspaces. Caller must hold the package
/// lock. The exclusive lease prevents deleting a secure-patch child that
/// outlived its parent and therefore no longer has the parent's package lock.
pub fn cleanup_abandoned_workspaces(private: &PrivateRoot) -> Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(private.path())? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !workspace_name(name) {
            continue;
        }
        let path = entry.path();
        let result: Result<()> = (|| {
            let directory = private.open_child_directory(&path)?;
            let lease_path = path.join(".velopack-lease");
            let lease = match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .share_mode(0)
                .custom_flags(OPEN_REPARSE_POINT)
                .open(&lease_path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => OpenOptions::new()
                    .read(true)
                    .write(true)
                    .share_mode(0)
                    .custom_flags(OPEN_REPARSE_POINT)
                    .open(&lease_path)?,
                Err(error) => return Err(error.into()),
            };
            private.check_workspace_with_lease(&path, &lease)?;
            // Directory handles would block removal on Windows.
            drop(directory);
            for child in fs::read_dir(&path)? {
                let child = child?.path();
                if child == lease_path {
                    continue;
                }
                let metadata = fs::symlink_metadata(&child)?;
                if metadata.is_dir() {
                    fs::remove_dir_all(child)?;
                } else {
                    fs::remove_file(child)?;
                }
            }
            drop(lease);
            fs::remove_file(lease_path)?;
            fs::remove_dir(path)?;
            Ok(())
        })();
        match result {
            Ok(()) => removed += 1,
            Err(error) => info!("Keeping unsafe, active or inaccessible workspace {:?}: {error:#}", entry.path()),
        }
    }
    Ok(removed)
}

/// Try once to acquire the package lock and clean abandoned workspaces.
/// Intended for isolated maintenance and deterministic contention testing.
pub fn try_cleanup_abandoned_workspaces(root: &Path) -> Result<usize> {
    let private = PrivateRoot::open(root)?;
    let packages = private.open_child_directory(&root.join("packages"))?;
    let lock = package_lock_once(root)?;
    let result = cleanup_abandoned_workspaces(&private);
    drop(lock);
    drop(packages);
    result
}

/// Prepare an authenticated full package without stopping the running app.
///
/// The caller supplies the independently authenticated SHA-256, not a hash of
/// arbitrary existing package bytes. An eligible versioned application layout,
/// default local packages, and a private root are required. No hooks, process
/// termination, registry or shortcuts are used.
pub fn prepare(root: &Path, package: &Path, expected_sha256: &str) -> Result<()> {
    let name = package_name(root, package)?;
    let mut private = PrivateRoot::open(root)?;
    let _packages = private.open_child_directory(&root.join("packages"))?;
    let _lock = package_lock(root)?;
    cleanup_abandoned_workspaces(&private)?;
    let stage = prepared_directory(root);
    let receipt_path = root.join(RECEIPT);
    if let Some(path) = prepared_transaction::quarantine_previous(&private)? {
        info!("Preserved an earlier update backup at {:?}", path);
    }

    // Keep an earlier completed preparation until the new package has itself
    // been authenticated and completely extracted.
    let partial = root.join(format!(".velopack-preparing-{}", crate::shared::random_string(16)));
    prepared_stage::prepare_verified_in_private_root(&private, package, &partial, expected_sha256)?;
    let mut installed = false;
    let mut receipt_created = false;
    let result: Result<()> = (|| {
        // Verify the extracted payload against the authenticated package before
        // materializing its immutable version directory. The active selector is
        // deliberately left unchanged until apply/restart.
        let extracted_package = prepared_stage::verify_prepared_package(package, &partial, expected_sha256)?;
        let mut bundle = load_bundle_from_file_handle(extracted_package.into_file())?;
        let target_manifest = bundle.read_manifest()?;
        let current = root.join("current");
        let _current_guard = private.open_child_directory(&current)?;
        private.check_current_compatibility(&current)?;
        let Some(old_manifest) = super::versioned_layout::active_manifest(root)? else {
            bail!("Background preparation requires an eligible versioned application layout; the full package remains available for ordinary apply");
        };
        if !super::versioned_layout::supports_application(root, &old_manifest, &target_manifest, &bundle) {
            bail!("Background preparation requires an eligible versioned application layout; the full package remains available for ordinary apply");
        }
        // The parent is pinned and private before creating or opening the
        // versions directory. Never follow a pre-existing junction here.
        let versions = current.join("versions");
        match fs::symlink_metadata(&versions) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&versions)?,
            Err(error) => return Err(error.into()),
        }
        private.pin_descendant_directory(&versions)?;
        if !super::versioned_layout::has_versioned_layout(root) {
            let mut verify_legacy = |directory: &Path| private.check_descendant_tree(directory);
            super::versioned_layout::snapshot_legacy_verified_with_observer(root, &old_manifest, &mut verify_legacy, &mut |_| Ok(()))?;
        }
        let mut verify_version = |directory: &Path| {
            let _package = prepared_stage::verify_prepared_package(package, directory, expected_sha256)?;
            private.check_descendant_tree(directory)?;
            Ok(())
        };
        super::versioned_layout::prepare_versioned_update_with_observer(root, &partial, expected_sha256, &mut verify_version, &mut |_| Ok(()))?;

        private.check_tree(&partial)?;
        if fs::symlink_metadata(&stage).is_ok() {
            private.check_tree(&stage)?;
        }
        // Invalidate the old receipt before replacing its tree. A crash from
        // here until the new receipt is durable can only select legacy apply.
        if fs::symlink_metadata(&receipt_path).is_ok() {
            drop(private.open_child_file(&receipt_path)?);
            fs::remove_file(&receipt_path)?;
        }
        if fs::symlink_metadata(&stage).is_ok() {
            fs::remove_dir_all(&stage)?;
        }
        fs::rename(&partial, &stage)?;
        installed = true;
        let receipt = Receipt {
            version: 1,
            package: name.to_owned(),
            sha256: expected_sha256.to_ascii_lowercase(),
        };
        let data = serde_json::to_vec(&receipt)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(OPEN_REPARSE_POINT)
            .open(&receipt_path)?;
        receipt_created = true;
        file.write_all(&data)?;
        file.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        if receipt_created {
            let _ = fs::remove_file(&receipt_path);
        }
        let _ = fs::remove_dir_all(&partial);
        if installed {
            let _ = fs::remove_dir_all(&stage);
        }
    }
    result
}

/// An authenticated package and the root guards needed while applying it.
pub struct Candidate {
    /// Selection of prepared activation or pinned legacy fallback.
    pub decision: PreparedDecision,
    /// Digest established by a trusted completed preparation.
    pub sha256: String,
    /// Verified installation root, held through activation.
    pub root: PrivateRoot,
    _packages: File,
}

impl Candidate {
    /// Keep the root and packages directory pinned while consuming a selection.
    pub fn into_parts(self) -> (PreparedDecision, String, PrivateRoot, File) {
        (self.decision, self.sha256, self.root, self._packages)
    }
}

/// Select a completed preparation while the caller holds the package lock.
/// Ineligible roots and unusable receipts select ordinary legacy behavior.
/// Unsafe stages or version trees select authenticated legacy extraction;
/// digest failures and unsafe archive structures are returned as errors.
pub fn select(root: &Path, package: &Path) -> Result<Option<Candidate>> {
    let name = match package_name(root, package) {
        Ok(name) => name,
        Err(_) => return Ok(None),
    };
    let mut private = match PrivateRoot::open(root) {
        Ok(private) => private,
        Err(error) => {
            info!("Prepared activation unavailable: {error:#}");
            return Ok(None);
        }
    };
    let packages = match private.open_child_directory(&root.join("packages")) {
        Ok(packages) => packages,
        Err(error) => {
            info!("Prepared activation unavailable: {error:#}");
            return Ok(None);
        }
    };
    let receipt = match read_receipt(&private, &root.join(RECEIPT)) {
        Ok(receipt) if receipt.package == name => receipt,
        _ => return Ok(None),
    };
    let stage = prepared_directory(root);
    let trusted_stage = (|| -> Result<File> {
        let stage_guard = private.open_child_directory(&stage)?;
        private.check_tree(&stage)?;
        let current = root.join("current");
        private.pin_descendant_directory(&current.join("versions"))?;
        private.check_current_compatibility(&current)?;
        Ok(stage_guard)
    })();
    let decision = match trusted_stage {
        // The stage is pinned throughout verification. Prepared versioned
        // activation uses the separate, checked current/versions tree.
        Ok(_stage_guard) => prepared_stage::select_prepared_package(package, &stage, &receipt.sha256)?,
        Err(error) => prepared_stage::authenticated_fallback(package, &receipt.sha256, format!("Untrusted prepared state: {error:#}"))?,
    };
    Ok(Some(Candidate {
        decision,
        sha256: receipt.sha256,
        root: private,
        _packages: packages,
    }))
}

/// Recover a proven first-rename interruption before locator initialization.
///
/// The package lock, protected root, independently authenticated preparation
/// receipt, staged package/tree, and recorded directory identities must all
/// agree. A stale or incomplete record never authorizes restoring a backup.
pub fn recover(root: &Path) -> Result<bool> {
    recover_with_lock(root, package_lock)
}

/// Attempt the same recovery with one nonblocking package-lock attempt.
pub fn try_recover(root: &Path) -> Result<bool> {
    recover_with_lock(root, package_lock_once)
}

fn recover_with_lock<T>(root: &Path, lock: impl FnOnce(&Path) -> Result<T>) -> Result<bool> {
    if fs::symlink_metadata(root.join(BACKUP)).is_err() || fs::symlink_metadata(root.join("current")).is_ok() {
        return Ok(false);
    }
    let private = PrivateRoot::open(root)?;
    let _packages = private.open_child_directory(&root.join("packages"))?;
    let _lock = lock(root)?;
    let stage = prepared_directory(root);
    let previous = root.join(BACKUP);
    let current = root.join("current");
    let provenance = prepared_transaction::read_provenance(&private)?;
    let observe = || -> Result<RecoveryAction> {
        Ok(prepared_transaction::plan_recovery(
            provenance.as_ref(),
            prepared_transaction::directory_identity(&current)?,
            prepared_transaction::directory_identity(&previous)?,
            prepared_transaction::directory_identity(&stage)?,
        ))
    };
    match observe()? {
        RecoveryAction::Unchanged => return Ok(false),
        RecoveryAction::Ambiguous => bail!("Retained backup does not identify a recoverable transaction"),
        RecoveryAction::RestorePrevious => {}
    }
    let record = provenance.as_ref().context("Missing transaction provenance")?;
    let receipt = read_receipt(&private, &root.join(RECEIPT))?;
    if !receipt.sha256.eq_ignore_ascii_case(&record.package_sha256) {
        bail!("Preparation receipt does not match the transaction");
    }
    let package = root.join("packages").join(&receipt.package);
    package_name(root, &package)?;
    let _package = prepared_stage::verify_prepared_package(&package, &stage, &record.package_sha256)?;
    private.check_tree(&stage)?;
    private.check_current_compatibility(&previous)?;
    if observe()? != RecoveryAction::RestorePrevious {
        bail!("Transaction directories changed before recovery");
    }
    fs::rename(&previous, &current).context("Unable to restore the previous installation")?;
    Ok(true)
}

/// Recover a prepared swap before resolving the current application manifest.
pub fn recover_from_context(context: &LocationContext) -> Result<bool> {
    let root = match context {
        LocationContext::IAmUpdateExe => {
            let exe = std::env::current_exe()?;
            exe.parent().context("Updater executable has no parent")?.to_path_buf()
        }
        LocationContext::FromSpecifiedRootDir(root, packages) => {
            if packages.as_ref().is_some_and(|path| path != &root.join("packages")) {
                return Ok(false);
            }
            root.clone()
        }
        _ => return Ok(false),
    };
    recover(&root)
}

/// Remove a receipt after successful finalization. Caller holds the package lock.
pub fn remove_receipt(root: &Path) -> Result<()> {
    let path: PathBuf = root.join(RECEIPT);
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
