use anyhow::{bail, Result};
use std::path::Path;

/// The `stage` command: builds the new version of the app at `root` in its prepared directory.
pub fn stage(_root: &Path, _store: &Path, _whole: bool) -> Result<()> {
    bail!("The stage command is not available yet.");
}
