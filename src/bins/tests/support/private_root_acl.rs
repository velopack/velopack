//! Isolated Windows ACL fixtures for private-stage security regressions.
//!
//! These helpers do not call the production gate or prove that an ACL is safe.
//! Each mutation is restricted to a freshly created temporary test tree.

#![cfg(windows)]

use std::{
    fs, io,
    os::windows::fs::symlink_dir,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::{Builder, TempDir};

const REPARSE_POINT: u32 = 0x400;
const EVERYONE: &str = "*S-1-1-0";

/// Minimal rights that can let another principal replace or mutate a stage.
#[derive(Clone, Copy)]
pub enum OtherPrincipalRight {
    Delete,
    DeleteChild,
    WriteDacl,
    WriteOwner,
    WriteAttributes,
    WriteExtendedAttributes,
    AddFile,
    AddDirectory,
    ReadData,
    GenericWrite,
    Modify,
}

impl OtherPrincipalRight {
    fn icacls_name(self) -> &'static str {
        match self {
            Self::Delete => "D",
            Self::DeleteChild => "DC",
            Self::WriteDacl => "WDAC",
            Self::WriteOwner => "WO",
            Self::WriteAttributes => "WA",
            Self::WriteExtendedAttributes => "WEA",
            Self::AddFile => "WD",
            Self::AddDirectory => "AD",
            Self::ReadData => "RD",
            Self::GenericWrite => "GW",
            Self::Modify => "M",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Target {
    Root,
    Ancestor,
    Stage,
    PreparedStage,
    Backup,
    ContentFile,
    Current,
    CurrentFile,
    MaterializedVersion,
}

pub struct PrivateRootFixture {
    root: TempDir,
}

impl PrivateRootFixture {
    /// Protect the fresh root's DACL and grant the current account, SYSTEM, and
    /// Administrators full access; created children inherit that private ACL.
    pub fn new() -> Self {
        let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root = Builder::new().prefix("velopack-private-acl-test-").tempdir_in(base).unwrap();
        let user_sid = current_user_sid();
        icacls(
            root.path(),
            &[
                "/inheritance:r",
                "/grant:r",
                &format!("*{user_sid}:(OI)(CI)F"),
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
            ],
        );
        let ancestor = root.path().join("ancestor");
        let stage = ancestor.join("stage");
        fs::create_dir(&ancestor).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("content.bin"), b"fixture content").unwrap();
        Self { root }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn ancestor(&self) -> PathBuf {
        self.root().join("ancestor")
    }

    pub fn stage(&self) -> PathBuf {
        self.ancestor().join("stage")
    }

    /// Create a link whose target is outside the stage but still inside this
    /// fixture. The caller must handle unavailable Windows symlink privilege.
    pub fn replace_stage_with_symlink(&self) -> io::Result<PathBuf> {
        let target = self.root().join("link-target");
        fs::create_dir(&target)?;
        fs::write(target.join("canary"), b"untouched target")?;
        fs::remove_dir_all(self.stage())?;
        symlink_dir(&target, self.stage())?;
        Ok(target)
    }

    /// Create an NTFS junction without requiring symbolic-link privilege.
    pub fn replace_stage_with_junction(&self) -> io::Result<PathBuf> {
        let target = self.root().join("junction-target");
        fs::create_dir(&target)?;
        fs::write(target.join("canary"), b"untouched target")?;
        fs::remove_dir_all(self.stage())?;
        create_junction(&self.stage(), &target)?;
        Ok(target)
    }

    /// Grant one right on exactly one fixture directory, without modifying an
    /// installation, an external path, or a recursively selected tree.
    pub fn grant_everyone(&self, target: Target, right: OtherPrincipalRight) {
        self.grant(target, right, "");
    }

    /// Also allow constructing an inheritable untrusted ACE on a fixture root
    /// or ancestor. Existing descendants may inherit it through Windows.
    pub fn grant_everyone_inheritable(&self, target: Target, right: OtherPrincipalRight) {
        self.grant(target, right, "(OI)(CI)");
    }

    /// Grant rights that apply only to inheriting descendants, not this directory.
    pub fn grant_everyone_inherit_only(&self, target: Target, right: OtherPrincipalRight) {
        self.grant(target, right, "(OI)(CI)(IO)");
    }

    /// Keep a private child from inheriting subsequently added parent grants.
    pub fn protect_ancestor(&self) {
        icacls(&self.ancestor(), &["/inheritance:d"]);
    }

    fn grant(&self, target: Target, right: OtherPrincipalRight, flags: &str) {
        let path = match target {
            Target::Root => self.root().to_path_buf(),
            Target::Ancestor => self.ancestor(),
            Target::Stage => self.stage(),
            Target::PreparedStage => self.ancestor().join(".velopack-prepared"),
            Target::Backup => self.ancestor().join(".velopack-previous"),
            Target::ContentFile => self.stage().join("content.bin"),
            Target::Current => self.ancestor().join("current"),
            Target::CurrentFile => self.ancestor().join("current/app.bin"),
            Target::MaterializedVersion => self.ancestor().join("current/versions/2.0.0"),
        };
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(metadata.file_attributes() & REPARSE_POINT == 0);
        assert!(metadata.is_dir() || matches!(target, Target::ContentFile | Target::CurrentFile) && metadata.is_file());
        icacls(&path, &["/grant", &format!("{EVERYONE}:{flags}({})", right.icacls_name())]);
    }
}

/// Create a junction in a disposable fixture without symbolic-link privilege.
///
/// Both paths are absolute and use native separators before `mklink`. A leftover
/// `/` is rejected because `cmd /c` would treat it as a switch. Arguments stay
/// separate so this does not reintroduce `cmd /c` quote stripping.
pub fn create_junction(link: &Path, target: &Path) -> io::Result<()> {
    let link = native_mklink_path(link)?;
    let target = native_mklink_path(target)?;
    let output = Command::new(system_tool("cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "mklink /J failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn native_mklink_path(path: &Path) -> io::Result<PathBuf> {
    // `join` keeps a `/` inside a single pushed segment. Rebuild from components
    // so the command line cannot contain `current/versions`.
    let absolute = std::env::current_dir()?.join(path);
    let mut native = PathBuf::new();
    for component in absolute.components() {
        native.push(component.as_os_str());
    }
    let text = native
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "junction path is not Unicode"))?;
    if text.contains('/') || !native.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing mklink path that is not an absolute native-separator path: {text}"),
        ));
    }
    Ok(native)
}

#[cfg(test)]
mod tests {
    use super::native_mklink_path;

    #[test]
    fn mklink_paths_drop_forward_slashes() {
        let slashy = std::env::temp_dir().join("current/versions");
        let native = native_mklink_path(&slashy).unwrap();
        let text = native.to_str().unwrap();
        assert!(native.is_absolute(), "{text}");
        assert!(!text.contains('/'), "{text}");
        assert!(text.ends_with(r"\current\versions"), "{text}");
    }
}

fn system_tool(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
        .join("System32")
        .join(name)
}

fn current_user_sid() -> String {
    let output = Command::new(system_tool("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    assert!(output.status.success(), "whoami failed: {}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    let sid = text.split('"').nth(3).expect("whoami user SID in CSV");
    assert!(sid.starts_with("S-1-") && sid.bytes().all(|b| b.is_ascii_digit() || b == b'S' || b == b'-'));
    sid.to_owned()
}

fn icacls(path: &Path, args: &[&str]) {
    let output = Command::new(system_tool("icacls.exe")).arg(path).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "icacls failed for {}: {} {}",
        path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
