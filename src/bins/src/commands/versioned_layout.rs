//! Windows installation layout with a stable launcher and immutable app versions.
//!
//! The compatibility path current/<mainExe> remains stable for shortcuts. Its
//! execution stub forwards to Update.exe start; the updater resolves a small
//! atomic selection record and launches a complete directory under
//! current/versions/<semver>. Non-Windows layouts do not use this module.

use anyhow::{bail, Context, Result};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use velopack::bundle::{read_manifest_from_string, BundleZip, Manifest};

const CURRENT: &str = "current";
const VERSIONS: &str = "versions";
const ACTIVE: &str = ".velopack-active";
const PREVIOUS: &str = ".velopack-active.previous";
const LAUNCHER: &str = ".velopack-launcher";
const COMPLETE: &str = ".velopack-complete";

/// Stable points at which tests may inject deterministic write failures.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutCheckpoint {
    BeforeLegacySnapshot,
    AfterLegacySnapshot,
    BeforeVersionPromotion,
    AfterVersionPromotion,
    BeforePreviousSelectionWrite,
    AfterPreviousSelectionFlush,
    AfterPreviousSelectionCommit,
    BeforeActiveSelectionWrite,
    AfterActiveSelectionFlush,
    AfterActiveSelectionCommit,
    BeforeLauncherReceiptWrite,
    AfterLauncherReceiptFlush,
    AfterLauncherReceiptCommit,
    BeforeLauncherReplacement,
    AfterLauncherReplacement,
}

fn checkpoint(observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>, point: LayoutCheckpoint) -> Result<()> {
    observer(point)
}

fn current_dir(root: &Path) -> PathBuf {
    root.join(CURRENT)
}
fn versions_dir(root: &Path) -> PathBuf {
    current_dir(root).join(VERSIONS)
}
fn version_path(root: &Path, version: &Version) -> PathBuf {
    versions_dir(root).join(version.to_string())
}

fn is_safe_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.file_attributes() & 0x400 == 0)
}

