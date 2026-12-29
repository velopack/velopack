//! Windows: takes a tree that a user prepared into the root of an app that this user may not write.
//!
//! A rename inside a volume keeps the owner and the access list of what it moves, so a tree that came out of a
//! profile could still be changed by its user when it is in Program Files. `adopt` gives the tree the owner and the
//! access list that it would have if it had been created in the root.
//!
//! Until then the user can change the tree, and put links into it. So what is moved, changed or read here is opened
//! by itself, never through a link, and is checked on its handle. A real path is one that such a handle gave: it is
//! in the `\\?\` form and has no link in it.

use anyhow::{ensure, Context, Result};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::addr_of_mut;
use velopack::store;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    GetKernelObjectSecurity, SetKernelObjectSecurity, SetSecurityDescriptorControl, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION,
    OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_AUTO_INHERIT_REQ,
};
use windows::Win32::Storage::FileSystem::{
    FileRenameInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, READ_CONTROL, WRITE_DAC,
    WRITE_OWNER,
};

/// The flag of a volume that keeps an owner and an access list for what is on it. FAT and exFAT do not.
const FILE_PERSISTENT_ACLS: u32 = 0x8;

/// What an entry gets from the place where it is created.
const OWNER_AND_ACCESS: OBJECT_SECURITY_INFORMATION =
    OBJECT_SECURITY_INFORMATION(OWNER_SECURITY_INFORMATION.0 | GROUP_SECURITY_INFORMATION.0 | DACL_SECURITY_INFORMATION.0);

/// The owner and the access list of a new folder and of a new file, each as a security descriptor.
struct Inherited {
    folder: Vec<u32>,
    file: Vec<u32>,
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

/// Opens what is at `path` itself, never what a link there leads to, with the given access rights. Returns it and
/// whether it is a directory. A link or junction is refused, and so is a file with a second name: the content and
/// the access list of a file are those of all its names.
fn open(path: &Path, access: FILE_ACCESS_RIGHTS) -> Result<(File, bool)> {
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
    let mut options = OpenOptions::new();
    options.access_mode(access.0).custom_flags(flags.0);
    let file = options.open(path).with_context(|| format!("Failed to open {path:?}"))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle(&file), &mut info) }?;
    ensure!(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0, "{path:?} is a link.");
    let is_dir = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    ensure!(is_dir || info.nNumberOfLinks == 1, "{path:?} has a second name.");
    Ok((file, is_dir))
}

/// The real path of what `file` is a handle of.
fn real_path(file: &File) -> Result<PathBuf> {
    // no path is longer
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetFinalPathNameByHandleW(handle(file), &mut buffer, FILE_NAME_NORMALIZED) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(std::io::Error::last_os_error()).context("Failed to get the path of an open file");
    }
    Ok(OsString::from_wide(&buffer[..length]).into())
}

/// Opens what is at the real path `path`, like `open`. It must really be there: if a folder on the way to it was
/// exchanged for a link, it is somewhere else.
fn open_at(path: &Path, access: FILE_ACCESS_RIGHTS) -> Result<(File, bool)> {
    let (file, is_dir) = open(path, access)?;
    ensure!(real_path(&file)?.as_os_str() == path.as_os_str(), "{path:?} is behind a link.");
    Ok((file, is_dir))
}

/// The real path of the directory at `path`, which must be a directory itself and no link to one.
pub fn real_dir(path: &Path) -> Result<PathBuf> {
    let (dir, is_dir) = open(path, FILE_READ_ATTRIBUTES)?;
    ensure!(is_dir, "{path:?} is not a directory.");
    real_path(&dir)
}

/// Opens the file with the path `path`, which has `/` separators, below the real directory `dir`, for reading.
pub fn open_file(dir: &Path, path: &str) -> Result<File> {
    let mut full = dir.to_path_buf();
    full.extend(path.split('/'));
    let (file, is_dir) = open_at(&full, FILE_GENERIC_READ)?;
    ensure!(!is_dir, "{full:?} is not a file.");
    Ok(file)
}

