#![cfg(windows)]

mod channel_tag;
mod msi;
mod validate_path;
use msi::*;

use std::{
    ffi::c_uint,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
use velopack::process::{self, WaitResult};
use velopack_bins::windows::prerequisite;
#[cfg(debug_assertions)]
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MESSAGEBOX_STYLE};
use windows::Win32::{
    Foundation::{ERROR_INSTALL_USEREXIT, ERROR_SUCCESS},
    System::ApplicationInstallationAndServicing::MSIHANDLE,
};

// Lets the x86/x64 build load on Windows 7 (see src/win7-shims).
velopack_win7_shims::link_win7_shims!();

#[no_mangle]
pub extern "system" fn RustSetLocaleStrings(h_install: MSIHANDLE) -> c_uint {
    velopack_l18n::init();

    let app_title = msi_get_property(h_install, "RustAppTitle").unwrap_or_default();

    show_debug_message("RustSetLocaleStrings", format!("RustAppTitle={:?}", app_title));

    for (property_name, value) in velopack_l18n::msi_strings::locale_strings(&app_title) {
        // Don't overwrite properties that the WiX template already set explicitly
        // (e.g. MsiWelcomeDescription when --instWelcome was provided at pack time).
        if msi_get_property(h_install, property_name).is_some() {
            continue;
        }
        msi_set_property_string(h_install, property_name, &value);
    }

    ERROR_SUCCESS.0
}

#[no_mangle]
pub extern "system" fn ValidatePath(h_install: MSIHANDLE) -> c_uint {
    validate_path::validate_path(h_install)
}

#[no_mangle]
pub extern "system" fn EarlyBootstrap(h_install: MSIHANDLE) -> c_uint {
    velopack_l18n::init();
    velopack_l18n::init_win32_direct(); // bypass xdialog message loop and use taskdialog directly

    let dependencies = msi_get_property(h_install, "RustRuntimeDependencies");
    let app_name = msi_get_property(h_install, "RustAppTitle");
    let app_version = msi_get_property(h_install, "RustAppVersion");

    show_debug_message(
        "EarlyBootstrap",
        format!(
            "RustRuntimeDependencies={:?} RustAppTitle={:?} RustAppVersion={:?}",
            dependencies, app_name, app_version
        ),
    );

    if let Some(dependencies) = dependencies {
        let app_name = app_name.unwrap_or("Application".into());
        let app_version = app_version.unwrap_or("0.0.0".into());
        match prerequisite::prompt_and_install_all_missing(&app_name, &app_version, &dependencies, None) {
            Ok(true) => ERROR_SUCCESS.0,
            Ok(false) => ERROR_INSTALL_USEREXIT.0,
            Err(e) => {
                velopack_l18n::show_setup_error(&app_name, &e.to_string());
                ERROR_INSTALL_USEREXIT.0
            }
        }
    } else {
        ERROR_SUCCESS.0
    }
}

/// Parses the CustomActionData marshaled by SetRustCleanupData / SetUserRustCleanupData:
/// `[INSTALLFOLDER]"[RustAppId]"[TempFolder]"[LocalAppDataFolder]"[UPGRADINGPRODUCTCODE]"[ALLUSERS]`
/// The two folders of the user are empty for RustCleanup, which is not impersonated and works in the install dir only.
/// UPGRADINGPRODUCTCODE is empty unless the product is being removed as part of a major upgrade; ALLUSERS is "1" for
/// per-machine installs.
struct CleanupData {
    install_dir: String,
    app_id: String,
    temp_dir: String,
    local_app_data: String,
    is_upgrading: bool,
    per_machine: bool,
}

fn parse_cleanup_data(custom_data: &str) -> CleanupData {
    let mut parts = custom_data.split('"');
    let install_dir = parts.next().unwrap_or("").to_string();
    let mut app_id = parts.next().unwrap_or("").to_string();
    let temp_dir = parts.next().unwrap_or("").to_string();
    let local_app_data = parts.next().unwrap_or("").to_string();
    let is_upgrading = parts.next().map(|s| !s.is_empty()).unwrap_or(false);
    // [ALLUSERS] is "1" for per-machine installs and empty for per-user ones
    let per_machine = parts.next().map(|s| s == "1").unwrap_or(false);
    // app_id is joined onto profile paths and deleted recursively, so it must be a plain
    // single path component
    if !velopack::names::is_plain_name(&app_id) {
        app_id = String::new();
    }
    CleanupData {
        install_dir,
        app_id,
        temp_dir,
        local_app_data,
        is_upgrading,
        per_machine,
    }
}

