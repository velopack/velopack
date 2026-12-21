use crate::shared::{self, runtime_arch::RuntimeArch};
use anyhow::{anyhow, Result};
use normpath::PathExt;
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    time::Duration,
};
use velopack::{
    locator::VelopackLocator,
    process::{self, WaitResult},
    wide_strings::{string_to_wide, wide_to_os_string},
};
use windows::{
    Win32::Storage::FileSystem::GetLongPathNameW,
    Win32::System::SystemInformation::{VerSetConditionMask, VerifyVersionInfoW, OSVERSIONINFOEXW, VER_FLAGS},
};

pub fn run_hook(locator: &VelopackLocator, hook_name: &str, timeout_secs: u64) -> bool {
    let sw = std::time::Instant::now();
    let root_dir = locator.get_root_dir();
    let current_path = locator.get_current_bin_dir();
    let main_exe_path = locator.get_main_exe_path();
    let ver_string = locator.get_manifest_version_full_string();
    let args: Vec<OsString> = vec![hook_name.into(), ver_string.into()];
    let mut success = false;

    info!("Running {} hook...", hook_name);
    let cmd = process::run_process(main_exe_path, args, Some(current_path), false, None);

    if let Err(e) = cmd {
        warn!("Failed to start hook {}: {}", hook_name, e);
        return false;
    }

    let cmd = cmd.unwrap();

    match process::wait_for_process_to_exit(&cmd, Some(Duration::from_secs(timeout_secs))) {
        Ok(WaitResult::NoWaitRequired) => {
            warn!("Was unable to wait for hook (it may have exited too quickly).");
        }
        Ok(WaitResult::ExitCode(code)) => {
            if code == 0 {
                info!("Hook executed successfully (took {}ms)", sw.elapsed().as_millis());
                success = true;
            } else {
                warn!("Hook exited with non-zero exit code: {}", code);
            }
        }
        Ok(WaitResult::WaitTimeout) => {
            let _ = process::kill_process(&cmd);
            error!("Process timed out after {}s and was killed.", timeout_secs);
        }
        Err(e) => {
            error!("Error waiting for process to finish: {}", e);
        }
    }

    // in case the hook left running processes
    let _ = shared::force_stop_package(&root_dir);
    success
}

pub fn expand_environment_strings<P: AsRef<OsStr>>(input: P) -> Result<OsString> {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let input = input.as_ref();
    let encoded = string_to_wide(input);
    let mut buffer_size = unsafe { ExpandEnvironmentStringsW(encoded.as_pcwstr(), None) };
    if buffer_size == 0 {
        return Err(anyhow!(windows::core::Error::from_thread()));
    }

    let mut buffer: Vec<u16> = vec![0; buffer_size as usize];
    buffer_size = unsafe { ExpandEnvironmentStringsW(encoded.as_pcwstr(), Some(&mut buffer)) };
    if buffer_size == 0 {
        return Err(anyhow!(windows::core::Error::from_thread()));
    }

    Ok(wide_to_os_string(buffer))
}

#[test]
fn test_expand_environment_strings() {
    assert!(expand_environment_strings("%windir%").unwrap().eq_ignore_ascii_case("C:\\Windows"));
    assert!(expand_environment_strings("%windir%\\system32")
        .unwrap()
        .eq_ignore_ascii_case("C:\\Windows\\system32"));
    assert!(expand_environment_strings("%windir%\\system32\\")
        .unwrap()
        .eq_ignore_ascii_case("C:\\Windows\\system32\\"));
}

pub fn get_long_path<P: AsRef<OsStr>>(str: P) -> Result<OsString> {
    let str = str.as_ref();
    let str = string_to_wide(str);

    // SAFETY: str is a valid wide string, this call will return required size of buffer
    let len = unsafe { GetLongPathNameW(str.as_pcwstr(), None) };
    if len == 0 {
        return Err(anyhow!(windows::core::Error::from_thread()));
    }

    let mut vec = vec![0u16; len as usize];
    let len = unsafe { GetLongPathNameW(str.as_pcwstr(), Some(vec.as_mut_slice())) };
    if len == 0 {
        return Err(anyhow!(windows::core::Error::from_thread()));
    }

    Ok(wide_to_os_string(vec))
}

