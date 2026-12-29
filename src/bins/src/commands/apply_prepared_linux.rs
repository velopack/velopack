//! Linux: replaces the AppImage of an app with the one that an update prepared.

use super::HookRunMode;
use crate::dialogs;
use crate::shared::elevate_unix;
use anyhow::Result;
use semver::Version;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use velopack::bundle::Manifest;
use velopack::locator::VelopackLocator;
use velopack::store::Record;

/// What the `apply` command does with a package. It is left as it is, and goes together with this forward, once `apply`
/// stages a package and applies it like a prepared update on every OS.
#[path = "apply_linux_impl.rs"]
mod apply_linux_impl;
pub use apply_linux_impl::apply_package_impl;

/// Replaces the AppImage of `locator` with `current` of the prepared directory `dir`.
pub fn apply_prepared_impl(locator: &VelopackLocator, id: &str, dir: &Path, record: &Record, _hook_mode: HookRunMode) -> Result<VelopackLocator> {
    // the resolved path: a link to the AppImage stays one
    let root = Path::new(&record.Root);
    let new = dir.join("current");
    let manifest = Manifest {
        version: Version::parse(&record.Asset.Version)?,
        ..locator.get_manifest()
    };
    match replace(root, &new) {
        Err(e) if elevate_unix::is_needed(&e) => {
            warn!("{:?} cannot be replaced without more rights ({}).", root, e);
            dialogs::ask_user_to_elevate(&manifest.title, &record.Asset.Version)?;
            elevate_unix::replace_appimage(root, id, &new)?;
        }
        result => result?,
    }
    Ok(locator.clone_self_with_new_manifest(&manifest))
}

/// Puts the AppImage `new` in the place of the one at `root`, which keeps running from its own file.
fn replace(root: &Path, new: &Path) -> io::Result<()> {
    let mode = fs::metadata(root)?.permissions().mode();
    fs::set_permissions(new, fs::Permissions::from_mode(mode | 0o100))?;
    fs::rename(new, root)?;
    if let Some(folder) = root.parent() {
        // so that a power loss does not undo the rename
        if let Err(e) = File::open(folder).and_then(|folder| folder.sync_all()) {
            warn!("Failed to flush {:?}: {}", folder, e);
        }
    }
    Ok(())
}
