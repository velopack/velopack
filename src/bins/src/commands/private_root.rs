//! Conservative, point-in-time checks for the proposed per-user staging model.
//!
//! These checks do not defend against the installation's own user, privileged
//! administrators, or access retained before permissions were tightened.

use anyhow::{bail, Context, Result};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{LocalFree, HANDLE, HLOCAL},
        Security::{
            Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT},
            GetAce, GetTokenInformation, IsValidAcl, IsValidSid, TokenElevation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
            TOKEN_USER,
        },
        Storage::FileSystem::{CreateDirectoryW, GetDriveTypeW, GetFileInformationByHandle, GetVolumeInformationW, BY_HANDLE_FILE_INFORMATION},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const REPARSE_POINT: u32 = 0x400;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const INHERIT_ONLY: u8 = 0x08;
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
// Generic write/all, delete, write DAC/owner, write data/EA/attributes and delete child.
const ROOT_DANGEROUS: u32 = 0x500d_0156;
// In ancestors, adding an unrelated sibling is harmless; changing attributes,
// removing/replacing the child or modifying the ACL is not.
const ANCESTOR_DANGEROUS: u32 = 0x500d_0150;

struct LocalAllocation(*mut core::ffi::c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn sid_string(sid: PSID) -> Result<String> {
    if sid.is_invalid() || !unsafe { IsValidSid(sid) }.as_bool() {
        bail!("Invalid security identifier");
    }
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text)? };
    let _memory = LocalAllocation(text.0.cast());
    Ok(unsafe { text.to_string()? })
}

fn current_user() -> Result<String> {
    let mut raw = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw)? };
    let token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let handle = HANDLE(token.as_raw_handle());

    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    unsafe {
        GetTokenInformation(
            handle,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )?
    };
    if elevation.TokenIsElevated != 0 {
        bail!("Elevated processes cannot use a per-user prepared stage");
    }

    let mut bytes = 0;
    let _ = unsafe { GetTokenInformation(handle, TokenUser, None, 0, &mut bytes) };
    if bytes < size_of::<TOKEN_USER>() as u32 {
        bail!("Unable to obtain the current user");
    }
    // TOKEN_USER contains pointers; allocate with native pointer alignment.
    let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    unsafe { GetTokenInformation(handle, TokenUser, Some(buffer.as_mut_ptr().cast()), bytes, &mut bytes)? };
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

fn is_trusted_sid(sid: PSID, user: &str) -> Result<bool> {
    let value = sid_string(sid)?;
    Ok(value == user || value == "S-1-5-18" || value == "S-1-5-32-544" || value == TRUSTED_INSTALLER)
}

fn check_security(file: &File, user: &str, ancestor: bool, no_other_access: bool) -> Result<()> {
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let result = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    if result.0 != 0 {
        return Err(std::io::Error::from_raw_os_error(result.0 as i32).into());
    }
    let _memory = LocalAllocation(descriptor.0);
    if !is_trusted_sid(owner, user)? || dacl.is_null() || !unsafe { IsValidAcl(dacl) }.as_bool() {
        bail!("Directory owner or DACL is not trusted");
    }
    let dangerous = if ancestor {
        ANCESTOR_DANGEROUS
    } else {
        ROOT_DANGEROUS
    };
    for index in 0..unsafe { (*dacl).AceCount } as u32 {
        let mut raw = ptr::null_mut();
        unsafe { GetAce(dacl, index, &mut raw)? };
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        // A deny ACE grants no access. Unknown or conditional ACEs fail closed.
        if header.AceType == 1 {
            continue;
        }
        if header.AceType != 0 {
            bail!("Unsupported DACL entry");
        }
        if header.AceSize < 16 {
            bail!("Malformed DACL entry");
        }
        let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        if ancestor && header.AceFlags & INHERIT_ONLY != 0 {
            continue;
        }
        if ace.Mask & dangerous == 0 && !(no_other_access && ace.Mask != 0) {
            continue;
        }
        // A SID begins at SidStart; check its length before passing it to Win32.
        let sid_ptr = ptr::addr_of!(ace.SidStart).cast::<u8>();
        let subauthorities = unsafe { *sid_ptr.add(1) } as usize;
        if 8 + 8 + 4 * subauthorities > ace.Header.AceSize as usize {
            bail!("Malformed DACL SID");
        }
        if !is_trusted_sid(PSID(sid_ptr.cast_mut().cast()), user)? {
            bail!("DACL grants incompatible rights to another principal");
        }
    }
    Ok(())
}

