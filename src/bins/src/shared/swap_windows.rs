//! The one place where Windows replaces the `current` directory of an app, its stubs and its updater, with what a
//! prepared directory in the root of the app holds.

use crate::prepared::dir;
use crate::prepared::files::{Entry, Kind};
use crate::shared::{self, failpoint};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use velopack::{misc, store};

/// Replaces `current`, the stubs and the updater of the app at `root` with what the prepared directory with the given
/// id in `root` holds by the list `entries`. The app must still have the stamp `base_stamp`, for which the update was
/// made. The previous version ends up as `old` in the prepared directory, without its manifest and its main
/// executable `old_main_exe`. When this fails, the previous version is in its place, or it is still whole in the
/// prepared directory, where a recovery finds it. The caller holds the swap lock of the root.
pub fn replace(root: &Path, id: &str, base_stamp: &str, entries: &[Entry], old_main_exe: &str, elevated: bool) -> Result<()> {
    check_base(root, base_stamp)?;
    let dir = root.join(dir::dir_name(id));
    discard_others(root, id, elevated);
    swap(root, &dir, old_main_exe)?;
    move_stubs_and_updater(root, &dir, entries);
    Ok(())
}

/// Fails unless the app at `root` has the stamp `base_stamp`: an update is only for the version that it was made for.
pub fn check_base(root: &Path, base_stamp: &str) -> Result<()> {
    ensure!(
        store::base_stamp(root) == base_stamp,
        "The update was prepared for another version of the app than the one at {root:?}."
    );
    Ok(())
}

/// Makes sure that no prepared directory of `root` other than the one with the given id holds a previous version that
/// a recovery could put back in the place of the next one. An elevated process deletes those directories: they are
/// what elevated updates left there, and nobody else may delete them.
fn discard_others(root: &Path, id: &str, elevated: bool) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if !dir::id_of(&entry.file_name()).is_some_and(|other| other != id) {
            continue;
        }
        let other = entry.path();
        let discarded = if elevated {
            dir::remove_dir(&other, Some(root), true)
        } else {
            remove_file(&store::manifest_path(&other.join("old")))
        };
        if let Err(e) = discarded {
            warn!("Failed to discard what {:?} holds: {:#}", other, e);
        }
    }
}

/// Moves `current` of the app at `root` to `old` in the prepared directory `dir`, and `current` of `dir` into its
/// place. If that fails, the previous version is moved back.
fn swap(root: &Path, dir: &Path, old_main_exe: &str) -> Result<()> {
    let (current, new, old) = (store::app_path(root), dir.join("current"), dir.join("old"));
    let had_current = fs::symlink_metadata(&current).is_ok();
    if had_current {
        // while this fails, the app is as it was
        shared::retry_io_ex(|| fs::rename(&current, &old), 1000, 10).context(
            "Unable to start the update, because one or more running processes prevented it. Try again later, or if the issue persists, restart your computer.",
        )?;
    }
    failpoint::hit("between-renames");
    // the app is away during these tries, so they are short: antivirus may still read what was just written
    if let Err(e) = shared::retry_io_ex(|| fs::rename(&new, &current), 500, 30) {
        error!("Failed to move the new version into place ({}), putting the previous one back...", e);
        if had_current {
            if let Err(e) = shared::retry_io_ex(|| fs::rename(&old, &current), 1000, 10) {
                error!("Failed to put the previous version back ({}). It is in {:?}.", e, old);
            }
        }
        return Err(e).context("Unable to complete the update. Try again later, or if the issue persists, restart your computer.");
    }

    // The previous version is no app any more: a recovery knows a version by its manifest, and Windows would track the
    // shortcuts of the app to where its main executable went.
    let main_exe = (!old_main_exe.is_empty()).then(|| old.join(old_main_exe));
    for path in [Some(store::manifest_path(&old)), main_exe].into_iter().flatten() {
        if let Err(e) = remove_file(&path) {
            warn!("Failed to delete {:?} of the previous version: {:#}", path, e);
        }
    }
    Ok(())
}

/// Moves the stubs and the updater that the prepared directory `dir` has by the list `entries` into `root`. Each must
/// still be what the list says. What fails is only logged: the app runs without it, and the next update brings it
/// again.
fn move_stubs_and_updater(root: &Path, dir: &Path, entries: &[Entry]) {
    for entry in entries {
        let source = dir.join(&entry.path);
        let moved = match entry.path.split_once('/') {
            Some(("stubs", name)) => read_listed(&source, entry).and_then(|_| Ok(misc::retry_io(|| fs::rename(&source, root.join(name)))?)),
            Some(("updater", "Update.exe")) => read_listed(&source, entry).and_then(|content| replace_updater(root, &source, &content)),
            _ => continue,
        };
        if let Err(e) = moved {
            warn!("Failed to put '{}' in place: {:#}", entry.path, e);
        }
    }
}

