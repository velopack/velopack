#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

#[macro_use]
extern crate log;

use std::{
    os::windows::process::CommandExt,
    process::{Command as Process, ExitCode},
};
use velopack::locator::LocationContext;
use velopack::logging;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

// Lets the x86/x64 build start on Windows 7 (see src/win7-shims).
#[cfg(windows)]
velopack_win7_shims::link_win7_shims!();

fn main() -> ExitCode {
    let my_path = std::env::current_exe().unwrap();
    let default_log_file = logging::default_logfile_path(LocationContext::IAmUpdateExe);
    logging::init_logging("stub", Some(&default_log_file), false, false, None);

    info!("--");
    info!("Starting Velopack Stub (at {:?})", my_path);

    let mut update_exe = my_path.clone();
    update_exe.pop();
    update_exe.push("Update.exe");
    if !update_exe.exists() {
        // A stable launcher is installed at current/<mainExe>, while Update.exe
        // remains at the installation root. Preserve the legacy root-stub path.
        if let Some(root) = my_path.parent().and_then(|current| current.parent()) {
            let root_update = root.join("Update.exe");
            if root_update.exists() {
                update_exe = root_update;
            }
        }
    }

    if !update_exe.exists() {
        error!("Update.exe not found at {:?}", update_exe);
        return ExitCode::FAILURE;
    }

    // Windows command lines may contain unpaired UTF-16. Preserve the OS
    // strings instead of panicking or replacing them during forwarding.
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    args.insert(0, "start".into());
    args.insert(1, "--".into());

    info!("Stub about to start Update.exe ({:?}) with args: {:?}", update_exe, args);

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    match Process::new(update_exe).args(args).creation_flags(CREATE_NO_WINDOW).spawn() {
        Ok(res) => {
            let _ = unsafe { AllowSetForegroundWindow(res.id()) };
            info!("Successfully started Update.exe");
            ExitCode::SUCCESS
        }
        Err(e) => {
            error!("Stub failed to start Update.exe: {}", e);
            ExitCode::FAILURE
        }
    }
}
