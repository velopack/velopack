//! Strict, filesystem-only preparation of a Windows payload.
//!
//! The caller must authenticate the package, hold the update lock, and guarantee
//! exclusive control of the parent directory (including its ancestors) throughout
//! this operation. This function does not establish a cross-process trust boundary
//! for later activation.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
};
use zip::ZipArchive;

const MANIFEST: &str = "velopack.payload.v1.json";
const PREFIX: &str = "lib/app/";
const MAX_MANIFEST_SIZE: u64 = 16 * 1024 * 1024;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const REPARSE_POINT: u32 = 0x400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadManifest {
    version: u32,
    files: Vec<PayloadFile>,
}

#[derive(Deserialize)]
struct ManifestVersion {
    version: u32,
}

#[derive(Debug)]
struct UnsupportedManifest(&'static str);

impl std::fmt::Display for UnsupportedManifest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for UnsupportedManifest {}

#[derive(Debug)]
struct MalformedManifest(String);

impl std::fmt::Display for MalformedManifest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Malformed payload manifest: {}", self.0)
    }
}

impl std::error::Error for MalformedManifest {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadFile {
    path: String,
    sha256: String,
}

/// Evidence about the package read during preparation, not an authorization to
/// activate a persisted tree.
pub struct PreparationEvidence {
    /// SHA-256 of the full package bytes as read during preparation.
    pub package_sha256: String,
    /// Number of application files extracted.
    pub extracted_files: usize,
}

pub(crate) fn validate_components(path: &str) -> Result<()> {
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with('.')
            || part.ends_with(' ')
            || part.chars().any(|c| c < ' ' || "\\:*?\"<>|".contains(c))
        {
            bail!("Unsafe Windows archive path: {path}");
        }
        let device = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str())
            || ((device.starts_with("COM") || device.starts_with("LPT"))
                && matches!(
                    device.strip_prefix("COM").or_else(|| device.strip_prefix("LPT")),
                    Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
                ))
        {
            bail!("Reserved Windows archive path: {path}");
        }
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<&str> {
    let relative = path.strip_prefix(PREFIX).context("Not an application payload path")?;
    if relative.is_empty() || relative.ends_with("__symlink") {
        bail!("Empty or symlink payload path: {path}");
    }
    validate_components(relative)?;
    Ok(relative)
}

// Match the existing extractor's `_ExecutionStub.exe$` regex (where `.` is
// a wildcard), so a prepared tree cannot differ from a legacy extraction.
fn is_execution_stub(path: &str) -> bool {
    path.strip_suffix("exe")
        .and_then(|prefix| prefix.char_indices().next_back().map(|(index, _)| &prefix[..index]))
        .is_some_and(|prefix| prefix.ends_with("_ExecutionStub"))
}

struct PayloadPlan {
    payload: Vec<(usize, String)>,
    expected: HashMap<String, String>,
    updater_index: Option<usize>,
}

/// Extract a manifest-bearing package into a new directory without touching the
/// current installation. Unsupported archives return an error for legacy fallback.
///
/// `destination` must not exist, and its parent must be privately controlled by
/// the caller. The caller must not treat a successful return alone as proof that
/// the tree remains trustworthy after this process exits.
pub fn prepare_package(package: &Path, destination: &Path) -> Result<PreparationEvidence> {
    prepare_impl(package, destination, None, None)
}

/// Prepare only when the package bytes match an independently authenticated
/// SHA-256 supplied by the caller. A mismatched package is never extracted.
pub fn prepare_verified_package(package: &Path, destination: &Path, expected_package_sha256: &str) -> Result<PreparationEvidence> {
    prepare_impl(package, destination, Some(expected_package_sha256), None)
}

/// Prepare into a new directory created with a protected per-user DACL.
/// The caller must hold the update lock and retain the verified root guard.
pub fn prepare_verified_in_private_root(
    root: &super::private_root::PrivateRoot,
    package: &Path,
    destination: &Path,
    expected_package_sha256: &str,
) -> Result<PreparationEvidence> {
    prepare_impl(package, destination, Some(expected_package_sha256), Some(root))
}

fn open_package(package: &Path, expected_package_sha256: Option<&str>) -> Result<(ZipArchive<File>, String)> {
    // Deny writes/deletes to the package until its archive and digest have both
    // been read, so this evidence cannot describe different package bytes.
    let mut package_handle = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(package)?;
    if package_handle.metadata()?.file_attributes() & REPARSE_POINT != 0 {
        bail!("Package is a reparse point");
    }
    let mut package_hash = Sha256::new();
    let mut package_buffer = [0u8; 64 * 1024];
    loop {
        let count = package_handle.read(&mut package_buffer)?;
        if count == 0 {
            break;
        }
        package_hash.update(&package_buffer[..count]);
    }
    let package_sha256: String = package_hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if let Some(expected) = expected_package_sha256 {
        if expected.len() != 64 || !expected.bytes().all(|c| c.is_ascii_hexdigit()) || !package_sha256.eq_ignore_ascii_case(expected) {
            bail!("Package does not match the authenticated SHA-256");
        }
    }
    package_handle.seek(SeekFrom::Start(0))?;
    Ok((ZipArchive::new(package_handle)?, package_sha256))
}

fn scan_package(archive: &mut ZipArchive<File>) -> Result<PayloadPlan> {
    let mut manifest_index = None;
    let mut archive_names = HashSet::new();
    let mut names = HashSet::new();
    let mut payload = Vec::<(usize, String)>::new();
    let mut updater_index = None;

    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let name = entry.name()?.into_owned();
        let checked_name = if entry.is_dir() {
            name.strip_suffix('/').context("Invalid directory entry")?
        } else {
            &name
        };
        validate_components(checked_name)?;
        if !archive_names.insert(checked_name.to_lowercase()) {
            bail!("Duplicate Windows archive path: {name}");
        }
        if entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            bail!("Archive symlinks are not supported for preparation");
        }
        if name.ends_with("Squirrel.exe") && updater_index.is_none() {
            updater_index = Some(index);
        }
        if name == MANIFEST {
            if manifest_index.replace(index).is_some() || entry.is_dir() {
                bail!("Duplicate or invalid payload manifest");
            }
        }
        if entry.is_dir() && name == "lib/" {
            continue;
        }
        if !name.starts_with(PREFIX) {
            // Legacy extraction accepts arbitrary lib/<framework>/ paths. Refuse
            // unusual layouts rather than preparing a different set of files.
            if name.contains("lib/") || name.contains("lib\\") {
                bail!("Unsupported payload layout: {name}");
            }
            continue;
        }
        if entry.is_dir() {
            continue;
        }
        validate_path(&name)?;
        if !names.insert(name.to_lowercase()) {
            bail!("Duplicate payload path: {name}");
        }
        payload.push((index, name));
    }

    let index = manifest_index.ok_or(UnsupportedManifest("Payload manifest is missing"))?;
    let mut entry = archive.by_index(index)?;
    if entry.size() > MAX_MANIFEST_SIZE {
        return Err(MalformedManifest("Payload manifest is too large".into()).into());
    }
    let mut manifest_bytes = Vec::new();
    entry.by_ref().take(MAX_MANIFEST_SIZE + 1).read_to_end(&mut manifest_bytes)?;
    if manifest_bytes.len() as u64 > MAX_MANIFEST_SIZE {
        return Err(MalformedManifest("Payload manifest is too large".into()).into());
    }
    let version: ManifestVersion = serde_json::from_slice(&manifest_bytes).map_err(|error| MalformedManifest(error.to_string()))?;
    drop(entry);
    if version.version != 1 {
        return Err(UnsupportedManifest("Unsupported payload manifest version").into());
    }
    let manifest: PayloadManifest = serde_json::from_slice(&manifest_bytes).map_err(|error| MalformedManifest(error.to_string()))?;
    if manifest.version != 1 {
        return Err(MalformedManifest("Invalid payload manifest version".into()).into());
    }

    let mut expected = HashMap::new();
    for file in manifest.files {
        validate_path(&file.path).map_err(|error| MalformedManifest(error.to_string()))?;
        if file.sha256.len() != 64 || !file.sha256.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
            return Err(MalformedManifest("Invalid SHA-256 in payload manifest".into()).into());
        }
        if expected.insert(file.path, file.sha256).is_some() {
            return Err(MalformedManifest("Duplicate payload manifest path".into()).into());
        }
    }
    if expected.len() != payload.len() || !payload.iter().any(|(_, name)| name.eq_ignore_ascii_case("lib/app/sq.version")) {
        return Err(MalformedManifest("Payload manifest does not describe the complete application".into()).into());
    }
    for (_, name) in &payload {
        if !expected.contains_key(name) {
            return Err(MalformedManifest(format!("Payload entry missing from manifest: {name}")).into());
        }
    }
    Ok(PayloadPlan {
        payload,
        expected,
        updater_index,
    })
}

