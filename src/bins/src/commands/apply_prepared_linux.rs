//! Linux: replaces the AppImage of an app with the one that an update prepared.

use super::HookRunMode;

/// What the `apply` command does with a package, until it applies it like a prepared update.
#[path = "apply_linux_impl.rs"]
mod apply_linux_impl;
pub use apply_linux_impl::apply_package_impl;
