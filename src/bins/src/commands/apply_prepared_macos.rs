//! macOS: replaces the bundle of an app with the one that an update prepared.

use super::HookRunMode;
use crate::dialogs;
use crate::shared::{elevate_unix, failpoint};
use anyhow::Result;
use semver::Version;
use std::ffi::CString;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::SystemTime;
use velopack::bundle::Manifest;
use velopack::locator::VelopackLocator;
use velopack::store::Record;

/// What the `apply` command does with a package. It is left as it is, and goes together with this forward, once `apply`
/// stages a package and applies it like a prepared update on every OS.
#[path = "apply_osx_impl.rs"]
mod apply_osx_impl;
pub use apply_osx_impl::apply_package_impl;

/// Replaces the bundle of `locator` with `current` of the prepared directory `dir`.
pub fn apply_prepared_impl(locator: &VelopackLocator, id: &str, dir: &Path, record: &Record, _hook_mode: HookRunMode) -> Result<VelopackLocator> {
    let root = Path::new(&record.Root);
    let new = dir.join("current");
    let manifest = Manifest {
        version: Version::parse(&record.Asset.Version)?,
        ..locator.get_manifest()
    };
    let replaced = match exchange(root, &new) {
        // the disk cannot exchange two directories
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {
            warn!("Replacing {:?} with two renames ({}).", root, e);
            rename_twice(root, dir)
        }
        result => result,
    };
    match replaced {
        Err(e) if elevate_unix::is_needed(&e) => {
            warn!("{:?} cannot be replaced without more rights ({}).", root, e);
            dialogs::ask_user_to_elevate(&manifest.title, &record.Asset.Version)?;
            elevate_unix::replace_bundle(root, id, &new)?;
        }
        result => result?,
    }
    // tells LaunchServices that the bundle has changed (its URL schemes, for example)
    if let Err(e) = File::open(root).and_then(|bundle| bundle.set_modified(SystemTime::now())) {
        warn!("Failed to update the time of {:?}: {}", root, e);
    }
    Ok(locator.clone_self_with_new_manifest(&manifest))
}

/// Exchanges two paths in one step, so there is no moment without a complete app. The Dock would notice one: it takes
/// every updated version for a new app when the bundle vanishes for a moment (#966).
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let (a, b) = (CString::new(a.as_os_str().as_bytes())?, CString::new(b.as_os_str().as_bytes())?);
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Moves the bundle at `root` to `old` in the prepared directory `dir`, and `current` of `dir` to `root`. The previous
/// version is put back when the second move fails, and by the recovery when this process is killed before it.
pub fn rename_twice(root: &Path, dir: &Path) -> io::Result<()> {
    let old = dir.join("old");
    fs::rename(root, &old)?;
    failpoint::hit("between-renames");
    if let Err(e) = fs::rename(dir.join("current"), root) {
        if let Err(e) = fs::rename(&old, root) {
            error!("Failed to put {:?} back from {:?}: {}", root, old, e);
        }
        return Err(e);
    }
    Ok(())
}