/// Moves the directory at the real path `from` to the real path `to`, where nothing is yet. That is a rename, so it
/// fails when `to` is on another volume, and while a file below `from` is open.
pub fn move_dir(from: &Path, to: &Path) -> Result<()> {
    let (dir, is_dir) = open_at(from, DELETE)?;
    ensure!(is_dir, "{from:?} is not a directory.");
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    let name_bytes = name.len() * size_of::<u16>();
    // The structure ends with the first character of the name, so this is room for the name and a terminating zero.
    // A buffer of u64 is aligned for it.
    let size = size_of::<FILE_RENAME_INFO>() + name_bytes;
    let mut buffer = vec![0u64; size.div_ceil(size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the buffer is zeroed, aligned for the structure and at least `size` bytes long, and the name ends
    // inside it. The zeroes say: no root directory, and nothing is replaced.
    let renamed = unsafe {
        addr_of_mut!((*info).FileNameLength).write(name_bytes as u32);
        addr_of_mut!((*info).FileName)
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        // through the handle, so that what is moved is what was checked
        SetFileInformationByHandle(handle(&dir), FileRenameInfo, info.cast(), size as u32)
    };
    renamed.with_context(|| format!("Failed to move {from:?} to {to:?}"))
}

/// Gives `current` of the prepared directory `dir`, and everything in it, the owner and the access list of what is
/// created in `dir`. Fails at a link, a junction, or a file with a second name, and leaves what those lead to as it
/// is. On a volume without access lists there is nothing to give, and only that check is made.
pub fn adopt(dir: &Path) -> Result<()> {
    let (home, is_dir) = open(dir, FILE_READ_ATTRIBUTES)?;
    ensure!(is_dir, "{dir:?} is not a directory.");
    let dir = real_path(&home)?;
    let mut flags = 0;
    unsafe { GetVolumeInformationByHandleW(handle(&home), None, None, None, Some(&mut flags), None) }?;
    let inherited = if flags & FILE_PERSISTENT_ACLS != 0 {
        Some(inherited(&dir)?)
    } else {
        None
    };
    adopt_entry(&dir.join("current"), inherited.as_ref())
}

/// The owner and the access list that a new folder and a new file get in `dir`. Windows works them out from what
/// the folders above `dir` pass on, and they are the same at every depth below it.
fn inherited(dir: &Path) -> Result<Inherited> {
    // two names: a folder that antivirus still holds keeps its name for a while after it is removed
    let (new_folder, new_file) = (dir.join(store::new_id()), dir.join(store::new_id()));
    fs::create_dir(&new_folder)?;
    let folder = descriptor(&new_folder);
    let removed_folder = fs::remove_dir(&new_folder);
    File::options().write(true).create_new(true).open(&new_file)?;
    let file = descriptor(&new_file);
    if let Err(e) = removed_folder.and(fs::remove_file(&new_file)) {
        // what is left goes with the directory
        warn!("Failed to remove what was created in {:?} to read its access list: {}", dir, e);
    }
    Ok(Inherited {
        folder: folder?,
        file: file?,
    })
}

/// The owner and the access list of what is at `path`, as a security descriptor that can be set on something else.
fn descriptor(path: &Path) -> Result<Vec<u32>> {
    let (file, _) = open(path, READ_CONTROL)?;
    let mut length = 0;
    // the first call only says how long the descriptor is
    let _ = unsafe { GetKernelObjectSecurity(handle(&file), OWNER_AND_ACCESS.0, None, 0, &mut length) };
    // a descriptor has to be aligned, which a buffer of u32 is
    let mut buffer = vec![0u32; (length as usize).div_ceil(size_of::<u32>())];
    let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
    // SAFETY: the buffer is at least `length` bytes long, and the second call works on the descriptor that the
    // first one wrote into it.
    unsafe {
        GetKernelObjectSecurity(handle(&file), OWNER_AND_ACCESS.0, Some(descriptor), length, &mut length)?;
        // without this request, setting the descriptor drops the flag that says that the access list is inherited
        SetSecurityDescriptorControl(descriptor, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERIT_REQ)?;
    }
    Ok(buffer)
}

/// Adopts what is at the real path `path`, and then what is in it: a folder that has the rights of the root can no
/// longer be changed by the user while its entries are worked on.
fn adopt_entry(path: &Path, inherited: Option<&Inherited>) -> Result<()> {
    let access = if inherited.is_some() {
        WRITE_DAC | WRITE_OWNER
    } else {
        FILE_READ_ATTRIBUTES
    };
    let (entry, is_dir) = open_at(path, access)?;
    if let Some(inherited) = inherited {
        let descriptor = if is_dir {
            &inherited.folder
        } else {
            &inherited.file
        };
        // SAFETY: the descriptor is one that `descriptor` returned, and the call only reads it
        unsafe {
            SetKernelObjectSecurity(
                handle(&entry),
                OWNER_AND_ACCESS,
                PSECURITY_DESCRIPTOR(descriptor.as_ptr().cast_mut().cast()),
            )
        }
        .with_context(|| format!("Failed to set the owner and the access list of {path:?}"))?;
    }
    if is_dir {
        for child in fs::read_dir(path)? {
            adopt_entry(&child?.path(), inherited)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A prepared directory in `folder` whose tree has access lists of its own: everyone may do everything with its
    /// entries, and they take nothing from the folders above. Returns it and the entries.
    fn prepared(folder: &Path) -> (PathBuf, Vec<PathBuf>) {
        let dir = folder.join(".velopack-0123456789abcdef0123456789abcdef");
        let current = dir.join("current");
        let deep = current.join("sub").join("deep");
        fs::create_dir_all(&deep).unwrap();
        fs::write(current.join("app.exe"), "the app").unwrap();
        fs::write(deep.join("data.bin"), "data").unwrap();
        let entries = vec![current.clone(), current.join("app.exe"), deep.clone(), deep.join("data.bin")];
        for entry in &entries {
            // a folder passes its list on, or what is in it would be left without one
            let everyone = if entry.is_dir() {
                "*S-1-1-0:(OI)(CI)F"
            } else {
                "*S-1-1-0:F"
            };
            let changed = Command::new("icacls")
                .arg(entry)
                .args(["/inheritance:r", "/grant", everyone])
                .output()
                .unwrap();
            assert!(changed.status.success(), "{changed:?}");
        }
        (dir, entries)
    }

    /// Whether what is at `path` has the owner and the access list of something that is created beside it.
    fn is_like_created(path: &Path) -> bool {
        let beside = path.with_file_name("created beside");
        if path.is_dir() {
            fs::create_dir(&beside).unwrap();
        } else {
            fs::write(&beside, "").unwrap();
        }
        let is_like = descriptor(path).unwrap() == descriptor(&beside).unwrap();
        if path.is_dir() {
            fs::remove_dir(&beside).unwrap();
        } else {
            fs::remove_file(&beside).unwrap();
        }
        is_like
    }

    #[test]
    fn a_tree_with_long_paths_gets_the_owner_and_the_access_list_of_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let (made, entries) = prepared(tmp.path());
        // a rename keeps the access lists, which icacls can only set on short paths
        let long = tmp.path().join("a".repeat(150)).join("b".repeat(150));
        fs::create_dir_all(&long).unwrap();
        let dir = long.join(made.file_name().unwrap());
        fs::rename(&made, &dir).unwrap();
        let entries: Vec<PathBuf> = entries.iter().map(|entry| dir.join(entry.strip_prefix(&made).unwrap())).collect();
        assert!(entries.iter().all(|entry| entry.as_os_str().len() > 260));
        for entry in &entries {
            assert!(!is_like_created(entry), "{entry:?} has no access list of its own");
        }

        adopt(&dir).unwrap();
        // parents first: what is created beside an entry takes from the folder that the entry is in
        for entry in &entries {
            assert!(is_like_created(entry), "{entry:?}");
        }
        assert!(is_like_created(&dir.join("current").join("sub")), "a folder that the test did not change");
    }

    #[test]
    fn on_a_volume_without_access_lists_nothing_is_set_and_links_are_still_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, entries) = prepared(tmp.path());
        let current = real_dir(&dir).unwrap().join("current");
        let before: Vec<_> = entries.iter().map(|entry| descriptor(entry).unwrap()).collect();
        // what `adopt` does on such a volume
        adopt_entry(&current, None).unwrap();
        let after: Vec<_> = entries.iter().map(|entry| descriptor(entry).unwrap()).collect();
        assert!(after == before, "an owner or an access list was set");

        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::hard_link(dir.join("current").join("app.exe"), outside.join("second name")).unwrap();
        let error = adopt_entry(&current, None).unwrap_err();
        assert!(format!("{error:#}").contains("has a second name"), "{error:#}");
        fs::remove_file(outside.join("second name")).unwrap();
        adopt_entry(&current, None).unwrap();

        let junction = dir.join("current").join("sub").join("junction");
        let made = Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let error = adopt_entry(&current, None).unwrap_err();
        assert!(format!("{error:#}").contains("is a link"), "{error:#}");
    }
}
