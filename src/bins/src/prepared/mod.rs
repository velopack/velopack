//! Prepared directories: `.velopack-<id>`, each recorded in the store and holding everything big of one update.

#[cfg(target_os = "windows")]
pub mod adopt;
pub mod dir;
pub mod files;
pub mod recover;
pub mod sweep;