pub fn is_directory_writable<P1: AsRef<Path>>(path: P1) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let path = path.as_ref();
    let path = path.join(".velopack_dir_test");
    let result = std::fs::File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .custom_flags(0x04000000) // FILE_FLAG_DELETE_ON_CLOSE
        .open(&path);

    if let Err(e) = result {
        warn!("Failed to open directory for writing {:?}: {}", path, e);
        return false;
    }

    result.is_ok()
}

pub fn is_sub_path<P1: AsRef<Path>, P2: AsRef<Path>>(path: P1, parent: P2) -> Result<bool> {
    // `\\?\C:\dir` and `C:\dir` are the same directory, but never compare equal by path component (#1196)
    let path = without_verbatim_prefix(&path.as_ref().to_string_lossy().to_lowercase());
    let parent = without_verbatim_prefix(&parent.as_ref().to_string_lossy().to_lowercase());
    let parent = parent.trim_end_matches('\\').trim_end_matches('/').to_owned() + "\\";

    // some quick bails before we do the more expensive path normalization
    if path.is_empty() || parent.is_empty() {
        return Ok(false);
    }

    if path.len() < parent.len() {
        return Ok(false);
    }

    if path.starts_with(&parent) {
        return Ok(true);
    }

    let path = expand_environment_strings(&path)?;
    let parent = expand_environment_strings(&parent)?;

    let path = Path::new(&path);
    let parent = Path::new(&parent);

    // we just bail if paths are not absolute. in the cases where we use this function,
    // we should have absolute paths from the file system (e.g. iterating running processes, reading shortcuts)
    // if we receive a relative path, it's likely coming from a shortcut target/working directory
    // that we can't resolve with ExpandEnvironmentStrings
    if !path.is_absolute() || !parent.is_absolute() {
        return Ok(false);
    }

    // calls GetFullPathNameW
    let path = path.normalize().or_else(|_| path.normalize_virtually())?;
    let parent = parent.normalize().or_else(|_| parent.normalize_virtually())?;

    // calls GetLongPathNameW
    let mut path = get_long_path(&path).unwrap_or(path.into());
    let mut parent = get_long_path(&parent).unwrap_or(parent.into());

    path = path.to_ascii_lowercase();
    parent = parent.to_ascii_lowercase();

    let path = PathBuf::from(path);
    let parent = PathBuf::from(parent);

    // use path.starts_with instead of string.starts_with because it compares by path component
    Ok(path.starts_with(parent))
}

