use anyhow::{bail, Result};
use std::path::Path;

/// The `sweep` command: removes what nobody needs any more from `store` and, given the `root` of the app that started
/// it, around that app. It never waits for a lock and never prompts; what fails is logged and tried again by a later
/// sweep.
pub fn sweep(_store: &Path, _root: Option<&Path>) -> Result<()> {
    bail!("The sweep command is not available yet.");
}

/// The `sweep --elevatedChild` command, started when the app at `root` needs a repair that its user may not make. It
/// works inside `root` only and opens no store.
pub fn sweep_elevated_child(_root: &Path) -> Result<()> {
    bail!("The sweep command is not available yet.");
}