/// Keeps the authenticated package open without write or delete sharing.
/// This prevents the archive from being replaced while a caller considers
/// activation or legacy extraction. It does not protect the staging tree.
pub struct VerifiedPackage {
    _archive: ZipArchive<File>,
}

impl VerifiedPackage {
    /// Return the same pinned file handle for extraction; callers must seek it
    /// as needed rather than reopening the package by its potentially changed path.
    pub fn into_file(self) -> File {
        self._archive.into_inner()
    }
}

/// Result of selecting a prepared tree for an authenticated package.
pub enum PreparedDecision {
    /// The tree matched. The caller must still protect it through activation.
    Ready(VerifiedPackage),
    /// The tree is unusable, but the authenticated package remains pinned.
    LegacyFallback {
        /// Diagnostic explanation for rejecting the tree.
        reason: String,
        /// Guard on the authenticated package. Keep it alive during extraction.
        package: VerifiedPackage,
    },
}

/// Verify an isolated prepared tree against an independently authenticated
/// package digest and its payload manifest, without decompressing payload files.
///
/// The caller must hold the update lock and protect the root, all ancestors,
/// and the staging tree against less-trusted writers for the entire check *and*
/// subsequent activation. The caller must also establish that a trusted,
/// completed preparation already checked every archive payload hash for this
/// exact package digest. Merely authenticating a package does not prove that
/// its manifest describes its payload. The returned guard pins only the package, not the
/// stage. Open staged-file handles cannot be retained across the Windows
/// directory rename; hashes alone are not a protection against later writes.
/// A failure must not trigger legacy extraction from an unauthenticated package.
pub fn verify_prepared_package(package: &Path, destination: &Path, expected_package_sha256: &str) -> Result<VerifiedPackage> {
    let (mut archive, _) = open_package(package, Some(expected_package_sha256))?;
    let plan = scan_package(&mut archive)?;
    verify_tree(&plan, destination)?;
    Ok(VerifiedPackage { _archive: archive })
}

