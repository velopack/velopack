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
    DeleteChild,
    WriteDacl,
    WriteOwner,
    AddFile,
    AddDirectory,
    ReadData,
}

impl OtherPrincipalRight {
    fn icacls_name(self) -> &'static str {
        match self {
            Self::DeleteChild => "DC",
            Self::WriteDacl => "WDAC",
            Self::WriteOwner => "WO",
            Self::AddFile => "WD",
            Self::AddDirectory => "AD",
            Self::ReadData => "RD",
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

    /// Grant one right on exactly one fixture directory, without modifying an
    /// installation, an external path, or a recursively selected tree.
    pub fn grant_everyone(&self, target: Target, right: OtherPrincipalRight) {
        self.grant(target, right, false);
    }

    /// Also allow constructing an inheritable untrusted ACE on a fixture root
    /// or ancestor. Existing descendants may inherit it through Windows.
    pub fn grant_everyone_inheritable(&self, target: Target, right: OtherPrincipalRight) {
        self.grant(target, right, true);
    }

    fn grant(&self, target: Target, right: OtherPrincipalRight, inheritable: bool) {
        let path = match target {
            Target::Root => self.root().to_path_buf(),
            Target::Ancestor => self.ancestor(),
            Target::Stage => self.stage(),
            Target::PreparedStage => self.ancestor().join(".velopack-prepared"),
            Target::Backup => self.ancestor().join(".velopack-previous"),
            Target::ContentFile => self.stage().join("content.bin"),
            Target::Current => self.ancestor().join("current"),
            Target::CurrentFile => self.ancestor().join("current/app.bin"),
        };
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(metadata.file_attributes() & REPARSE_POINT == 0);
        assert!(metadata.is_dir() || matches!(target, Target::ContentFile | Target::CurrentFile) && metadata.is_file());
        let flags = if inheritable {
            "(OI)(CI)"
        } else {
            ""
        };
        icacls(&path, &["/grant", &format!("{EVERYONE}:{flags}({})", right.icacls_name())]);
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
