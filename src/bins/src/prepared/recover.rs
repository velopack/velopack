//! Puts the previous version of an app back when a swap was interrupted between its two renames.
#![allow(unused_variables)] // until the bodies are written

use anyhow::Result;
use std::path::Path;
use std::time::Duration;
use velopack::store;

/// The lock file in the root that Windows holds across the two renames of a swap.
pub const SWAP_LOCK_NAME: &str = ".velopack_swap_lock";

/// How long a command that needs the app waits for a swap of another process to end.
pub const SWAP_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Whether the app at `root` is complete: its manifest file is there.
pub fn is_complete(root: &Path) -> bool {
    store::manifest_path(&store::app_path(root)).exists()
}

/// Whether the prepared directory `dir` holds a complete previous version of its app, in `old`. Links do not count:
/// what is put back comes out of a directory that Velopack made.
pub fn has_backup(dir: &Path) -> bool {
    todo!()
}

/// Repairs the app at `root` after an interrupted swap. Normally this is one check of the manifest file. `store` is
/// where the records of the app are; Windows does not need it, because there the directories are inside the root.
pub fn recover(store: Option<&Path>, root: &Path, lock_wait: Duration) -> Result<()> {
    todo!()
}

/// Puts the previous version in `dir` back if the app at `root` is not complete. Whatever is at the place of the app
/// moves to `failed` in `dir`. Returns whether it did so: then `dir` is still needed and must not be deleted.
pub fn restore(dir: &Path, root: &Path, lock_wait: Duration) -> Result<bool> {
    todo!()
}
