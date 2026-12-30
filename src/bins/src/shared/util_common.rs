use crate::prepared::recover::SWAP_LOCK_NAME;
use anyhow::{anyhow, Result};
use regex::Regex;
use std::{path::Path, thread, time::Duration};
use velopack::process;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OperationWait {
    NoWait,
    WaitParent,
    WaitPid(u32),
}

pub fn operation_wait(wait: OperationWait) {
    if let OperationWait::WaitPid(pid) = wait {
        if let Err(e) = process::wait_for_pid_to_exit(pid, Some(Duration::from_secs(60))) {
            warn!("Failed to wait for process ({}) to exit ({}). Continuing...", pid, e);
        }
    } else if let OperationWait::WaitParent = wait {
        if let Err(e) = process::wait_for_parent_to_exit(Some(Duration::from_secs(60))) {
            warn!("Failed to wait for parent process to exit ({}). Continuing...", e);
        }
    } else {
        debug!("NoWait was specified, will not wait for any process before continuing.");
    }
}

/// Whether this process has an elevated token (Windows) or runs as root.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    return process::is_current_process_elevated();
    #[cfg(unix)]
    return unsafe { libc::geteuid() } == 0;
}

pub fn retry_io<F, T, E>(op: F) -> Result<T, E>
where
    F: Fn() -> Result<T, E>,
    E: std::fmt::Debug,
{
    retry_io_ex(op, 1000, 4)
}

pub fn retry_io_ex<F, T, E>(op: F, delay_ms: i32, count: i32) -> Result<T, E>
where
    F: Fn() -> Result<T, E>,
    E: std::fmt::Debug,
{
    let mut res = op();
    for _ in 0..count {
        if let Ok(val) = res {
            return Ok(val);
        }

        warn!("Retrying operation in {}ms... (error was: {:?})", delay_ms, res.err());
        thread::sleep(Duration::from_millis(delay_ms as u64));
        res = op();
    }
    res
}

pub fn is_error_permission_denied(e: &anyhow::Error) -> bool {
    if let Some(io_err) = e.downcast_ref::<std::io::Error>() {
        return io_err.kind() == std::io::ErrorKind::PermissionDenied;
    }
    false
}

/// Returns true if the directory does not exist, is marked dead, or is effectively empty: it holds nothing but a
/// leftover `Update.exe` and/or `.dead` marker (e.g. the uninstaller exited before its self-delete was scheduled), or the
/// lock file of a Setup that was stopped.
pub fn is_dir_empty<P: AsRef<Path>>(path: P) -> bool {
    let path = path.as_ref();
    if !path.exists() || path.join(".dead").exists() {
        return true;
    }
    let Ok(mut entries) = path.read_dir() else {
        return false;
    };
    entries.all(|entry| {
        entry.is_ok_and(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            ["update.exe", ".dead", SWAP_LOCK_NAME].contains(&name.as_str()) && e.file_type().is_ok_and(|t| t.is_file())
        })
    })
}

lazy_static! {
    static ref REGEX_VERSION: Regex = Regex::new(r"^(?P<major>\d+)(\.(?P<minor>\d+))?(\.(?P<build>\d+))?(\.(?P<revision>\d+))?$").unwrap();
}

pub fn parse_version(version: &str) -> Result<(u32, u32, u32, u32)> {
    let caps = REGEX_VERSION
        .captures(version)
        .ok_or_else(|| anyhow!("Invalid version string: '{}'", version))?;
    let major_str = caps
        .name("major")
        .ok_or_else(|| anyhow!("Invalid version string: '{}'", version))?
        .as_str();
    let minor_str = caps.name("minor");
    let build_str = caps.name("build");
    let revision_str = caps.name("revision");
    let major = major_str.parse::<u32>()?;
    let minor = if let Some(m) = minor_str {
        m.as_str().parse::<u32>()?
    } else {
        0
    };
    let build = if let Some(b) = build_str {
        b.as_str().parse::<u32>()?
    } else {
        0
    };
    let revision = if let Some(r) = revision_str {
        r.as_str().parse::<u32>()?
    } else {
        0
    };
    Ok((major, minor, build, revision))
}

#[test]
fn test_parse_version_works_with_short_version() {
    let (major, minor, build, _) = parse_version("10").unwrap();
    assert_eq!(major, 10);
    assert_eq!(minor, 0);
    assert_eq!(build, 0);
}

#[test]
fn test_parse_version_works_with_long_version() {
    let (major, minor, build, revision) = parse_version("1033.980.03984.14234").unwrap();
    assert_eq!(major, 1033);
    assert_eq!(minor, 980);
    assert_eq!(build, 3984);
    assert_eq!(revision, 14234);
}

#[test]
fn test_parse_version_throws_with_invalid_version() {
    assert!(parse_version("invalid").is_err());
    assert!(parse_version("1.1.1.1.1").is_err());
    assert!(parse_version("1.1.1.a").is_err());
}

pub fn utf8_safe_substring_len(s: &str, start_char_idx: usize, length: usize) -> Option<&str> {
    if length == 0 {
        return None;
    }
    let mut char_iter = s.char_indices();
    let start_byte_idx = char_iter.nth(start_char_idx)?.0;
    let end_byte_idx = char_iter.nth(length)?.0;
    s.get(start_byte_idx..end_byte_idx)
}

pub fn utf8_safe_substring(s: &str, start_char_idx: usize) -> Option<&str> {
    let mut char_iter = s.char_indices();
    let start_byte_idx = char_iter.nth(start_char_idx)?.0;
    s.get(start_byte_idx..)
}

#[test]
fn test_is_dir_empty_ignores_leftover_update_exe_and_dead_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("app");
    assert!(is_dir_empty(&dir));

    std::fs::create_dir(&dir).unwrap();
    assert!(is_dir_empty(&dir));

    std::fs::write(dir.join("Update.exe"), b"").unwrap();
    std::fs::write(dir.join(SWAP_LOCK_NAME), b"").unwrap();
    assert!(is_dir_empty(&dir));

    std::fs::write(dir.join("app.exe"), b"").unwrap();
    assert!(!is_dir_empty(&dir));

    std::fs::write(dir.join(".dead"), b"").unwrap();
    assert!(is_dir_empty(&dir));

    std::fs::remove_file(dir.join("app.exe")).unwrap();
    std::fs::remove_file(dir.join(".dead")).unwrap();
    std::fs::create_dir(dir.join("current")).unwrap();
    assert!(!is_dir_empty(&dir));
}