/// `best_effort` keeps going past entries that cannot be deleted. Only pass it from an action impersonating the user:
/// its fallback walk goes by path, so as SYSTEM over a directory the user can write to it could be raced into
/// following a junction. Otherwise this is `std::fs::remove_dir_all`, which never follows links but stops at the
/// first failure.
fn remove_dir_logged(fn_name: &str, dir: &Path, best_effort: bool) {
    let result = if best_effort {
        velopack_bins::shared::remove_dir_all(dir)
    } else {
        std::fs::remove_dir_all(dir)
    };
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            show_debug_message(fn_name, format!("Failed to remove directory: {:?} {}", dir, e));
        }
        _ => {}
    }
}

/// Removes the `MSI:{AppId}` ARP key from one hive only: the hive belonging to the install being
/// removed. A per-user and a per-machine install of a dual-scope package can coexist, and removing
/// one must not orphan the other's entry.
fn remove_msi_arp_registry_key(fn_name: &str, app_id: &str, per_machine: bool) {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    let subkey = format!("MSI:{}", app_id);
    let root = if per_machine {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    };
    // KEY_READ on the parent is enough: RegDeleteTreeW opens the named subkey itself with
    // the rights it needs (covered by the unit test below, incl. foreign values/subkeys)
    if let Ok(uninstall) = RegKey::predef(root).open_subkey(UNINSTALL_KEY) {
        if let Err(e) = uninstall.delete_subkey_all(&subkey) {
            show_debug_message(fn_name, format!("Did not remove uninstall registry key {:?}: {}", subkey, e));
        }
    }
}

/// Where the packages that an app downloaded can be in its install dir: the packages directory of a library before
/// v2, and the folder where a newer library puts the package when the installed updater is older than it.
fn package_dirs_in_install_dir(install_dir: &Path) -> [PathBuf; 2] {
    [install_dir.join("packages"), install_dir.join(".velopack-legacy")]
}

/// Where the same two are when the install dir is not writable (per-machine installs): in the local app data of the
/// user.
fn package_dirs_of_user(data: &CleanupData) -> Vec<PathBuf> {
    if data.app_id.is_empty() || data.local_app_data.is_empty() {
        return Vec::new();
    }
    let local_app_data = Path::new(&data.local_app_data);
    vec![
        local_app_data.join(&data.app_id).join("packages"),
        local_app_data.join("velopack").join("apps").join(&data.app_id).join("legacy"),
    ]
}

/// Deletes the downloaded `*.nupkg` packages in `dir`. Used on major upgrade: a package
/// newer than the incoming MSI would otherwise be auto-applied on the next app start and silently
/// undo the upgrade (or an admin's rollback). Packages can always be downloaded again.
fn remove_packages_in_dir(fn_name: &str, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_package = path.is_file() && path.extension().map(|e| e.eq_ignore_ascii_case("nupkg")).unwrap_or(false);
        if is_package {
            if let Err(e) = std::fs::remove_file(&path) {
                show_debug_message(fn_name, format!("Failed to remove package {:?}: {}", path, e));
            }
        }
    }
}