fn safe_exe_name(value: &str) -> bool {
    let mut components = Path::new(value).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn parse_version(value: &str) -> Result<Version> {
    let version = Version::parse(value).context("Invalid version in activation record")?;
    if version.to_string() != value {
        bail!("Non-canonical version in activation record");
    }
    Ok(version)
}

fn read_manifest(path: &Path) -> Result<Manifest> {
    read_manifest_from_string(&fs::read_to_string(path)?).map_err(Into::into)
}

fn valid_version_dir(root: &Path, version: &Version) -> Result<Option<PathBuf>> {
    let directory = version_path(root, version);
    let Ok(directory_metadata) = fs::symlink_metadata(&directory) else {
        return Ok(None);
    };
    if !directory_metadata.is_dir() || directory_metadata.file_attributes() & 0x400 != 0 {
        return Ok(None);
    }
    let marker_path = directory.join(COMPLETE);
    if !is_safe_file(&marker_path) {
        return Ok(None);
    }
    let marker = match fs::read_to_string(marker_path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let expected_version = version.to_string();
    if marker.lines().next().map(str::trim) != Some(expected_version.as_str()) {
        return Ok(None);
    }
    if marker.lines().nth(1).is_some_and(|digest| {
        let digest = digest.trim();
        digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit())
    }) {
        return Ok(None);
    }
    let manifest_path = directory.join("sq.version");
    if !is_safe_file(&manifest_path) {
        return Ok(None);
    }
    let manifest = match read_manifest(&manifest_path) {
        Ok(manifest) => manifest,
        Err(_) => return Ok(None),
    };
    let main_exe_path = directory.join(&manifest.main_exe);
    if manifest.version != *version || !safe_exe_name(&manifest.main_exe) || !is_safe_file(&main_exe_path) {
        return Ok(None);
    }
    Ok(Some(directory))
}

/// Resolve the active version, falling back only to a separately persisted
/// previous selection whose complete version directory and manifest validate.
pub fn resolve_active_version(root: &Path) -> Result<Option<PathBuf>> {
    let current = current_dir(root);
    let has_selection_records = [ACTIVE, PREVIOUS].iter().any(|name| fs::symlink_metadata(current.join(name)).is_ok());
    for name in [ACTIVE, PREVIOUS] {
        let path = current.join(name);
        let Ok(value) = fs::read_to_string(path) else { continue };
        let Ok(version) = parse_version(value.trim()) else { continue };
        if let Ok(Some(directory)) = valid_version_dir(root, &version) {
            return Ok(Some(directory));
        }
    }

    // A legacy tree has no selection records yet; a pre-materialized target
    // must not be mistaken for the running version before migration commits.
    if !has_selection_records {
        return Ok(None);
    }

    // If both records are damaged, choose only a fully verified immutable
    // version. This is a last-resort recovery route, never a partial stage.
    let Ok(entries) = fs::read_dir(versions_dir(root)) else {
        return Ok(None);
    };
    let mut latest: Option<(Version, PathBuf)> = None;
    for entry in entries.flatten() {
        let Some(value) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(version) = parse_version(&value) else { continue };
        let Ok(Some(directory)) = valid_version_dir(root, &version) else {
            continue;
        };
        if latest.as_ref().map_or(true, |(current_version, _)| version > *current_version) {
            latest = Some((version, directory));
        }
    }
    Ok(latest.map(|(_, directory)| directory))
}

/// Stable launcher path used for new managed shortcuts. Existing shortcut paths
/// are intentionally not enumerated or rewritten during migration.
pub fn stable_launcher_path(root: &Path, fallback_exe_name: &str) -> PathBuf {
    if let Ok(value) = fs::read_to_string(current_dir(root).join(LAUNCHER)) {
        if let Some(name) = value.lines().next().filter(|name| safe_exe_name(name)) {
            let path = current_dir(root).join(name);
            if is_safe_file(&path) {
                return path;
            }
        }
    }
    current_dir(root).join(fallback_exe_name)
}

/// Whether the installed stable launcher matches its persisted digest.
pub fn has_verified_launcher(root: &Path) -> bool {
    let Ok(value) = fs::read_to_string(current_dir(root).join(LAUNCHER)) else {
        return false;
    };
    let mut lines = value.lines();
    let Some(name) = lines.next().filter(|name| safe_exe_name(name)) else {
        return false;
    };
    let Some(digest) = lines.next() else { return false };
    if lines.next().is_some() || digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    let launcher = current_dir(root).join(name);
    is_safe_file(&launcher) && hash_file(&launcher).is_ok_and(|actual| actual.eq_ignore_ascii_case(digest))
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut sha = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
    }
    Ok(hex(&sha.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(DIGITS[(byte >> 4) as usize] as char);
        result.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    result
}

fn random_suffix() -> String {
    crate::shared::random_string(16)
}

fn atomic_write(
    path: &Path,
    contents: &[u8],
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
    flushed: LayoutCheckpoint,
    committed: LayoutCheckpoint,
) -> Result<()> {
    let parent = path.parent().context("Activation record has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".velopack-write-{}", random_suffix()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        checkpoint(observer, flushed)?;
        drop(file);
        fs::rename(&temporary, path).with_context(|| format!("Unable to atomically replace {:?}", path))?;
        checkpoint(observer, committed)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn read_valid_selection(root: &Path, name: &str) -> Option<String> {
    let value = fs::read_to_string(current_dir(root).join(name)).ok()?;
    let version = parse_version(value.trim()).ok()?;
    valid_version_dir(root, &version).ok().flatten()?;
    Some(version.to_string())
}

fn write_initial_selection(root: &Path, version: &Version, observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>) -> Result<()> {
    let value = version.to_string();
    checkpoint(observer, LayoutCheckpoint::BeforePreviousSelectionWrite)?;
    atomic_write(
        &current_dir(root).join(PREVIOUS),
        value.as_bytes(),
        observer,
        LayoutCheckpoint::AfterPreviousSelectionFlush,
        LayoutCheckpoint::AfterPreviousSelectionCommit,
    )?;
    checkpoint(observer, LayoutCheckpoint::BeforeActiveSelectionWrite)?;
    atomic_write(
        &current_dir(root).join(ACTIVE),
        value.as_bytes(),
        observer,
        LayoutCheckpoint::AfterActiveSelectionFlush,
        LayoutCheckpoint::AfterActiveSelectionCommit,
    )
}

/// Atomically select an already complete immutable version. The old selection
/// is committed to the recovery record before the active filename is replaced.
#[doc(hidden)]
pub fn activate_version_with_observer(root: &Path, version: &Version, observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>) -> Result<()> {
    if valid_version_dir(root, version)?.is_none() {
        bail!("Refusing to select an incomplete version {}", version);
    }
    let active_record = read_valid_selection(root, ACTIVE);
    if active_record.as_deref() == Some(version.to_string().as_str()) {
        return Ok(());
    }
    let previous = active_record
        .or_else(|| read_valid_selection(root, PREVIOUS))
        .or_else(|| {
            resolve_active_version(root)
                .ok()
                .flatten()
                .and_then(|directory| read_manifest(&directory.join("sq.version")).ok())
                .map(|manifest| manifest.version.to_string())
        })
        .unwrap_or_else(|| version.to_string());
    checkpoint(observer, LayoutCheckpoint::BeforePreviousSelectionWrite)?;
    atomic_write(
        &current_dir(root).join(PREVIOUS),
        previous.as_bytes(),
        observer,
        LayoutCheckpoint::AfterPreviousSelectionFlush,
        LayoutCheckpoint::AfterPreviousSelectionCommit,
    )?;
    checkpoint(observer, LayoutCheckpoint::BeforeActiveSelectionWrite)?;
    atomic_write(
        &current_dir(root).join(ACTIVE),
        version.to_string().as_bytes(),
        observer,
        LayoutCheckpoint::AfterActiveSelectionFlush,
        LayoutCheckpoint::AfterActiveSelectionCommit,
    )
}

/// Production wrapper for the selection transaction.
pub fn activate_version(root: &Path, version: &Version) -> Result<()> {
    activate_version_with_observer(root, version, &mut |_| Ok(()))
}

fn relative_path(from: &Path, to: &Path) -> Result<PathBuf> {
    let from_components: Vec<_> = from.components().collect();
    let to_components: Vec<_> = to.components().collect();
    let common = from_components
        .iter()
        .zip(&to_components)
        .take_while(|(left, right)| left == right)
        .count();
    if common < 2 {
        bail!("Unable to rebase an application symlink across different volumes");
    }
    let mut relative = PathBuf::new();
    for component in &from_components[common..] {
        match component {
            Component::Normal(_) | Component::ParentDir => relative.push(".."),
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => bail!("Unexpected root in application symlink path"),
        }
    }
    for component in &to_components[common..] {
        relative.push(component.as_os_str());
    }
    Ok(relative)
}

fn copy_symlink(source_path: &Path, destination_path: &Path, source_root: &Path, final_root: &Path) -> Result<()> {
    let link_target = fs::read_link(source_path)?;
    let resolved_target = if link_target.is_absolute() {
        link_target.clone()
    } else {
        source_path.parent().context("Application symlink has no parent")?.join(&link_target)
    };
    let canonical_target = resolved_target
        .canonicalize()
        .with_context(|| format!("Unable to resolve application symlink {:?}", source_path))?;
    let target_metadata = fs::metadata(&canonical_target)?;
    let final_target = if let Ok(relative_target) = canonical_target.strip_prefix(source_root) {
        let final_link_parent = final_root
            .join(source_path.strip_prefix(source_root)?)
            .parent()
            .context("Application symlink has no destination parent")?
            .to_path_buf();
        let final_target = final_root.join(relative_target);
        relative_path(&final_link_parent, &final_target)?
    } else {
        canonical_target
    };
    if target_metadata.is_dir() {
        std::os::windows::fs::symlink_dir(&final_target, destination_path)?;
    } else if target_metadata.is_file() {
        std::os::windows::fs::symlink_file(&final_target, destination_path)?;
    } else {
        bail!("Unsupported application symlink target: {:?}", source_path);
    }
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path, root_copy: bool, source_root: &Path, final_root: &Path) -> Result<()> {
    let source_metadata = fs::symlink_metadata(source)?;
    if !source_metadata.is_dir() || source_metadata.file_attributes() & 0x400 != 0 {
        bail!("Application payload root is not a regular directory: {:?}", source);
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let name = entry.file_name();
        if root_copy && (name == VERSIONS || name == ACTIVE || name == PREVIOUS || name == LAUNCHER || name == COMPLETE) {
            continue;
        }
        let metadata = fs::symlink_metadata(&source_path)?;
        let destination_path = destination.join(&name);
        if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0 {
            copy_symlink(&source_path, &destination_path, source_root, final_root)?;
        } else if metadata.is_dir() {
            copy_tree(&source_path, &destination_path, false, source_root, final_root)?;
        } else if metadata.is_file() {
            let mut input = File::open(&source_path)?;
            let mut output = OpenOptions::new().write(true).create_new(true).open(&destination_path)?;
            std::io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            fs::set_permissions(&destination_path, metadata.permissions())?;
        } else {
            bail!("Unsupported file type in versioned migration: {:?}", source_path);
        }
    }
    Ok(())
}

fn verify_tree(directory: &Path, version: &Version, main_exe: &str) -> Result<()> {
    if !safe_exe_name(main_exe) {
        bail!("Main executable must be a single file name for stable-launcher layout");
    }
    let manifest = read_manifest(&directory.join("sq.version"))?;
    if manifest.version != *version || manifest.main_exe != main_exe || !directory.join(main_exe).is_file() {
        bail!("Version directory does not contain its expected manifest and main executable");
    }
    Ok(())
}

fn prepare_version_directory(
    root: &Path,
    source: &Path,
    version: &Version,
    main_exe: &str,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
    root_copy: bool,
) -> Result<PathBuf> {
    prepare_version_directory_verified(root, source, version, main_exe, observer, root_copy, None, None)
}

fn prepare_version_directory_verified(
    root: &Path,
    source: &Path,
    version: &Version,
    main_exe: &str,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
    root_copy: bool,
    package_sha256: Option<&str>,
    mut verify_staged: Option<&mut dyn FnMut(&Path) -> Result<()>>,
) -> Result<PathBuf> {
    let final_path = version_path(root, version);
    if let Some(existing) = valid_version_dir(root, version)? {
        if let Some(expected_digest) = package_sha256 {
            if version_package_digest(root, version)?.as_deref() != Some(expected_digest.to_ascii_lowercase().as_str()) {
                bail!("An existing immutable version does not match the prepared package digest");
            }
        } else if !root_copy {
            bail!("Refusing to reuse an immutable version without matching package identity");
        }
        if let Some(verify) = verify_staged.as_deref_mut() {
            verify(&existing)?;
        }
        return Ok(existing);
    }
    if fs::symlink_metadata(&final_path).is_ok() {
        bail!("An incomplete or conflicting version directory already exists: {:?}", final_path);
    }
    if let Some(digest) = package_sha256 {
        if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
            bail!("Prepared package digest is not a SHA-256 value");
        }
    }
    let parent = versions_dir(root);
    fs::create_dir_all(&parent)?;
    let stage = parent.join(format!(".stage-{}-{}", version, random_suffix()));
    let result = (|| {
        checkpoint(observer, LayoutCheckpoint::BeforeLegacySnapshot)?;
        let source_metadata = fs::symlink_metadata(source)?;
        if !source_metadata.is_dir() || source_metadata.file_attributes() & 0x400 != 0 {
            bail!("Application payload root is not a regular directory: {:?}", source);
        }
        let source_root = source.canonicalize()?;
        copy_tree(&source_root, &stage, root_copy, &source_root, &final_path)?;
        verify_tree(&stage, version, main_exe)?;
        if let Some(verify) = verify_staged.as_deref_mut() {
            verify(&stage)?;
        }
        let mut complete = OpenOptions::new().write(true).create_new(true).open(stage.join(COMPLETE))?;
        writeln!(complete, "{version}")?;
        if let Some(digest) = package_sha256 {
            writeln!(complete, "{}", digest.to_ascii_lowercase())?;
        }
        complete.sync_all()?;
        drop(complete);
        checkpoint(observer, LayoutCheckpoint::AfterLegacySnapshot)?;
        checkpoint(observer, LayoutCheckpoint::BeforeVersionPromotion)?;
        fs::rename(&stage, &final_path).with_context(|| format!("Unable to promote complete version {}", version))?;
        checkpoint(observer, LayoutCheckpoint::AfterVersionPromotion)?;
        Ok(final_path.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

/// Return the package digest recorded for a prepared immutable version.
#[doc(hidden)]
pub fn version_package_digest(root: &Path, version: &Version) -> Result<Option<String>> {
    let Some(directory) = valid_version_dir(root, version)? else {
        return Ok(None);
    };
    let marker = fs::read_to_string(directory.join(COMPLETE))?;
    let Some(digest) = marker.lines().nth(1).map(str::trim) else {
        return Ok(None);
    };
    if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    Ok(Some(digest.to_ascii_lowercase()))
}

/// Materialize a verified package tree as an immutable version without selecting it.
/// The verifier runs against the copied staging directory before its completion
/// marker is flushed and the directory is promoted.
#[doc(hidden)]
pub fn prepare_versioned_update_with_observer(
    root: &Path,
    source: &Path,
    package_sha256: &str,
    verifier: &mut dyn FnMut(&Path) -> Result<()>,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    let manifest = read_manifest(&source.join("sq.version"))?;
    if !safe_exe_name(&manifest.main_exe) {
        bail!("Main executable must be a single file name for stable-launcher layout");
    }
    prepare_version_directory_verified(
        root,
        source,
        &manifest.version,
        &manifest.main_exe,
        observer,
        false,
        Some(package_sha256),
        Some(verifier),
    )
}

/// Select a prepared immutable version only when its completion marker binds it
/// to the same authenticated package that was verified during preparation.
#[doc(hidden)]
pub fn activate_prepared_version_with_observer(
    root: &Path,
    version: &Version,
    package_sha256: &str,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    if valid_version_dir(root, version)?.is_none()
        || version_package_digest(root, version)?.as_deref() != Some(package_sha256.to_ascii_lowercase().as_str())
    {
        bail!("Prepared immutable version is missing or does not match its authenticated package");
    }
    activate_version_with_observer(root, version, observer)?;
    Ok(version_path(root, version))
}

/// Verify and snapshot a legacy current tree before the caller commits activation.
#[doc(hidden)]
pub fn snapshot_legacy_verified_with_observer(
    root: &Path,
    manifest: &Manifest,
    verifier: &mut dyn FnMut(&Path) -> Result<()>,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    if !safe_exe_name(&manifest.main_exe) {
        bail!("Main executable must be a single file name for stable-launcher layout");
    }
    prepare_version_directory_verified(
        root,
        &current_dir(root),
        &manifest.version,
        &manifest.main_exe,
        observer,
        true,
        None,
        Some(verifier),
    )
}

/// Copy a legacy current tree into a new immutable version directory.
#[doc(hidden)]
pub fn snapshot_legacy_with_observer(
    root: &Path,
    version: &Version,
    main_exe: &str,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    prepare_version_directory(root, &current_dir(root), version, main_exe, observer, true)
}

fn install_launcher(
    root: &Path,
    launcher_name: &str,
    bundle: &BundleZip<'_>,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<()> {
    if !safe_exe_name(launcher_name) {
        bail!("Stable launcher name must be a single file name");
    }
    let current = current_dir(root);
    let target = current.join(launcher_name);
    let temporary = current.join(format!(".launcher-{}.tmp", random_suffix()));
    let result = (|| {
        if !bundle.extract_first_execution_stub_to_path(&temporary)? {
            bail!("The authenticated package has no execution stub; stable-launcher migration is unavailable");
        }
        checkpoint(observer, LayoutCheckpoint::BeforeLauncherReplacement)?;
        fs::rename(&temporary, &target).with_context(|| format!("Unable to install stable launcher at {:?}", target))?;
        checkpoint(observer, LayoutCheckpoint::AfterLauncherReplacement)?;
        let receipt = format!("{launcher_name}\n{}\n", hash_file(&target)?);
        checkpoint(observer, LayoutCheckpoint::BeforeLauncherReceiptWrite)?;
        atomic_write(
            &current.join(LAUNCHER),
            receipt.as_bytes(),
            observer,
            LayoutCheckpoint::AfterLauncherReceiptFlush,
            LayoutCheckpoint::AfterLauncherReceiptCommit,
        )?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn cleanup_legacy_current(root: &Path, launcher_name: &str) {
    let current = current_dir(root);
    let launcher = current.join(launcher_name);
    if let Ok(entries) = fs::read_dir(&current) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path == launcher
                || entry.file_name() == VERSIONS
                || entry.file_name() == ACTIVE
                || entry.file_name() == PREVIOUS
                || entry.file_name() == LAUNCHER
            {
                continue;
            }
            let result = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            if let Err(error) = result {
                warn!("Keeping legacy payload {:?}: {}", path, error);
            }
        }
    }
}

/// Read the manifest of the currently selected app version, or the legacy current tree.
#[doc(hidden)]
pub fn active_manifest(root: &Path) -> Result<Option<Manifest>> {
    let directory = resolve_active_version(root)?.unwrap_or_else(|| current_dir(root));
    let path = directory.join("sq.version");
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(read_manifest(&path)?))
}

/// Whether this root contains a committed versioned layout.
pub fn has_versioned_layout(root: &Path) -> bool {
    [ACTIVE, PREVIOUS, LAUNCHER]
        .iter()
        .any(|name| fs::symlink_metadata(current_dir(root).join(name)).is_ok())
}

/// Whether the package and manifests can use stable-launcher versioned activation.
pub fn supports_application(root: &Path, old: &Manifest, target: &Manifest, bundle: &BundleZip<'_>) -> bool {
    if !safe_exe_name(&old.main_exe) || !safe_exe_name(&target.main_exe) {
        return false;
    }
    if has_versioned_layout(root) {
        resolve_active_version(root).ok().flatten().is_some() && (bundle.has_execution_stub() || has_verified_launcher(root))
    } else {
        bundle.has_execution_stub()
    }
}
/// Initialize a new Windows install in a versioned layout. Returns `Ok(false)`
/// when the package has no execution stub, leaving the original layout intact.
pub fn initialize_install(root: &Path, manifest: &Manifest, source: &Path, bundle: &BundleZip<'_>) -> Result<bool> {
    if !safe_exe_name(&manifest.main_exe) || !bundle.has_execution_stub() {
        return Ok(false);
    }
    let mut noop = |_| Ok(());
    prepare_version_directory(root, source, &manifest.version, &manifest.main_exe, &mut noop, true)?;
    write_initial_selection(root, &manifest.version, &mut noop)?;
    install_launcher(root, &manifest.main_exe, bundle, &mut noop)?;
    if valid_version_dir(root, &manifest.version)?.is_none() || !has_verified_launcher(root) {
        bail!("Versioned install did not establish a complete version and stable launcher");
    }
    cleanup_legacy_current(root, &manifest.main_exe);
    Ok(true)
}

/// Prepare an immutable version from an extracted/prepared tree, initialize or
/// repair the stable launcher, then atomically select the target version.
#[doc(hidden)]
pub fn activate_update_with_observer(
    root: &Path,
    source: &Path,
    old_manifest: &Manifest,
    target_manifest: &Manifest,
    bundle: &BundleZip<'_>,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    activate_update_internal(root, source, old_manifest, target_manifest, bundle, None, observer)
}

/// Activate a target that was fully materialized and package-verified before restart.
#[doc(hidden)]
pub fn activate_prepared_update_with_observer(
    root: &Path,
    source: &Path,
    old_manifest: &Manifest,
    target_manifest: &Manifest,
    bundle: &BundleZip<'_>,
    package_sha256: &str,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    activate_update_internal(root, source, old_manifest, target_manifest, bundle, Some(package_sha256), observer)
}

fn activate_update_internal(
    root: &Path,
    source: &Path,
    old_manifest: &Manifest,
    target_manifest: &Manifest,
    bundle: &BundleZip<'_>,
    prepared_package_sha256: Option<&str>,
    observer: &mut dyn FnMut(LayoutCheckpoint) -> Result<()>,
) -> Result<PathBuf> {
    if !safe_exe_name(&old_manifest.main_exe) || !safe_exe_name(&target_manifest.main_exe) {
        bail!("Versioned layout requires single-file main executable names");
    }
    if !bundle.has_execution_stub() && !has_verified_launcher(root) {
        bail!("The update package has no execution stub and the installed launcher cannot be verified");
    }
    let current = current_dir(root);
    fs::create_dir_all(&current)?;
    let active_dir = resolve_active_version(root)?;
    let launcher_name = if has_verified_launcher(root) {
        fs::read_to_string(current.join(LAUNCHER))
            .ok()
            .and_then(|value| value.lines().next().map(str::to_owned))
            .filter(|value| safe_exe_name(value))
            .unwrap_or_else(|| old_manifest.main_exe.clone())
    } else {
        old_manifest.main_exe.clone()
    };
    let migrating_legacy = active_dir.is_none();

    if migrating_legacy {
        if !current.join("sq.version").is_file() {
            bail!("Legacy current installation has no manifest to snapshot");
        }
        let parsed_old = read_manifest(&current.join("sq.version"))?;
        snapshot_legacy_with_observer(root, &parsed_old.version, &parsed_old.main_exe, observer)?;
        write_initial_selection(root, &parsed_old.version, observer)?;
    }
    if !has_verified_launcher(root) {
        install_launcher(root, &launcher_name, bundle, observer)?;
    }
    if !has_verified_launcher(root) {
        bail!("Stable launcher verification failed; active selection was not changed");
    }

    let target_dir = if let Some(expected_digest) = prepared_package_sha256 {
        let prepared_dir =
            valid_version_dir(root, &target_manifest.version)?.context("Pre-materialized version directory is missing or incomplete")?;
        if version_package_digest(root, &target_manifest.version)?.as_deref() != Some(expected_digest.to_ascii_lowercase().as_str()) {
            bail!("Pre-materialized version does not match the authenticated package");
        }
        prepared_dir
    } else {
        prepare_version_directory(root, source, &target_manifest.version, &target_manifest.main_exe, observer, false)?
    };
    if migrating_legacy {
        cleanup_legacy_current(root, &launcher_name);
    }
    if let Some(expected_digest) = prepared_package_sha256 {
        activate_prepared_version_with_observer(root, &target_manifest.version, expected_digest, observer)?;
    } else {
        activate_version_with_observer(root, &target_manifest.version, observer)?;
    }
    Ok(target_dir)
}

/// Production wrapper for complete version promotion and activation.
pub fn activate_update(root: &Path, source: &Path, old_manifest: &Manifest, target_manifest: &Manifest, bundle: &BundleZip<'_>) -> Result<PathBuf> {
    activate_update_with_observer(root, source, old_manifest, target_manifest, bundle, &mut |_| Ok(()))
}

/// Production wrapper for activation of a prepared, pre-materialized version.
#[doc(hidden)]
pub fn activate_prepared_update(
    root: &Path,
    source: &Path,
    old_manifest: &Manifest,
    target_manifest: &Manifest,
    bundle: &BundleZip<'_>,
    package_sha256: &str,
) -> Result<PathBuf> {
    activate_prepared_update_with_observer(root, source, old_manifest, target_manifest, bundle, package_sha256, &mut |_| Ok(()))
}
