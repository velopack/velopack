//! Windows: replaces the `current` directory of an app with the one that an update prepared.

use super::HookRunMode;
use anyhow::{bail, Result};
use std::path::Path;
use velopack::locator::VelopackLocator;
use velopack::store::Record;

/// Replaces `current` of the app of `locator` with `current` of the prepared directory `dir`.
pub fn apply_prepared_impl(_locator: &VelopackLocator, _id: &str, _dir: &Path, _record: &Record, _hook_mode: HookRunMode) -> Result<VelopackLocator> {
    bail!("Applying a prepared update is not available on Windows yet.")
}