/// Deferred, non-impersonated (elevated on per-machine installs). On a full uninstall this removes
/// everything left in the install dir (files from in-app updates, logs, user data — mirroring the
/// Setup.exe/Update.exe uninstall behavior) plus any leftover ARP registry key. During a major
/// upgrade it only purges the `current` payload dir (so the incoming MSI lays down a clean payload) and
/// the downloaded packages in the install dir; other files outside `current` (user data, logs) survive.
#[no_mangle]
pub extern "system" fn CleanupDeferred(h_install: MSIHANDLE) -> c_uint {
    let custom_data = msi_get_property(h_install, "CustomActionData");
    show_debug_message("CleanupDeferred", format!("CustomActionData={:?}", custom_data));

    if let Some(custom_data) = custom_data {
        let data = parse_cleanup_data(&custom_data);
        if data.install_dir.is_empty() {
            show_debug_message("CleanupDeferred", "Missing install_dir, skipping".to_string());
            return ERROR_SUCCESS.0;
        }

        let install_dir = Path::new(&data.install_dir);
        if data.is_upgrading {
            show_debug_message("CleanupDeferred", "Major upgrade in progress, purging 'current' and packages".to_string());
            remove_dir_logged("CleanupDeferred", &install_dir.join("current"), false);
            for dir in package_dirs_in_install_dir(install_dir) {
                remove_packages_in_dir("CleanupDeferred", &dir);
            }
            return ERROR_SUCCESS.0;
        }

        // the app could still be running from the install dir, which would prevent deletion
        if let Err(e) = velopack_bins::shared::force_stop_package(install_dir) {
            show_debug_message("CleanupDeferred", format!("Failed to stop running processes: {}", e));
        }

        remove_dir_logged("CleanupDeferred", install_dir, false);

        if !data.app_id.is_empty() && data.per_machine {
            // remove any ARP entry left behind (e.g. values written by Update.exe). Per-machine only:
            // this action runs as SYSTEM, so HKCU here is not the installing user's hive; the per-user
            // entry is removed by UserCleanupDeferred.
            remove_msi_arp_registry_key("CleanupDeferred", &data.app_id, true);
        }

        show_debug_message("CleanupDeferred", "Done!".to_string());
    }

    ERROR_SUCCESS.0
}

/// Deferred, impersonated as the installing user. Cleans up the per-user state, which CleanupDeferred
/// leaves to it. On a full uninstall: shortcuts pointing into the install dir, the updates that were
/// prepared for the app, the `%LocalAppData%\{AppId}` fallback dir (packages + Update.exe copied there
/// when the install dir is not writable), the velopack temp dir, and the HKCU ARP key. During a major
/// upgrade only the downloaded packages in the local app data are purged.
#[no_mangle]
pub extern "system" fn UserCleanupDeferred(h_install: MSIHANDLE) -> c_uint {
    let custom_data = msi_get_property(h_install, "CustomActionData");
    show_debug_message("UserCleanupDeferred", format!("CustomActionData={:?}", custom_data));

    if let Some(custom_data) = custom_data {
        let data = parse_cleanup_data(&custom_data);
        if data.is_upgrading {
            for dir in package_dirs_of_user(&data) {
                remove_packages_in_dir("UserCleanupDeferred", &dir);
            }
            return ERROR_SUCCESS.0;
        }

        if !data.install_dir.is_empty() {
            velopack_bins::windows::remove_all_shortcuts_for_root_dir(&data.install_dir);
        }
        remove_updates_of_user(&data);

        if !data.app_id.is_empty() {
            if !data.local_app_data.is_empty() {
                remove_dir_logged("UserCleanupDeferred", &PathBuf::from(&data.local_app_data).join(&data.app_id), true);
            }
            if !data.temp_dir.is_empty() {
                remove_dir_logged(
                    "UserCleanupDeferred",
                    &PathBuf::from(&data.temp_dir).join(format!("velopack_{}", data.app_id)),
                    true,
                );
            }
            if !data.per_machine {
                // per-user installs only: a per-machine install never has an HKCU entry of its own, so
                // one found during a per-machine uninstall belongs to a separate per-user install
                remove_msi_arp_registry_key("UserCleanupDeferred", &data.app_id, false);
            }
        }

        show_debug_message("UserCleanupDeferred", "Done!".to_string());
    }

    ERROR_SUCCESS.0
}

/// Removes the updates that the user prepared for the app, which are in the Velopack directory of that user.
fn remove_updates_of_user(data: &CleanupData) {
    if data.install_dir.is_empty() || data.app_id.is_empty() || data.local_app_data.is_empty() {
        return;
    }
    let store = PathBuf::from(&data.local_app_data).join("velopack");
    velopack_bins::commands::remove_updates(&store, Path::new(&data.install_dir), &data.app_id);
}

#[no_mangle]
pub extern "system" fn LaunchApplication(h_install: MSIHANDLE) -> c_uint {
    let install_dir = msi_get_property(h_install, "INSTALLFOLDER");
    let stub_file = msi_get_property(h_install, "RustStubFileName");

    if let Some(install_dir) = install_dir {
        if let Some(stub_file) = stub_file {
            let stub_path = PathBuf::from(&install_dir).join(stub_file);
            show_debug_message(
                "LaunchApplication",
                format!("INSTALLFOLDER={:?}, RustStubFileName={:?}", install_dir, stub_path),
            );

            //NB: Need to start the process because the MSI starting a child process won't have any environment variables set.
            // RustStubFileName is the root stub, or current\<main exe> when packed with --noStub.
            // Start it from the target's own directory, which is INSTALLFOLDER for the stub.
            let work_dir = stub_path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from(&install_dir));
            if let Err(e) = process::start_process(&stub_path, vec![], Some(&work_dir), false) {
                show_debug_message("LaunchApplication", format!("Failed to launch application: {}", e));
            }
        }
    }

    ERROR_SUCCESS.0
}

