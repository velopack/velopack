//! Marks the prepared directories that nobody needs any more as garbage and deletes them.
#![allow(unused_variables)] // until the body is written

use std::path::Path;
use std::time::SystemTime;

/// Sweeps the records of `store` and the prepared directories that have none. `root` is the resolved root of the app
/// this process belongs to, if any. Nothing here waits for a lock, and errors are only logged.
pub fn sweep(store: &Path, root: Option<&Path>, elevated: bool, now: SystemTime) {
    todo!()
}