/// Choose prepared activation or legacy extraction after authenticating the
/// package. Digest and unsafe or invalid archive failures are errors, never
/// fallback. A missing, unsupported, or malformed manifest, or a missing,
/// incomplete, or altered tree selects legacy extraction,
/// keeping the authenticated package handle open in the returned decision.
///
/// The same directory-trust and locking preconditions as
/// [`verify_prepared_package`] apply. This function is not itself an updater.
pub fn select_prepared_package(package: &Path, destination: &Path, expected_package_sha256: &str) -> Result<PreparedDecision> {
    let (mut archive, _) = open_package(package, Some(expected_package_sha256))?;
    let plan = match scan_package(&mut archive) {
        Ok(plan) => plan,
        Err(error) if error.downcast_ref::<UnsupportedManifest>().is_some() || error.downcast_ref::<MalformedManifest>().is_some() => {
            return Ok(PreparedDecision::LegacyFallback {
                reason: error.to_string(),
                package: VerifiedPackage { _archive: archive },
            });
        }
        Err(error) => return Err(error),
    };
    let result = verify_tree(&plan, destination);
    let package = VerifiedPackage { _archive: archive };
    match result {
        Ok(()) => Ok(PreparedDecision::Ready(package)),
        Err(error) => Ok(PreparedDecision::LegacyFallback {
            reason: format!("{error:#}"),
            package,
        }),
    }
}

/// Authenticate an archive for ordinary extraction without inspecting an
/// untrusted stage. Unsafe archive structures still fail rather than falling
/// back, and the returned package remains pinned against writes and deletion.
pub(crate) fn authenticated_fallback(package: &Path, expected_package_sha256: &str, reason: String) -> Result<PreparedDecision> {
    let (mut archive, _) = open_package(package, Some(expected_package_sha256))?;
    let reason = match scan_package(&mut archive) {
        Ok(_) => reason,
        Err(error) if error.downcast_ref::<UnsupportedManifest>().is_some() || error.downcast_ref::<MalformedManifest>().is_some() => {
            format!("{reason}; {error:#}")
        }
        Err(error) => return Err(error),
    };
    Ok(PreparedDecision::LegacyFallback {
        reason,
        package: VerifiedPackage { _archive: archive },
    })
}

fn verify_tree(plan: &PayloadPlan, destination: &Path) -> Result<()> {
    let mut expected_files = HashMap::new();
    let mut expected_dirs = HashSet::new();
    for (index, name) in &plan.payload {
        let relative = validate_path(name)?;
        if Some(*index) == plan.updater_index || is_execution_stub(relative) {
            continue;
        }
        let key = relative.to_lowercase();
        if expected_files.insert(key, plan.expected[name].as_str()).is_some() {
            bail!("Duplicate staged path: {relative}");
        }
        let mut parent = Path::new(relative).parent();
        while let Some(dir) = parent {
            if dir.as_os_str().is_empty() {
                break;
            }
            expected_dirs.insert(dir.to_string_lossy().replace('\\', "/").to_lowercase());
            parent = dir.parent();
        }
    }

    let metadata = fs::symlink_metadata(destination)?;
    if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
        bail!("Prepared root is not a normal directory");
    }
    let mut pending = vec![destination.to_path_buf()];
    let mut seen = HashSet::new();
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir)? {
            let path = item?.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_attributes() & REPARSE_POINT != 0 {
                bail!("Reparse point in prepared tree: {:?}", path);
            }
            let relative = path
                .strip_prefix(destination)?
                .to_str()
                .context("Non-Unicode prepared path")?
                .replace('\\', "/");
            validate_path(&format!("{PREFIX}{relative}"))?;
            let key = relative.to_lowercase();
            if metadata.is_dir() {
                if !expected_dirs.contains(&key) {
                    bail!("Unexpected prepared directory: {relative}");
                }
                pending.push(path);
                continue;
            }
            if !metadata.is_file() || !seen.insert(key.clone()) {
                bail!("Invalid or duplicate prepared file: {relative}");
            }
            let expected = expected_files.get(&key).context("Unexpected prepared file")?;
            let mut file = OpenOptions::new().read(true).share_mode(1).custom_flags(OPEN_REPARSE_POINT).open(&path)?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
            if info.dwFileAttributes & REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
                bail!("Prepared file is a reparse point or has unexpected hard links: {relative}");
            }
            let mut hash = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
            }
            let actual: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
            if actual.as_str() != *expected {
                bail!("Prepared file hash mismatch: {relative}");
            }
        }
    }
    if seen.len() != expected_files.len() {
        bail!("Prepared tree is incomplete");
    }
    Ok(())
}

