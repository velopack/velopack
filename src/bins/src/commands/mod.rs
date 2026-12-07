mod apply;
pub use apply::*;

mod start;
pub use start::*;

mod patch;
pub use patch::*;

#[cfg(target_os = "windows")]
pub mod prepared_stage;
#[cfg(target_os = "windows")]
pub mod prepared_transaction;
#[cfg(target_os = "windows")]
pub mod prepared_update;
#[cfg(target_os = "windows")]
pub mod private_root;
#[cfg(target_os = "windows")]
pub mod versioned_layout;

#[cfg(target_os = "linux")]
mod apply_linux_impl;
#[cfg(target_os = "macos")]
mod apply_osx_impl;
#[cfg(target_os = "windows")]
mod apply_windows_impl;

#[cfg(target_os = "windows")]
mod start_windows_impl;

#[cfg(target_os = "windows")]
mod install;
#[cfg(target_os = "windows")]
pub use install::*;

#[cfg(target_os = "windows")]
mod uninstall;
#[cfg(target_os = "windows")]
pub use uninstall::*;