/// `\\?\c:\dir` -> `c:\dir`, `\\?\unc\server\share` -> `\\server\share` (expects lowercase). For comparisons only: unlike
/// `velopack::misc::simplify_verbatim_path` it does not check that the result still names the same file.
fn without_verbatim_prefix(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        format!(r"\\{}", unc)
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

#[test]
fn test_is_sub_path_ignores_verbatim_prefixes() {
    let path = PathBuf::from(r"C:\Users\me\AppData\Local\MyApp\current\MyApp.exe");
    let parent = PathBuf::from(r"\\?\C:\Users\me\AppData\Local\MyApp");
    assert!(is_sub_path(&path, &parent).unwrap());
    assert!(is_sub_path(&parent.join("current"), r"C:\Users\me\AppData\Local\MyApp\").unwrap());
    assert!(!is_sub_path(r"C:\Users\me\AppData\Local\MyAppOther\x.exe", &parent).unwrap());

    let path = PathBuf::from(r"\\server\share\MyApp\current\MyApp.exe");
    assert!(is_sub_path(&path, r"\\?\UNC\server\share\MyApp").unwrap());
    assert!(!is_sub_path(&path, r"\\?\UNC\server\other\MyApp").unwrap());
}

#[test]
fn test_is_sub_path_works_with_existing_paths() {
    let path = PathBuf::from(r"C:\Windows\System32/dxdiag.exe");
    let parent = PathBuf::from(r"c:\windows/system32\");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Windows\System32/dxdiag.exe");
    let parent = PathBuf::from(r"c:\windows/");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Windows\System32/dxdiag.exe");
    let parent = PathBuf::from(r"c:\windows\");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Windows\System32/dxdiag.exe");
    let parent = PathBuf::from(r"c:\windows");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Windows\System32/dxdiag.exe");
    let parent = PathBuf::from(r"c:/");
    assert!(is_sub_path(&path, &parent).unwrap());
}

#[test]
fn test_is_sub_path_works_with_non_existing_paths() {
    let path = PathBuf::from(r"C:\Some/Non-existing\Path/Whatever.exe");
    let parent = PathBuf::from(r"c:\some\non-existing/path\");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Some/Non-existing\Path/Whatever.exe");
    let parent = PathBuf::from(r"c:\some\non-existing/path/");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Some/Non-existing\Path/Whatever.exe");
    let parent = PathBuf::from(r"c:\some/non-existing/");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\AppData\JamLogic");
    let parent = PathBuf::from(r"C:\AppData\JamLogicDev");
    assert!(!is_sub_path(&path, &parent).unwrap());
    assert!(!is_sub_path(&parent, &path).unwrap());
}

#[test]
fn test_is_sub_path_works_with_env_var_paths_and_avoids_current_dir() {
    let path = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let parent = PathBuf::from(r"%windir%");
    assert!(is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from(r"C:\Source\rust setup testing\install");
    let parent = PathBuf::from(r"%windir%\system32");
    assert!(!is_sub_path(&path, &parent).unwrap());

    let path = r"%windir%\system32";
    let parent = std::env::current_dir().unwrap().to_string_lossy().to_string();
    assert!(!is_sub_path(&path, &parent).unwrap());
    assert!(!is_sub_path(&parent, &path).unwrap());
}

#[test]
fn test_is_sub_path_works_with_empty_paths() {
    let path = PathBuf::from(r"C:\Windows\Path.exe");
    let parent = PathBuf::from("");
    assert!(!is_sub_path(&path, &parent).unwrap());

    let path = PathBuf::from("");
    let parent = PathBuf::from(r"c:\some\non-existing/path/");
    assert!(!is_sub_path(&path, &parent).unwrap());
}

// Version condition mask constants defined as per Windows SDK
const VER_GREATER_EQUAL: u8 = 3;
const VER_MINORVERSION: VER_FLAGS = VER_FLAGS(0x0000001);
const VER_MAJORVERSION: VER_FLAGS = VER_FLAGS(0x0000002);
const VER_BUILDNUMBER: VER_FLAGS = VER_FLAGS(0x0000004);
const VER_SERVICEPACKMAJOR: VER_FLAGS = VER_FLAGS(0x0000020);

fn is_os_version_or_greater_internal(major: u16, minor: u16, build: u16, service_pack: u16) -> bool {
    let flags = VER_MAJORVERSION | VER_MINORVERSION | VER_BUILDNUMBER | VER_SERVICEPACKMAJOR;

    unsafe {
        let mut mask: u64 = 0;
        mask = VerSetConditionMask(mask, VER_MAJORVERSION, VER_GREATER_EQUAL);
        mask = VerSetConditionMask(mask, VER_MINORVERSION, VER_GREATER_EQUAL);
        mask = VerSetConditionMask(mask, VER_BUILDNUMBER, VER_GREATER_EQUAL);
        mask = VerSetConditionMask(mask, VER_SERVICEPACKMAJOR, VER_GREATER_EQUAL);

        let mut osvi = OSVERSIONINFOEXW {
            dwMajorVersion: major.into(),
            dwMinorVersion: minor.into(),
            dwBuildNumber: build.into(),
            wServicePackMajor: service_pack,
            ..Default::default()
        };

        VerifyVersionInfoW(&mut osvi, flags, mask).is_ok()
    }
}

pub fn is_windows_10_or_greater() -> bool {
    is_os_version_or_greater_internal(10, 0, 0, 0)
}

pub fn is_windows_7_sp1_or_greater() -> bool {
    is_os_version_or_greater_internal(6, 1, 0, 1)
}

pub fn is_windows_8_or_greater() -> bool {
    is_os_version_or_greater_internal(6, 2, 0, 0)
}

pub fn is_windows_8_1_or_greater() -> bool {
    is_os_version_or_greater_internal(6, 3, 0, 0)
}

pub fn is_os_version_or_greater(version: &str) -> Result<bool> {
    let (mut major, mut minor, mut build, _) = shared::parse_version(version)?;

    if major < 8 {
        return Ok(is_windows_7_sp1_or_greater());
    }

    if major == 8 {
        return Ok(if minor >= 1 {
            is_windows_8_1_or_greater()
        } else {
            is_windows_8_or_greater()
        });
    }

    // https://en.wikipedia.org/wiki/List_of_Microsoft_Windows_versions
    if major == 11 {
        if build < 22000 {
            build = 22000;
        }
        major = 10;
        minor = 0;
    }

    Ok(is_os_version_or_greater_internal(
        major.try_into()?,
        minor.try_into()?,
        build.try_into()?,
        0,
    ))
}

#[test]
pub fn test_os_returns_true_for_everything_on_windows_11_and_below() {
    assert!(is_os_version_or_greater("6").unwrap());
    assert!(is_os_version_or_greater("7").unwrap());
    assert!(is_os_version_or_greater("8").unwrap());
    assert!(is_os_version_or_greater("8.1").unwrap());
    assert!(is_os_version_or_greater("10").unwrap());
    assert!(is_os_version_or_greater("10.0.20000").unwrap());
    assert!(is_os_version_or_greater("11").unwrap());
    assert!(!is_os_version_or_greater("11.0.65535").unwrap());
    assert!(!is_os_version_or_greater("12").unwrap());
}

pub fn is_cpu_architecture_supported(architecture: &str) -> Result<bool> {
    let machine = RuntimeArch::from_current_system();
    if machine.is_none() {
        // we can't detect current os arch so try installing anyway
        return Ok(true);
    }

    let architecture = RuntimeArch::from_str(architecture);
    if architecture.is_none() {
        // no arch specified in this package, so install on any arch
        return Ok(true);
    }

    let machine = machine.unwrap();
    let architecture = architecture.unwrap();
    let is_win_11 = is_os_version_or_greater("11")?;

    if machine == RuntimeArch::X86 {
        // windows x86 only supports x86
        Ok(architecture == RuntimeArch::X86)
    } else if machine == RuntimeArch::X64 {
        // windows x64 only supports x86 and x64
        Ok(architecture == RuntimeArch::X86 || architecture == RuntimeArch::X64)
    } else if machine == RuntimeArch::Arm64 {
        // windows arm64 supports x86, and arm64, and only on Windows 11 does it support x64
        Ok(architecture == RuntimeArch::X86 || (architecture == RuntimeArch::X64 && is_win_11) || architecture == RuntimeArch::Arm64)
    } else {
        // we don't know what this is, so try installing anyway
        Ok(true)
    }
}

#[test]
pub fn test_x64_and_x86_is_supported_but_not_arm64_or_invalid() {
    assert!(!is_cpu_architecture_supported("arm64").unwrap());
    assert!(is_cpu_architecture_supported("invalid").unwrap());
    assert!(is_cpu_architecture_supported("x64").unwrap());
    assert!(is_cpu_architecture_supported("x86").unwrap());
}