fn prepare_impl(
    package: &Path,
    destination: &Path,
    expected_package_sha256: Option<&str>,
    private_root: Option<&super::private_root::PrivateRoot>,
) -> Result<PreparationEvidence> {
    let (mut archive, package_sha256) = open_package(package, expected_package_sha256)?;
    let PayloadPlan {
        payload,
        expected,
        updater_index,
    } = scan_package(&mut archive)?;
    if let Some(root) = private_root {
        root.create_directory(destination)?;
    } else {
        fs::create_dir(destination).context("Prepared directory must not already exist")?;
    }
    let result = (|| {
        let mut extracted_files = 0;
        for (index, name) in payload {
            let relative = validate_path(&name)?;
            let skip = Some(index) == updater_index || is_execution_stub(relative);
            let mut input = archive.by_index(index)?;
            let output_path: PathBuf = destination.join(relative.replace('/', "\\"));
            let mut output = if skip {
                None
            } else {
                fs::create_dir_all(output_path.parent().context("Payload path has no parent")?)?;
                Some(OpenOptions::new().write(true).create_new(true).open(output_path)?)
            };
            let mut hash = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = input.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
                if let Some(output) = output.as_mut() {
                    output.write_all(&buffer[..count])?;
                }
            }
            let actual: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
            if actual != expected[&name] {
                bail!("Payload hash mismatch: {name}");
            }
            if !skip {
                extracted_files += 1;
            }
        }
        Ok(PreparationEvidence {
            package_sha256,
            extracted_files,
        })
    })();

    if result.is_err() {
        // The parent is required to be private; never remove a pre-existing directory.
        let _ = fs::remove_dir_all(destination);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn write_archive(path: &Path, payload_path: &str, manifest: Option<&str>) -> String {
        let mut archive = ZipWriter::new(File::create(path).unwrap());
        archive.start_file(payload_path, SimpleFileOptions::default()).unwrap();
        archive.write_all(b"payload").unwrap();
        if let Some(manifest) = manifest {
            archive.start_file(MANIFEST, SimpleFileOptions::default()).unwrap();
            archive.write_all(manifest.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        Sha256::digest(fs::read(path).unwrap()).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn authenticated_fallback_pins_safe_packages_with_or_without_a_usable_manifest() {
        let payload_hash: String = Sha256::digest(b"payload").iter().map(|byte| format!("{byte:02x}")).collect();
        let valid = format!(r#"{{"version":1,"files":[{{"path":"lib/app/content.bin","sha256":"{payload_hash}"}}]}}"#);
        for manifest in [Some(valid.as_str()), None, Some("{")] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("package.nupkg");
            let digest = write_archive(&path, "lib/app/content.bin", manifest);

            let decision = authenticated_fallback(&path, &digest, "untrusted stage".into()).unwrap();
            let PreparedDecision::LegacyFallback { reason, package } = decision else {
                panic!("untrusted stage must not be selected");
            };
            assert!(reason.contains("untrusted stage"));
            assert!(OpenOptions::new().write(true).open(&path).is_err());
            assert!(fs::rename(&path, root.path().join("renamed.nupkg")).is_err());
            drop(package);
            assert!(OpenOptions::new().write(true).open(&path).is_ok());
        }
    }

    #[test]
    fn authenticated_fallback_rejects_bad_digests_and_unsafe_archives() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("package.nupkg");
        let digest = write_archive(&path, "lib/app/../outside.bin", None);

        assert!(authenticated_fallback(&path, &digest, "untrusted stage".into()).is_err());
        assert!(authenticated_fallback(&path, &"0".repeat(64), "untrusted stage".into()).is_err());
        assert!(!root.path().join("outside.bin").exists());
    }
}
