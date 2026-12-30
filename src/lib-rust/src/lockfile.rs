use std::fs::{File, OpenOptions};
use std::io::Result;
use std::path::{Path, PathBuf};

/// An exclusive lock on a file, which keeps other processes and other holders in this process out.
/// The lock is released when the `LockFile` is dropped. The file itself is not deleted.
pub struct LockFile {
    _file: File,
}

impl LockFile {
    /// Creates a new `LockFile` with the given file path, retrying for about 2 seconds while the lock is held.
    pub fn try_acquire_lock<P: Into<PathBuf>>(path: P) -> Result<Self> {
        let path: PathBuf = path.into();
        crate::misc::retry_io(|| Self::try_acquire_lock_once(&path))
    }

    /// Creates a new `LockFile` with the given file path, failing at once if the lock is held.
    pub fn try_acquire_lock_once<P: Into<PathBuf>>(path: P) -> Result<Self> {
        let path: PathBuf = path.into();
        Ok(LockFile {
            _file: Self::open_exclusive(&path)?,
        })
    }

    #[cfg(unix)]
    fn open_exclusive(path: &Path) -> Result<File> {
        use std::os::fd::AsRawFd;

        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(file)
    }

    #[cfg(windows)]
    fn open_exclusive(path: &Path) -> Result<File> {
        use std::os::windows::fs::OpenOptionsExt;

        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path)
    }
}

#[cfg(unix)]
impl Drop for LockFile {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;

        // closing is not enough: a process that another thread is just starting has a copy of the file until its exec
        unsafe { libc::flock(self._file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_held_lock_fails_a_second_attempt_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".velopack_lock");
        let held = LockFile::try_acquire_lock_once(&path).unwrap();
        for _ in 0..2 {
            // the second round checks that closing the failed attempt did not release the held lock
            let started = Instant::now();
            assert!(LockFile::try_acquire_lock_once(&path).is_err());
            assert!(started.elapsed() < Duration::from_millis(300), "took {:?}", started.elapsed());
        }
        drop(held);
        assert!(path.exists(), "the lock file is not deleted");
        assert!(LockFile::try_acquire_lock_once(&path).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_lock_is_free_while_a_copy_of_its_file_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".velopack_lock");
        let held = LockFile::try_acquire_lock_once(&path).unwrap();
        let _copy = held._file.try_clone().unwrap();
        drop(held);
        assert!(LockFile::try_acquire_lock_once(&path).is_ok());
    }
}