/// Reads the listed file at `path`, which must have the content that the list says.
fn read_listed(path: &Path, entry: &Entry) -> Result<Vec<u8>> {
    // antivirus may still hold a file that was just written
    let content = misc::retry_io(|| fs::read(path))?;
    let is_listed = matches!(&entry.kind, Kind::File { sha256, .. } if Sha256::digest(&content)[..] == sha256[..]);
    ensure!(is_listed, "{path:?} is not what the file list says.");
    Ok(content)
}

/// Puts the updater at `new`, which has the given content, in the place of the one in `root`, unless that is the same.
/// The present one may be running, and an image that runs can be renamed but not replaced: it stays beside the new
/// one as `Update.exe.old`.
fn replace_updater(root: &Path, new: &Path, content: &[u8]) -> Result<()> {
    let (updater, old) = (root.join("Update.exe"), root.join("Update.exe.old"));
    let had_updater = match fs::read(&updater) {
        Ok(present) if present == content => return Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        _ => true,
    };
    if had_updater {
        fs::rename(&updater, &old)?;
    }
    failpoint::hit("updater-moved");
    if let Err(e) = misc::retry_io(|| fs::rename(new, &updater)) {
        if had_updater {
            fs::rename(&old, &updater).context("The previous updater could not be put back")?;
        }
        return Err(e.into());
    }
    Ok(())
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn write(path: PathBuf, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// An app of version 1 in a root, and version 2 in a prepared directory in that root.
    fn app_with_update(tmp: &Path) -> (PathBuf, PathBuf) {
        let (root, dir) = (tmp.join("App"), tmp.join("App").join(dir::dir_name(ID)));
        for (app, version) in [(root.join("current"), "1"), (dir.join("current"), "2")] {
            write(app.join("sq.version"), version);
            write(app.join("App.exe"), version);
            write(app.join("sub").join("data.bin"), version);
        }
        (root, dir)
    }

    fn file_entry(dir: &Path, path: &str, content: &str) -> Entry {
        write(dir.join(path), content);
        Entry {
            path: path.to_owned(),
            kind: Kind::File {
                sha256: Sha256::digest(content).into(),
                length: content.len() as u64,
            },
        }
    }

    #[test]
    fn the_new_version_takes_the_place_of_the_previous_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        swap(&root, &dir, "App.exe").unwrap();

        assert_eq!(read(root.join("current").join("sq.version")), "2");
        assert!(!dir.join("current").exists());
        let old = dir.join("old");
        assert_eq!(read(old.join("sub").join("data.bin")), "1");
        assert!(!old.join("sq.version").exists(), "a recovery could put the previous version back");
        assert!(!old.join("App.exe").exists(), "Windows could track a shortcut to it");
    }

    #[test]
    fn only_the_version_that_the_update_was_made_for_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        write(root.join("Update.exe"), "updater 1");
        let entries = [file_entry(&dir, "updater/Update.exe", "updater 2")];
        let stamp = store::base_stamp(&root);

        let error = replace(&root, ID, "1:1", &entries, "App.exe", false).unwrap_err();
        assert!(format!("{error:#}").contains("prepared for another version"), "{error:#}");
        assert_eq!(read(root.join("current").join("sq.version")), "1");
        assert_eq!(read(root.join("Update.exe")), "updater 1");
        assert_eq!(read(dir.join("current").join("sq.version")), "2");

        replace(&root, ID, &stamp, &entries, "App.exe", false).unwrap();
        assert_eq!(read(root.join("current").join("sq.version")), "2");
        assert_eq!(read(root.join("Update.exe")), "updater 2");
    }

    #[test]
    fn a_first_version_is_moved_into_an_empty_root() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        fs::remove_dir_all(root.join("current")).unwrap();
        swap(&root, &dir, "").unwrap();

        assert_eq!(read(root.join("current").join("sq.version")), "2");
        assert!(!dir.join("old").exists());
    }

    #[test]
    fn the_previous_version_is_put_back_when_the_new_one_cannot_be_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        // an open file in the new tree, as when antivirus scans it, blocks the second rename and not the first
        let scanned = fs::File::open(dir.join("current").join("sub").join("data.bin")).unwrap();
        let error = swap(&root, &dir, "App.exe").unwrap_err();
        assert!(format!("{error:#}").contains("Unable to complete the update"), "{error:#}");
        assert_eq!(read(root.join("current").join("sq.version")), "1");
        assert_eq!(read(root.join("current").join("App.exe")), "1");
        assert!(!dir.join("old").exists());
        assert_eq!(read(dir.join("current").join("sq.version")), "2", "the new tree is as it was");
        drop(scanned);

        swap(&root, &dir, "App.exe").unwrap();
        assert_eq!(read(root.join("current").join("sq.version")), "2");
    }

    #[test]
    fn a_previous_version_in_another_directory_is_never_put_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, _) = app_with_update(tmp.path());
        let others = ["a", "b"].map(|digit| root.join(dir::dir_name(&digit.repeat(32))));
        for other in &others {
            write(other.join("old").join("sq.version"), "0");
            write(other.join("old").join("App.exe"), "0");
        }
        write(root.join(".velopack-other").join("old").join("sq.version"), "not a prepared directory");

        discard_others(&root, ID, false);
        for other in &others {
            assert!(!other.join("old").join("sq.version").exists());
            assert!(
                other.join("old").join("App.exe").exists(),
                "only an elevated process deletes the directory"
            );
            write(other.join("old").join("sq.version"), "0");
        }
        discard_others(&root, ID, true);
        assert!(others.iter().all(|other| !other.exists()));

        assert_eq!(read(root.join(dir::dir_name(ID)).join("current").join("sq.version")), "2");
        assert_eq!(
            read(root.join(".velopack-other").join("old").join("sq.version")),
            "not a prepared directory"
        );
        assert_eq!(read(root.join("current").join("sq.version")), "1");
    }

    #[test]
    fn stubs_and_updater_are_moved_into_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        write(root.join("Update.exe"), "updater 1");
        write(root.join("App.exe"), "stub 1");
        let entries = [
            file_entry(&dir, "current/App.exe", "2"),
            file_entry(&dir, "stubs/App.exe", "stub 2"),
            file_entry(&dir, "stubs/Other.exe", "other stub"),
            file_entry(&dir, "updater/Update.exe", "updater 2"),
        ];
        move_stubs_and_updater(&root, &dir, &entries);

        assert_eq!(read(root.join("App.exe")), "stub 2");
        assert_eq!(read(root.join("Other.exe")), "other stub");
        assert_eq!(read(root.join("Update.exe")), "updater 2");
        assert_eq!(read(root.join("Update.exe.old")), "updater 1");
        assert_eq!(read(dir.join("current").join("App.exe")), "2", "the tree is not touched");

        // the next update overwrites the updater that the last one kept
        let entries = [file_entry(&dir, "updater/Update.exe", "updater 3")];
        move_stubs_and_updater(&root, &dir, &entries);
        assert_eq!(read(root.join("Update.exe")), "updater 3");
        assert_eq!(read(root.join("Update.exe.old")), "updater 2");
    }

    #[test]
    fn an_updater_that_is_the_same_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        write(root.join("Update.exe"), "updater");
        move_stubs_and_updater(&root, &dir, &[file_entry(&dir, "updater/Update.exe", "updater")]);
        assert_eq!(read(root.join("Update.exe")), "updater");
        assert!(!root.join("Update.exe.old").exists());
    }

    #[test]
    fn a_root_without_an_updater_gets_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        move_stubs_and_updater(&root, &dir, &[file_entry(&dir, "updater/Update.exe", "updater")]);
        assert_eq!(read(root.join("Update.exe")), "updater");
        assert!(!root.join("Update.exe.old").exists());
    }

    #[test]
    fn what_is_not_what_the_list_says_is_not_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, dir) = app_with_update(tmp.path());
        write(root.join("Update.exe"), "updater 1");
        write(root.join("App.exe"), "stub 1");
        let entries = [
            file_entry(&dir, "stubs/App.exe", "stub 2"),
            file_entry(&dir, "updater/Update.exe", "updater 2"),
        ];
        write(dir.join("stubs").join("App.exe"), "stub X");
        write(dir.join("updater").join("Update.exe"), "updater X");
        move_stubs_and_updater(&root, &dir, &entries);

        assert_eq!(read(root.join("App.exe")), "stub 1");
        assert_eq!(read(root.join("Update.exe")), "updater 1");
        assert!(!root.join("Update.exe.old").exists());
    }
}
