mod app_icon;
#[cfg(unix)]
pub mod elevate_unix;
pub mod failpoint;
pub mod fastzip;
mod remove_dir;
pub mod runtime_arch;
#[cfg(target_os = "windows")]
pub mod swap_windows;

mod util_common;
pub use app_icon::init_dialog_icon;
pub use remove_dir::*;
pub use util_common::*;

#[cfg(target_os = "windows")]
mod util_windows;
#[cfg(target_os = "windows")]
pub use util_windows::*;

#[cfg(target_os = "macos")]
mod util_osx;
#[cfg(target_os = "macos")]
pub use util_osx::*;

#[cfg(target_os = "linux")]
mod util_linux;
#[cfg(target_os = "linux")]
pub use util_linux::*;
