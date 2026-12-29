//! macOS: replaces the bundle of an app with the one that an update prepared.

use super::HookRunMode;
use anyhow::{bail, Result};
use std::path::Path;
use velopack::locator::VelopackLocator;
use velopack::store::Record;

/// What the `apply` command does with a package. It is left as it is, and goes together with this forward, once `apply`
/// stages a package and applies it like a prepared update on every OS.
#[path = "apply_osx_impl.rs"]
mod apply_osx_impl;
pub use apply_osx_impl::apply_package_impl;

/// Replaces the bundle of `locator` with `current` of the prepared directory `dir`.
pub fn apply_prepared_impl(_locator: &VelopackLocator, _id: &str, _dir: &Path, _record: &Record, _hook_mode: HookRunMode) -> Result<VelopackLocator> {
    bail!("Applying a prepared update is not available on macOS yet.")
}
