mod apply;
pub use apply::*;

#[cfg(unix)]
mod apply_package;

mod apply_prepared;
pub use apply_prepared::*;

mod start;
pub use start::*;

mod patch;
pub use patch::*;

mod assemble;
pub use assemble::*;

mod stage;
pub use stage::*;

mod sweep;
pub use sweep::*;

mod apply_staged;
pub use apply_staged::*;

#[cfg(target_os = "linux")]
pub mod apply_prepared_linux;
#[cfg(target_os = "macos")]
pub mod apply_prepared_macos;
#[cfg(target_os = "windows")]
pub mod apply_prepared_windows;
#[cfg(target_os = "windows")]
pub mod apply_staged_windows_impl;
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