fn run_hook_deferred(h_install: MSIHANDLE, hook_name: &str, timeout_secs: u64) -> c_uint {
    let custom_data = msi_get_property(h_install, "CustomActionData");
    show_debug_message(hook_name, format!("CustomActionData={:?}", custom_data));

    if let Some(custom_data) = custom_data {
        let mut parts = custom_data.split('"');
        let install_dir = parts.next().unwrap_or("");
        let main_exe = parts.next().unwrap_or("");
        let version = parts.next().unwrap_or("");

        show_debug_message(
            hook_name,
            format!("install_dir={:?}, main_exe={:?}, version={:?}", install_dir, main_exe, version),
        );

        if install_dir.is_empty() || main_exe.is_empty() {
            show_debug_message(hook_name, "Missing install_dir or main_exe, skipping hook".to_string());
            return ERROR_SUCCESS.0;
        }

        let current_dir = PathBuf::from(install_dir).join("current");
        let exe_path = current_dir.join(main_exe);

        if !exe_path.exists() {
            show_debug_message(hook_name, format!("Exe not found at {:?}, skipping hook", exe_path));
            return ERROR_SUCCESS.0;
        }

        let args: Vec<OsString> = vec![hook_name.into(), version.into()];

        match process::run_process(&exe_path, args, Some(&current_dir), false, None) {
            Ok(handle) => match process::wait_for_process_to_exit(&handle, Some(Duration::from_secs(timeout_secs))) {
                Ok(WaitResult::ExitCode(0)) => {
                    show_debug_message(hook_name, "Hook executed successfully".to_string());
                }
                Ok(WaitResult::ExitCode(code)) => {
                    show_debug_message(hook_name, format!("Hook exited with code: {}", code));
                }
                Ok(WaitResult::WaitTimeout) => {
                    let _ = process::kill_process(&handle);
                    show_debug_message(hook_name, format!("Hook timed out after {}s and was killed", timeout_secs));
                }
                Ok(WaitResult::NoWaitRequired) => {
                    show_debug_message(hook_name, "Hook exited immediately".to_string());
                }
                Err(e) => {
                    show_debug_message(hook_name, format!("Error waiting for hook: {}", e));
                }
            },
            Err(e) => {
                show_debug_message(hook_name, format!("Failed to start hook process: {}", e));
            }
        }
    }

    ERROR_SUCCESS.0
}

/// Deferred custom action: reads the channel tag from the MSI's own Authenticode signature
/// (`\x05DigitalSignature` stream of `[OriginalDatabase]`) and, if present, patches `<channel>`
/// in `{INSTALLFOLDER}\current\sq.version`. Runs on fresh install and repair — the cached MSI
/// under `C:\Windows\Installer` carries the tag, so a repair re-applies the installer's channel
/// even if the app has since switched channels via updates. Returns `ERROR_SUCCESS` always; an
/// absent/malformed tag or any error is logged and swallowed, never faulting the install.
#[no_mangle]
pub extern "system" fn PatchChannelDeferred(h_install: MSIHANDLE) -> c_uint {
    let custom_data = msi_get_property(h_install, "CustomActionData");
    show_debug_message("PatchChannelDeferred", format!("CustomActionData={:?}", custom_data));

    if let Some(custom_data) = custom_data {
        // custom data is marshaled by SetPatchChannelData as [OriginalDatabase]"[INSTALLFOLDER]
        let mut parts = custom_data.split('"');
        let original_db = parts.next().unwrap_or("");
        let install_folder = parts.next().unwrap_or("");

        show_debug_message(
            "PatchChannelDeferred",
            format!("original_db={:?}, install_folder={:?}", original_db, install_folder),
        );

        if original_db.is_empty() || install_folder.is_empty() {
            show_debug_message("PatchChannelDeferred", "Missing original_db or install_folder, skipping".to_string());
            return ERROR_SUCCESS.0;
        }

        match channel_tag::apply_msi_channel_override(Path::new(original_db), Path::new(install_folder)) {
            Ok(Some(channel)) => {
                show_debug_message("PatchChannelDeferred", format!("Patched installed channel to {:?}", channel));
            }
            Ok(None) => {
                show_debug_message("PatchChannelDeferred", "No channel tag present, nothing to do".to_string());
            }
            Err(e) => {
                show_debug_message("PatchChannelDeferred", format!("Failed to apply channel override (ignored): {:?}", e));
            }
        }
    }

    ERROR_SUCCESS.0
}

