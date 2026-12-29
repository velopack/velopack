use crate::lockfile::LockFile;
use std::io::Result;
use std::path::{Path, PathBuf};

/// A temporary directory that is deleted when it is dropped. While it is in use it holds the lock file `<name>.lock`
/// beside it, so what a killed process leaves behind can be told apart from a directory in use, and is deleted by [`sweep`].
pub struct ScratchDir {
    path: PathBuf,
    lock: Option<LockFile>,
}

impl ScratchDir {
    /// Creates a new empty directory in `root`, after deleting the leftovers of killed processes there.
    pub fn create_in(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        sweep(root);
        let path = root.join(uuid::Uuid::new_v4().simple().to_string());
        let lock = LockFile::try_acquire_lock(lock_path(&path))?;
        std::fs::create_dir(&path)?;
        Ok(ScratchDir { path, lock: Some(lock) })
    }

    /// The path of the directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            remove(&self.path, lock);
        }
    }
}

/// Deletes every scratch directory in `root` that nobody holds. Errors are only logged.
pub fn sweep(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for lock_path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "lock")) {
        if let Ok(lock) = LockFile::try_acquire_lock_once(&lock_path) {
            remove(&lock_path.with_extension(""), lock);
        }
    }
}

fn lock_path(path: &Path) -> PathBuf {
    path.with_extension("lock")
}

/// Deletes the directory, then its lock file. The lock file stays when the directory could not be deleted, so a later sweep tries again.
fn remove(path: &Path, lock: LockFile) {
    if path.exists() {
        if let Err(e) = std::fs::remove_dir_all(path) {
            warn!("Failed to delete scratch directory '{}': {}", path.display(), e);
            return;
        }
    }
    drop(lock); // an open lock file cannot be deleted on Windows
    let _ = std::fs::remove_file(lock_path(path));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    const CHILD_ROOT: &str = "VELOPACK_SCRATCH_TEST_ROOT";

    fn count_entries(root: &Path) -> usize {
        std::fs::read_dir(root).unwrap().count()
    }

    #[test]
    fn scratch_dir_is_deleted_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("tmp");
        let scratch = ScratchDir::create_in(&root).unwrap();
        std::fs::write(scratch.path().join("file"), "data").unwrap();
        assert_eq!(count_entries(&root), 2);
        drop(scratch);
        assert_eq!(count_entries(&root), 0);
    }

    /// The other process of the test below: holds a scratch directory until it is killed.
    #[test]
    fn child_holds_a_scratch_dir() {
        let Some(root) = std::env::var_os(CHILD_ROOT) else { return };
        let _scratch = ScratchDir::create_in(Path::new(&root)).unwrap();
        println!("held");
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    #[test]
    fn sweep_deletes_only_what_a_killed_process_left() {
        let tmp = tempfile::tempdir().unwrap();
        let own = ScratchDir::create_in(tmp.path()).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "scratch::tests::child_holds_a_scratch_dir", "--nocapture"])
            .env(CHILD_ROOT, tmp.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(output.any(|line| line.unwrap().ends_with("held")));

        sweep(tmp.path());
        assert_eq!(count_entries(tmp.path()), 4, "both directories are in use");

        child.kill().unwrap();
        child.wait().unwrap();
        sweep(tmp.path());
        assert!(own.path().exists());
        assert_eq!(count_entries(tmp.path()), 2, "only the directory of the killed process is deleted");
    }
}
