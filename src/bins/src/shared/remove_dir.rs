//! Best-effort directory removal.
//!
//! `std::fs::remove_dir_all` does the work when it can: on Windows it opens each entry relative to its parent with only
//! `DELETE` access, so it never follows a link that is swapped in mid-walk and does not ask for read access (which makes
//! antivirus scan every file, see #1129). It stops at the first entry it cannot delete though, so on Windows when it
//! fails we walk the tree ourselves and remove everything else, leaving only what is locked (and the directories holding
//! it). Elsewhere std's result stands: open and running files can be deleted there, so it only fails on real permission
//! problems.
//!
//! The fallback walk goes by path, so do not use these functions from a privileged process on a directory that a less
//! privileged user can write to: use `std::fs::remove_dir_all` there.

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::Path,
};

/// Removes `path` and everything in it. On Windows it continues past entries it cannot delete and returns the first such
/// failure once everything else is gone. A missing `path` is not an error; a link is removed without touching its target.
pub fn remove_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        #[cfg(windows)]
        Err(e) => remove_what_we_can(path, e),
        result => result,
    }
}

#[cfg(windows)]
fn remove_what_we_can(path: &Path, std_error: io::Error) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(meta) if meta.is_dir() => {}
        _ => return Err(std_error),
    }
    debug!("Could not remove {:?} in one go ({}), removing what we can.", path, std_error);
    let mut failures = Failures::default();
    remove_contents_walk(path, &mut failures);
    // If the directory is gone, whatever failed along the way was removed by someone else (e.g. a delete already
    // pending, which Windows reports as access denied).
    match remove_entry(path, true) {
        Ok(()) => Ok(()),
        Err(e) => {
            failures.record(path, e);
            failures.into_result()
        }
    }
}

/// Removes everything inside `path` but keeps `path` itself, continuing past entries it cannot delete.
pub fn remove_dir_contents<P: AsRef<Path>>(path: P) -> io::Result<()> {
    remove_dir_contents_impl(path.as_ref(), None)
}

/// Like [`remove_dir_contents`], but leaves the running executable alone if it lives directly in `path` (e.g. the
/// uninstalling Update.exe, which cannot be deleted while it runs and is removed later by a scheduled self-delete).
pub fn remove_dir_contents_except_self<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();
    let skip = current_exe_name_in(path);
    remove_dir_contents_impl(path, skip.as_deref())
}

fn remove_dir_contents_impl(path: &Path, skip: Option<&OsStr>) -> io::Result<()> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut failures = Failures::default();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                failures.record(path, e);
                continue;
            }
        };
        if skip.is_some_and(|skip| names_equal(&entry.file_name(), skip)) {
            continue;
        }
        let entry_path = entry.path();
        let result = match entry.file_type() {
            Ok(ft) if ft.is_dir() => remove_dir_all(&entry_path),
            Ok(ft) => remove_entry(&entry_path, is_dir_link(&ft)),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            failures.record(&entry_path, e);
        }
    }
    failures.into_result()
}

/// Bottom-up walk of everything below `dir` that removes what it can. Never follows links.
#[cfg(windows)]
fn remove_contents_walk(dir: &Path, failures: &mut Failures) {
    use walkdir::os::windows::FileTypeExt;
    let walker = walkdir::WalkDir::new(dir)
        .min_depth(1)
        .contents_first(true)
        .follow_links(false)
        .follow_root_links(false);
    for entry in walker {
        match entry {
            Ok(entry) => {
                let ft = entry.file_type();
                if let Err(e) = remove_entry(entry.path(), ft.is_dir() || ft.is_symlink_dir()) {
                    failures.record(entry.path(), e);
                }
            }
            Err(e) => {
                let at = e.path().unwrap_or(dir).to_path_buf();
                failures.record(&at, e.into());
            }
        }
    }
}