#[no_mangle]
pub extern "system" fn InstallHookDeferred(h_install: MSIHANDLE) -> c_uint {
    run_hook_deferred(h_install, "--veloapp-install", 30)
}

/// Runs instead of the install hook when this MSI is upgrading an older product, matching what
/// Update.exe does for in-app updates.
#[no_mangle]
pub extern "system" fn UpdatedHookDeferred(h_install: MSIHANDLE) -> c_uint {
    run_hook_deferred(h_install, "--veloapp-updated", 15)
}

#[no_mangle]
pub extern "system" fn UninstallHookDeferred(h_install: MSIHANDLE) -> c_uint {
    run_hook_deferred(h_install, "--veloapp-uninstall", 60)
}

#[cfg(debug_assertions)]
fn show_messagebox(title: &str, message: &str, icon: MESSAGEBOX_STYLE) {
    use velopack::wide_strings::string_to_wide;
    let title_w = string_to_wide(title);
    let message_w = string_to_wide(message);
    unsafe {
        let _ = MessageBoxW(None, message_w.as_pcwstr(), title_w.as_pcwstr(), MB_OK | icon);
    }
}

#[cfg(debug_assertions)]
fn show_debug_message(fn_name: &str, message: String) {
    // Debug dialogs are opt-in so that automated/local test runs are not interrupted.
    // Deferred custom actions run in processes spawned by the Windows Installer service and do
    // not inherit the msiexec client's environment, so to see their dialogs this variable must
    // be set user-wide (`setx VELOPACK_WIX_DEBUG_DIALOGS 1`), or machine-wide
    // (`setx /M VELOPACK_WIX_DEBUG_DIALOGS 1`) for non-impersonated actions like CleanupDeferred.
    if std::env::var("VELOPACK_WIX_DEBUG_DIALOGS").is_err() {
        return;
    }
    let message = format!("{}: {}", fn_name, message);
    show_messagebox(fn_name, &message, MB_ICONWARNING);
}

#[cfg(not(debug_assertions))]
fn show_debug_message(_fn_name: &str, _message: String) {
    // no-op
}

#[cfg(test)]
mod tests {
    use super::*;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    #[test]
    fn removes_arp_key_with_values_and_subkeys() {
        // MSI only removes the registry values it authored; the helper must be able to delete a
        // key that still holds foreign values and nested subkeys
        let app_id = "VelopackWixArpTest";
        let path = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MSI:{}", app_id);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        {
            let (key, _) = hkcu.create_subkey(&path).unwrap();
            key.set_value("DisplayName", &"leftover").unwrap();
            let (nested, _) = key.create_subkey("Nested").unwrap();
            nested.set_value("Extra", &1u32).unwrap();
        }

        remove_msi_arp_registry_key("test", app_id, false);

