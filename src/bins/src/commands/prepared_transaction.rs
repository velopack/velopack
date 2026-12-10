//! Decisions for the opt-in prepared-update transaction.
//!
//! A decision is not authorization to rename a directory. The caller must
//! authenticate the provenance, validate the package and stage, and hold the
//! installation's update lock across observation and any subsequent rename.

use super::private_root::PrivateRoot;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
};

const RECORD: &str = ".velopack-transaction";
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const REPARSE_POINT: u32 = 0x400;

/// NTFS identity of a directory, obtained from an open, non-reparse handle.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryIdentity {
    pub volume: u32,
    pub file_index: u64,
}

/// The identities recorded before a prepared transaction starts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub version: u32,
    pub package_sha256: String,
    pub current: DirectoryIdentity,
    pub prepared: DirectoryIdentity,
}

impl Provenance {
    pub(crate) fn is_valid(&self) -> bool {
        self.version == 1
            && self.package_sha256.len() == 64
            && self.package_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            && self.current.volume == self.prepared.volume
            && self.current.file_index != 0
            && self.prepared.file_index != 0
            && self.current != self.prepared
    }
}

/// Read a directory's identity without following a reparse point.
pub(crate) fn directory_identity(path: &Path) -> Result<Option<DirectoryIdentity>> {
    let file = match OpenOptions::new()
        .read(true)
        // The caller holds the package lock and pins the trusted root; allowing
        // delete sharing lets the subsequent directory rename succeed.
        .share_mode(7)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_dir() || file.metadata()?.file_attributes() & REPARSE_POINT != 0 {
        bail!("Transaction path is not a normal directory: {:?}", path);
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
    Ok(Some(DirectoryIdentity {
        volume: info.dwVolumeSerialNumber,
        file_index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    }))
}

/// Read the protected on-disk record. No record means no recovery authority.
pub(crate) fn read_provenance(private: &PrivateRoot) -> Result<Option<Provenance>> {
    let path = private.path().join(RECORD);
    if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let file: File = private.open_child_file(&path)?;
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        bail!("Transaction record is too large");
    }
    let record: Provenance = serde_json::from_slice(&bytes).context("Invalid transaction record")?;
    if !record.is_valid() {
        bail!("Invalid transaction provenance");
    }
    Ok(Some(record))
}

/// Persist provenance before running hooks or renaming either tree.
///
/// The caller must hold the package lock, authenticate the package, and
/// validate both trees. Prior records are retained, never silently overwritten.
pub fn begin(private: &PrivateRoot, package_sha256: &str) -> Result<Provenance> {
    let root = private.path();
    let record = Provenance {
        version: 1,
        package_sha256: package_sha256.to_ascii_lowercase(),
        current: directory_identity(&root.join("current"))?.context("Current directory is missing")?,
        prepared: directory_identity(&root.join(".velopack-prepared"))?.context("Prepared directory is missing")?,
    };
    if !record.is_valid() {
        bail!("Cannot record invalid transaction provenance");
    }
    let path = root.join(RECORD);
    match read_provenance(private) {
        Ok(Some(existing)) if existing == record => return Ok(existing),
        Ok(None) => {}
        other => {
            if directory_identity(&root.join(".velopack-previous"))?.is_some() {
                bail!("A retained backup must be resolved before another transaction");
            }
            // Even an incomplete record is preserved. Its mere presence never
            // authorizes a restore.
            if let Err(error) = other {
                info!("Preserving an unusable transaction record: {error:#}");
            }
            let archived = root.join(format!(".velopack-transaction-{}", crate::shared::random_string(16)));
            fs::rename(&path, &archived).context("Unable to preserve an earlier transaction record")?;
        }
    }
    let data = serde_json::to_vec(&record)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(&path)?;
    file.write_all(&data)?;
    file.sync_all()?;
    Ok(record)
}

/// Preserve a retained backup before starting a later update. The caller must
/// hold the package lock and have verified a private root.
pub fn quarantine_previous(private: &PrivateRoot) -> Result<Option<std::path::PathBuf>> {
    let root = private.path();
    let previous = root.join(".velopack-previous");
    if directory_identity(&previous)?.is_none() {
        return Ok(None);
    }
    if directory_identity(&root.join("current"))?.is_none() {
        bail!("Cannot quarantine a backup when current is missing");
    }
    private.check_tree(&previous)?;
    let destination = root.join(format!(".velopack-quarantine-{}", crate::shared::random_string(16)));
    fs::rename(&previous, &destination).context("Unable to quarantine retained previous installation")?;
    Ok(Some(destination))
}

/// A lifecycle hook whose execution is recorded before launching it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookPhase {
    Obsolete,
    Updated,
}

impl HookPhase {
    fn file_name(self) -> &'static str {
        match self {
            Self::Obsolete => ".velopack-obsolete-claim",
            Self::Updated => ".velopack-updated-claim",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HookClaim {
    version: u32,
    directory: DirectoryIdentity,
}

/// Claim a hook for the current directory identity, returning false if it was
/// already claimed. Caller must hold the package lock and a verified root.
///
/// The claim is flushed before the caller starts the hook. A crash between
/// those events can skip the hook; rerunning a potentially partial hook is
/// unsafe. An unreadable or incomplete claim fails closed.
pub fn claim_hook(private: &PrivateRoot, phase: HookPhase) -> Result<bool> {
    let root = private.path();
    let directory = directory_identity(&root.join("current"))?.context("Current directory is missing")?;
    let path = root.join(phase.file_name());
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let file = private.open_child_file(&path)?;
            let mut bytes = Vec::new();
            file.take(4097).read_to_end(&mut bytes)?;
            if bytes.len() > 4096 {
                bail!("Hook claim is too large");
            }
            let claim: HookClaim = serde_json::from_slice(&bytes).context("Invalid hook claim")?;
            if claim.version != 1 || claim.directory.file_index == 0 {
                bail!("Invalid hook claim");
            }
            if claim.directory == directory {
                return Ok(false);
            }
            let saved = root.join(format!("{}-{}", phase.file_name(), crate::shared::random_string(16)));
            fs::rename(&path, &saved).context("Unable to preserve previous hook claim")?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let bytes = serde_json::to_vec(&HookClaim { version: 1, directory })?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(true)
}

/// The filesystem action supported by a locked, trusted observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryAction {
    /// There is nothing to restore. Never replace an existing current tree.
    Unchanged,
    /// Both retained directories match the same recorded transaction.
    RestorePrevious,
    /// A retained backup exists but cannot be proven to be the last current tree.
    Ambiguous,
}

/// Decide whether an interrupted first rename can be reversed.
///
/// The prepared directory must still have its recorded identity. If it was
/// already consumed, a later legacy update may have moved a newer `current`
/// away, so the retained backup must not be restored.
pub fn plan_recovery(
    provenance: Option<&Provenance>,
    current: Option<DirectoryIdentity>,
    previous: Option<DirectoryIdentity>,
    prepared: Option<DirectoryIdentity>,
) -> RecoveryAction {
    if current.is_some() || previous.is_none() {
        return RecoveryAction::Unchanged;
    }
    if provenance.is_some_and(|record| record.is_valid() && previous == Some(record.current) && prepared == Some(record.prepared)) {
        RecoveryAction::RestorePrevious
    } else {
        RecoveryAction::Ambiguous
    }
}