/// Removes one file, link or empty directory (`remove_dir` for directories and directory links, which removes a
/// junction or symlink without following it). Where Windows cannot delete with POSIX semantics (Windows 7, FAT/exFAT)
/// a read-only attribute blocks the delete, so clear it and try again. Briefly retry errors that usually clear up within
/// moments.
fn remove_entry(path: &Path, as_dir: bool) -> io::Result<()> {
    let remove = if as_dir {
        fs::remove_dir
    } else {
        fs::remove_file
    };
    let mut cleared_readonly = false;
    let mut retries = 0;
    loop {
        let e = match remove(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => e,
        };
        if e.kind() == io::ErrorKind::PermissionDenied && !cleared_readonly && clear_readonly(path) {
            cleared_readonly = true;
        } else if retries < MAX_RETRIES && is_transient(&e) {
            retries += 1;
            std::thread::yield_now();
        } else {
            return Err(e);
        }
    }
}

/// As many attempts as std's own remove_dir_all makes, yielding in between.
const MAX_RETRIES: usize = 50;

/// A brief sharing violation or a directory whose last children are still pending deletion, which std retries too, and
/// unlike std access denied: Windows reports that for an entry someone else is already deleting (delete pending).
#[cfg(windows)]
fn is_transient(e: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::DirectoryNotEmpty) || e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

#[cfg(not(windows))]
fn is_transient(_e: &io::Error) -> bool {
    false
}

#[cfg(windows)]
fn clear_readonly(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    let mut permissions = meta.permissions();
    if !permissions.readonly() {
        return false;
    }
    #[allow(clippy::permissions_set_readonly_false)] // Windows: only clears FILE_ATTRIBUTE_READONLY
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions).is_ok()
}

#[cfg(not(windows))]
fn clear_readonly(_path: &Path) -> bool {
    false
}

/// Junctions and directory symlinks, which on Windows need `remove_dir` (on unix every symlink is a file).
#[cfg(windows)]
fn is_dir_link(ft: &fs::FileType) -> bool {
    use std::os::windows::fs::FileTypeExt;
    ft.is_symlink_dir()
}

#[cfg(not(windows))]
fn is_dir_link(_ft: &fs::FileType) -> bool {
    false
}