fn open_directory(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        // Pin the directory against replacement, while allowing child renames.
        .share_mode(3)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
        bail!("Not a normal directory: {:?}", path);
    }
    Ok(file)
}

fn descendant_components<'a>(root: &Path, path: &'a Path) -> Result<Vec<&'a OsStr>> {
    let relative = path.strip_prefix(root).context("Directory is outside the verified root")?;
    let components = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => bail!("Directory is not a normalized descendant of the verified root"),
        })
        .collect::<Result<Vec<_>>>()?;
    if components.is_empty() {
        bail!("Directory must be below the verified root");
    }
    Ok(components)
}

/// Point-in-time ACL/owner verification and pinned directory ancestors.
///
/// The existing per-user install is assumed private throughout its relevant
/// lifetime; this cannot detect handles obtained before permissions tightened.
pub struct PrivateRoot {
    root: PathBuf,
    user: String,
    _directories: Vec<File>,
}

impl PrivateRoot {
    /// Path whose ancestors are pinned and whose owner and DACL were checked.
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Reject elevated, remote, non-NTFS, reparse-point or non-private roots.
    pub fn open(root: &Path) -> Result<Self> {
        let user = current_user()?;
        let mut components = root.components();
        let drive = match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
                _ => bail!("Only local disk paths are eligible"),
            },
            _ => bail!("Installation root must be absolute"),
        };
        if !matches!(components.next(), Some(Component::RootDir)) || components.any(|part| !matches!(part, Component::Normal(_))) {
            bail!("Installation root is not a normalized absolute path");
        }
        let volume = format!("{}:\\", drive as char);
        let volume = wide(OsStr::new(&volume));
        if unsafe { GetDriveTypeW(PCWSTR(volume.as_ptr())) } != 3 {
            bail!("Installation is not on a local fixed disk");
        }
        let mut name = [0u16; 32];
        unsafe { GetVolumeInformationW(PCWSTR(volume.as_ptr()), None, None, None, None, Some(&mut name))? };
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        if !String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("NTFS") {
            bail!("Installation is not on NTFS");
        }

        let mut paths: Vec<_> = root.ancestors().map(Path::to_path_buf).collect();
        paths.reverse();
        let mut directories = Vec::new();
        for path in paths {
            let file = open_directory(&path).with_context(|| format!("Cannot pin {:?}", path))?;
            check_security(&file, &user, path != root, false).with_context(|| format!("Untrusted directory {:?}", path))?;
            directories.push(file);
        }
        Ok(Self {
            root: root.to_path_buf(),
            user,
            _directories: directories,
        })
    }

    /// Create a new direct child with an explicit, protected per-user DACL.
    pub fn create_directory(&self, path: &Path) -> Result<()> {
        if path.parent() != Some(self.root.as_path()) {
            bail!("Prepared directory must be a direct child of the verified root");
        }
        let sddl = format!("O:{}D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", self.user, self.user);
        let sddl = wide(OsStr::new(&sddl));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), 1, &mut descriptor, None)? };
        let _memory = LocalAllocation(descriptor.0);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = wide(path.as_os_str());
        unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes))? };
        Ok(())
    }

    /// Pin and check a direct child directory, such as the packages directory.
    pub fn open_child_directory(&self, path: &Path) -> Result<File> {
        if path.parent() != Some(self.root.as_path()) {
            bail!("Directory is outside the verified root");
        }
        let directory = open_directory(path)?;
        check_security(&directory, &self.user, false, false)?;
        Ok(directory)
    }

    fn open_descendant_directories(&self, path: &Path, include_leaf: bool) -> Result<Vec<File>> {
        let components = descendant_components(&self.root, path)?;
        let count = components.len() - usize::from(!include_leaf);
        let mut current = self.root.clone();
        let mut directories = Vec::with_capacity(count);
        for component in components.into_iter().take(count) {
            current.push(component);
            let directory = open_directory(&current).with_context(|| format!("Cannot pin {:?}", current))?;
            check_security(&directory, &self.user, false, false).with_context(|| format!("Untrusted directory {:?}", current))?;
            directories.push(directory);
        }
        Ok(directories)
    }

    /// Validate and pin every directory between the root and a descendant.
    /// Pins remain held until this guard is dropped.
    pub fn pin_descendant_directory(&mut self, path: &Path) -> Result<()> {
        let directories = self.open_descendant_directories(path, true)?;
        self._directories.extend(directories);
        Ok(())
    }

    /// Open a direct child file without following reparse points, rejecting
    /// untrusted ACLs and hard links. The returned handle denies writes.
    pub fn open_child_file(&self, path: &Path) -> Result<File> {
        if path.parent() != Some(self.root.as_path()) {
            bail!("File is outside the verified root");
        }
        let file = OpenOptions::new().read(true).share_mode(1).custom_flags(OPEN_REPARSE_POINT).open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
        if info.dwFileAttributes & REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
            bail!("File is a reparse point or has unexpected hard links");
        }
        check_security(&file, &self.user, false, false)?;
        Ok(file)
    }

    /// Reject unexpected ACLs or reparse points in a completed tree.
    pub fn check_tree(&self, stage: &Path) -> Result<()> {
        self.check_tree_inner(stage, false, None)
    }

    /// Check a nested tree only after validating and pinning all its parents.
    pub fn check_descendant_tree(&self, stage: &Path) -> Result<()> {
        let _parents = self.open_descendant_directories(stage, false)?;
        self.check_tree_entries(stage, false, None)
    }

    /// Validate a workspace while the caller exclusively holds its lease file.
    pub fn check_workspace_with_lease(&self, stage: &Path, lease: &File) -> Result<()> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(lease.as_raw_handle()), &mut info)? };
        if info.dwFileAttributes & REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
            bail!("Invalid workspace lease");
        }
        check_security(lease, &self.user, false, false)?;
        self.check_tree_inner(stage, false, Some(stage.join(".velopack-lease").as_path()))
    }

    /// Require the old current tree not to grant access to other principals.
    /// A protected prepared DACL must not silently remove such access.
    pub fn check_current_compatibility(&self, current: &Path) -> Result<()> {
        self.check_tree_inner(current, true, None)
    }

    fn check_tree_inner(&self, stage: &Path, no_other_access: bool, held_lease: Option<&Path>) -> Result<()> {
        if stage.parent() != Some(self.root.as_path()) {
            bail!("Prepared directory is outside the verified root");
        }
        self.check_tree_entries(stage, no_other_access, held_lease)
    }

    fn check_tree_entries(&self, stage: &Path, no_other_access: bool, held_lease: Option<&Path>) -> Result<()> {
        let mut pending = vec![stage.to_path_buf()];
        while let Some(path) = pending.pop() {
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_attributes() & REPARSE_POINT != 0 {
                bail!("Reparse point in prepared tree");
            }
            if metadata.is_dir() {
                let directory = open_directory(&path)?;
                check_security(&directory, &self.user, false, no_other_access)?;
                for entry in fs::read_dir(&path)? {
                    let child = entry?.path();
                    if held_lease != Some(child.as_path()) {
                        pending.push(child);
                    }
                }
            } else if metadata.is_file() {
                let file = OpenOptions::new().read(true).share_mode(1).custom_flags(OPEN_REPARSE_POINT).open(&path)?;
                if file.metadata()?.file_attributes() & REPARSE_POINT != 0 {
                    bail!("Reparse point in prepared tree");
                }
                check_security(&file, &self.user, false, no_other_access)?;
            } else {
                bail!("Unexpected entry in prepared tree");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendant_components_reject_roots_siblings_and_parent_traversal() {
        let root = Path::new(r"C:\private\app");
        let valid = Path::new(r"C:\private\app\current\versions\2.0.0");
        assert_eq!(
            descendant_components(root, valid).unwrap(),
            vec![OsStr::new("current"), OsStr::new("versions"), OsStr::new("2.0.0")]
        );
        for invalid in [
            r"C:\private\app",
            r"C:\private\application\current",
            r"C:\private\app\current\..\..\outside",
            r"D:\private\app\current",
            r"\\server\share\current",
        ] {
            assert!(descendant_components(root, Path::new(invalid)).is_err(), "{invalid}");
        }
    }
}