        assert!(hkcu.open_subkey(&path).is_err(), "ARP key should have been deleted");
    }

    #[test]
    fn per_machine_arp_cleanup_leaves_hkcu_key() {
        // removing a per-machine install must not delete a coexisting per-user install's entry
        let app_id = "VelopackWixArpScopeTest";
        let path = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\MSI:{}", app_id);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        hkcu.create_subkey(&path).unwrap().0.set_value("DisplayName", &"per-user").unwrap();

        remove_msi_arp_registry_key("test", app_id, true);
        assert!(hkcu.open_subkey(&path).is_ok(), "per-machine cleanup must not touch the HKCU key");

        remove_msi_arp_registry_key("test", app_id, false);
        assert!(hkcu.open_subkey(&path).is_err());
    }

    #[test]
    fn upgrade_package_purge_only_removes_nupkgs() {
        let dir = std::env::temp_dir().join(format!("velopack_wix_pkg_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("VelopackTemp")).unwrap();
        for f in ["App-1.5.0-full.nupkg", "App-1.6.0-full.NUPKG", ".betaId", ".velopack_lock"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }

        remove_packages_in_dir("test", &dir);

        assert!(!dir.join("App-1.5.0-full.nupkg").exists());
        assert!(!dir.join("App-1.6.0-full.NUPKG").exists());
        assert!(dir.join(".betaId").exists(), "staged-rollout id must survive");
        assert!(dir.join(".velopack_lock").exists());
        assert!(dir.join("VelopackTemp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packages_are_purged_wherever_an_app_can_have_them() {
        let install_dir = Path::new("C:\\install");
        let in_install_dir = package_dirs_in_install_dir(install_dir);
        assert_eq!(in_install_dir, [install_dir.join("packages"), install_dir.join(".velopack-legacy")]);
        // the action that is not impersonated stays in the install dir
        assert!(in_install_dir.iter().all(|dir| dir.starts_with(install_dir)));

        let of_user = |data: &str| package_dirs_of_user(&parse_cleanup_data(data));
        assert_eq!(
            of_user("C:\\install\"MyApp\"C:\\temp\"C:\\lad"),
            [Path::new("C:\\lad\\MyApp\\packages"), Path::new("C:\\lad\\velopack\\apps\\MyApp\\legacy")]
        );
        assert!(of_user("C:\\install\"\"C:\\temp\"C:\\lad").is_empty(), "without a valid app id");
        assert!(
            of_user("C:\\install\"MyApp\"\"\"{PRODUCT-CODE}\"1").is_empty(),
            "the data of the action that is not impersonated"
        );
    }

    #[test]
    fn user_cleanup_removes_the_updates_that_the_user_prepared() {
        use velopack::store::{record_path, Record, RecordState, RECORD_FORMAT};

        let tmp = tempfile::tempdir().unwrap();
        let (install_dir, local_app_data) = (tmp.path().join("Program Files").join("App"), tmp.path().join("Local"));
        std::fs::create_dir_all(&install_dir).unwrap();
        // an update of a per-machine install waits in the directory of the user, who may not write the install directory
        let store = local_app_data.join("velopack");
        let id = "0123456789abcdef0123456789abcdef";
        let prepared = store.join("areas").join(format!(".velopack-{id}"));
        std::fs::create_dir_all(prepared.join("current")).unwrap();
        let record = Record {
            Format: RECORD_FORMAT,
            AppId: "App".to_string(),
            Root: install_dir.to_string_lossy().into_owned(),
            State: RecordState::Ready,
            BaseStamp: String::new(),
            FilesSHA256: String::new(),
            Asset: Default::default(),
        };
        record.write(&record_path(&store, id)).unwrap();

        // the folders of an MSI end with a separator
        let data = format!("{}\\\"App\"C:\\temp\"{}\\\"\"1", install_dir.display(), local_app_data.display());
        remove_updates_of_user(&parse_cleanup_data(&data));
        assert!(!prepared.exists());
        assert!(!record_path(&store, id).exists());
    }

    #[test]
    fn parse_cleanup_data_rejects_unsafe_app_id() {
        let d = parse_cleanup_data("C:\\install\"..\\evil\"C:\\temp\"C:\\lad");
        assert!(d.app_id.is_empty());

        let d = parse_cleanup_data("C:\\install\"..\"C:\\temp\"C:\\lad\"{PRODUCT-CODE}");
        assert!(d.app_id.is_empty());
        assert!(d.is_upgrading);

        let d = parse_cleanup_data("C:\\install\"MyApp\"C:\\temp\"C:\\lad\"");
        assert_eq!(d.app_id, "MyApp");
        assert!(!d.is_upgrading);

        let d = parse_cleanup_data("C:\\install\"MyApp\"C:\\temp\"C:\\lad");
        assert_eq!(d.app_id, "MyApp");
        assert!(!d.is_upgrading);
        assert!(!d.per_machine);

        let d = parse_cleanup_data("C:\\install\"MyApp\"C:\\temp\"C:\\lad\"\"1");
        assert!(!d.is_upgrading);
        assert!(d.per_machine);

        let d = parse_cleanup_data("C:\\install\"MyApp\"C:\\temp\"C:\\lad\"\"");
        assert!(!d.per_machine);
    }
}