fn names_equal(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

fn current_exe_name_in(dir: &Path) -> Option<OsString> {
    let exe = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let dir = fs::canonicalize(dir).ok()?;
    if exe.parent()? == dir {
        exe.file_name().map(|n| n.to_os_string())
    } else {
        None
    }
}

/// Keeps going past failures, logging each, and reports the first with a count of the rest.
#[derive(Default)]
struct Failures {
    first: Option<io::Error>,
    count: usize,
}

impl Failures {
    fn record(&mut self, path: &Path, e: io::Error) {
        // Something else removed it first, which is what we wanted.
        if e.kind() == io::ErrorKind::NotFound {
            return;
        }
        debug!("Could not remove {:?}: {}", path, e);
        self.count += 1;
        if self.first.is_none() {
            self.first = Some(io::Error::new(e.kind(), format!("{:?}: {}", path, e)));
        }
    }

    fn into_result(self) -> io::Result<()> {
        match self.first {
            None => Ok(()),
            Some(e) if self.count == 1 => Err(e),
            Some(e) => Err(io::Error::new(e.kind(), format!("{} (and {} more)", e, self.count - 1))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[cfg(windows)]
    use std::{os::windows::fs::OpenOptionsExt, process::Command};
    use walkdir::WalkDir;

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"data").unwrap();
    }

    /// Several levels, an empty dir, and entries sorting both before and after any given name.
    fn make_tree(root: &Path) {
        for top in ["a", "m", "z"] {
            for sub in ["a", "m", "z"] {
                for file in ["a.txt", "m.dll", "z.exe"] {
                    write(&root.join(top).join(sub).join(file));
                }
            }
            write(&root.join(top).join("file.txt"));
            fs::create_dir_all(root.join(top).join("empty")).unwrap();
        }
        write(&root.join("a.txt"));
        write(&root.join("z.txt"));
    }

    /// Everything left under root, relative with forward slashes, sorted.
    fn remaining(root: &Path) -> Vec<String> {
        let mut out: Vec<String> = WalkDir::new(root)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .map(|e| e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        out.sort();
        out
    }

    fn outside_with_sentinels(base: &Path) -> PathBuf {
        let outside = base.join("outside");
        write(&outside.join("keep.txt"));
        write(&outside.join("sub").join("keep.txt"));
        outside
    }

    fn assert_sentinels_intact(outside: &Path) {
        assert!(outside.join("keep.txt").is_file());
        assert!(outside.join("sub").join("keep.txt").is_file());
    }

    #[cfg(windows)]
    fn lock_exclusive(path: &Path) -> fs::File {
        fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    #[cfg(windows)]
    fn make_junction(link: &Path, target: &Path) {
        let out = Command::new("cmd.exe")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
    }

    #[test]
    fn removes_nested_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn missing_path_is_ok() {
        let tmp = tempfile::tempdir().unwrap();
        remove_dir_all(tmp.path().join("missing")).unwrap();
        remove_dir_contents(tmp.path().join("missing")).unwrap();
    }

    #[test]
    fn file_is_not_a_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file.txt");
        write(&file);
        assert!(remove_dir_all(&file).is_err());
        assert!(remove_dir_contents(&file).is_err());
        assert!(file.is_file());
    }

    #[test]
    fn removes_readonly_files_and_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let mut readonly = vec![root.join("a").join("a").join("a.txt"), root.join("z.txt")];
        // On Windows read-only is just an attribute, also on directories. On unix a read-only directory really does
        // forbid deleting what is in it.
        if cfg!(windows) {
            readonly.push(root.join("m").join("m"));
        }
        for path in readonly {
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions).unwrap();
        }
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn removes_unicode_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        write(&root.join("日本語").join("ファイル.txt"));
        write(&root.join("émoji 🚀").join("ünïcödé.dll"));
        write(&root.join("Ελληνικά.txt"));
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn removes_paths_longer_than_max_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let mut deep = root.clone();
        for i in 0..20 {
            deep.push(format!("directory_level_{:02}", i));
        }
        assert!(deep.as_os_str().len() > 300);
        write(&deep.join("deep.txt"));
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn contents_keeps_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        remove_dir_contents(&root).unwrap();
        assert!(root.is_dir());
        assert!(remaining(&root).is_empty());
    }

    #[test]
    fn contents_skip_is_top_level_and_case_insensitive_on_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        write(&root.join("Update.exe"));
        write(&root.join("m").join("Update.exe"));
        let skip = if cfg!(windows) {
            "update.EXE"
        } else {
            "Update.exe"
        };
        remove_dir_contents_impl(&root, Some(OsStr::new(skip))).unwrap();
        assert_eq!(remaining(&root), vec!["Update.exe"]);
    }

    #[test]
    fn except_self_only_skips_when_running_from_that_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(current_exe_name_in(tmp.path()), None);
        let exe = std::env::current_exe().unwrap();
        let name = current_exe_name_in(exe.parent().unwrap()).unwrap();
        assert!(names_equal(&name, exe.file_name().unwrap()));
    }

    #[test]
    fn two_removers_racing_both_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        for d in 0..10 {
            for f in 0..100 {
                write(&root.join(format!("d{}", d)).join(format!("f{}", f)));
            }
        }
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| remove_dir_all(&root));
            let b = s.spawn(|| remove_dir_all(&root));
            (a.join().unwrap(), b.join().unwrap())
        });
        a.unwrap();
        b.unwrap();
        assert!(!root.exists());
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let outside = outside_with_sentinels(tmp.path());
        std::os::unix::fs::symlink(&outside, root.join("dirlink")).unwrap();
        std::os::unix::fs::symlink(outside.join("keep.txt"), root.join("filelink")).unwrap();
        std::os::unix::fs::symlink(&outside, tmp.path().join("rootlink")).unwrap();
        remove_dir_all(&root).unwrap();
        remove_dir_all(tmp.path().join("rootlink")).unwrap();
        assert!(!root.exists());
        assert!(fs::symlink_metadata(tmp.path().join("rootlink")).is_err());
        assert_sentinels_intact(&outside);
    }

    /// A file that cannot be deleted keeps only itself and the directories holding it.
    #[cfg(windows)]
    #[test]
    fn locked_file_only_keeps_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let locked = lock_exclusive(&root.join("m").join("m").join("m.dll"));

        let err = remove_dir_all(&root).unwrap_err();
        assert!(err.to_string().contains("m.dll"), "{}", err);
        assert_eq!(remaining(&root), vec!["m", "m/m", "m/m/m.dll"]);

        drop(locked);
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    /// Antivirus and indexers open files with full sharing, which must not block the delete.
    #[cfg(windows)]
    #[test]
    fn removes_files_open_with_full_sharing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let open = fs::OpenOptions::new()
            .read(true)
            .share_mode(7)
            .open(root.join("m").join("m").join("m.dll"))
            .unwrap();
        remove_dir_all(&root).unwrap();
        drop(open);
        assert!(!root.exists());
    }

    #[cfg(windows)]
    #[test]
    fn removes_hidden_and_system_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        assert!(Command::new("attrib")
            .args(["+h", "+s", "+r"])
            .arg(root.join("m").join("file.txt"))
            .status()
            .unwrap()
            .success());
        assert!(Command::new("attrib").args(["+h", "+s"]).arg(root.join("z")).status().unwrap().success());
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[cfg(windows)]
    #[test]
    fn does_not_follow_junctions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let outside = outside_with_sentinels(tmp.path());
        make_junction(&root.join("m").join("link"), &outside);
        make_junction(&root.join("link"), &outside);
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
        assert_sentinels_intact(&outside);
    }

    /// Same, but with a locked file so the fallback walk does the work.
    #[cfg(windows)]
    #[test]
    fn fallback_does_not_follow_junctions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let outside = outside_with_sentinels(tmp.path());
        make_junction(&root.join("m").join("link"), &outside);
        make_junction(&root.join("z").join("link"), &outside);
        let locked = lock_exclusive(&root.join("a").join("a").join("a.txt"));
        assert!(remove_dir_all(&root).is_err());
        assert_eq!(remaining(&root), vec!["a", "a/a", "a/a/a.txt"]);
        assert_sentinels_intact(&outside);
        drop(locked);
        remove_dir_all(&root).unwrap();
        assert_sentinels_intact(&outside);
    }

    /// std ignores the read-only attribute, `RemoveDirectoryW` does not: the fallback has to clear it.
    #[cfg(windows)]
    #[test]
    fn fallback_removes_readonly_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        for path in [root.join("m"), root.join("m").join("m"), root.join("z").join("empty"), root.join("z.txt")] {
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions).unwrap();
        }
        let ro_dir = root.join("z").join("empty");
        assert!(
            fs::remove_dir(&ro_dir).is_err(),
            "a read-only directory should need its attribute cleared"
        );

        let locked = lock_exclusive(&root.join("a").join("a").join("a.txt"));
        assert!(remove_dir_all(&root).is_err());
        assert_eq!(remaining(&root), vec!["a", "a/a", "a/a/a.txt"]);
        drop(locked);
        remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[cfg(windows)]
    #[test]
    fn junction_root_removes_only_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = outside_with_sentinels(tmp.path());
        let link = tmp.path().join("link");
        make_junction(&link, &outside);
        remove_dir_all(&link).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_sentinels_intact(&outside);
    }

    /// The uninstall case: a running executable at the top level must not stop the rest (e.g. a stub sorting after it).
    #[cfg(windows)]
    #[test]
    fn contents_continue_past_running_exe() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        make_tree(&root);
        let exe = root.join("Update.exe");
        fs::copy(r"C:\Windows\System32\ping.exe", &exe).unwrap();
        write(&root.join("Zoom.exe"));
        let mut child = Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));

        let without_skip = remove_dir_contents(&root);
        let left = remaining(&root);
        let with_skip = remove_dir_contents_impl(&root, Some(OsStr::new("Update.exe")));
        let _ = child.kill();
        let _ = child.wait();

        assert!(without_skip.unwrap_err().to_string().contains("Update.exe"));
        assert_eq!(left, vec!["Update.exe"]);
        with_skip.unwrap();
    }
}
