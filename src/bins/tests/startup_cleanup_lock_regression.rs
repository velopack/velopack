#![cfg(windows)]

use semver::Version;
use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};
use velopack::{bundle::Manifest, cleanup_old_packages_under_lock};

struct Fixture {
    root: TempDir,
    packages: Vec<(PathBuf, Manifest)>,
    current: Version,
    pending: Version,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::var_os("VELOPACK_TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root = Builder::new().prefix("velopack-startup-cleanup-").tempdir_in(base).unwrap();
        let packages = root.path().join("packages");
        fs::create_dir(&packages).unwrap();
        let mut files = Vec::new();
        for version in ["1.0.0", "2.0.0", "3.0.0", "4.0.0"] {
            let path = packages.join(format!("FixtureApp-{version}-full.nupkg"));
            fs::write(&path, version).unwrap();
            let manifest = Manifest {
                version: Version::parse(version).unwrap(),
                ..Default::default()
            };
            files.push((path, manifest));
        }
        Self {
            root,
            packages: files,
            current: Version::parse("2.0.0").unwrap(),
            pending: Version::parse("3.0.0").unwrap(),
        }
    }

    fn directory(&self) -> PathBuf {
        self.root.path().join("packages")
    }

    fn acquire_lock(&self) -> File {
        exclusive_lock(&self.directory().join(".velopack_lock"))
    }
}

fn exclusive_lock(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[test]
fn held_package_lock_skips_cleanup_then_release_allows_it() {
    let fixture = Fixture::new();
    let held = fixture.acquire_lock();

    assert!(!cleanup_old_packages_under_lock(
        &fixture.directory(),
        fixture.packages.clone(),
        &fixture.current,
        Some(&fixture.pending),
    ));
    for (path, _) in &fixture.packages {
        assert!(path.exists());
    }
    drop(held);

    assert!(cleanup_old_packages_under_lock(
        &fixture.directory(),
        fixture.packages.clone(),
        &fixture.current,
        Some(&fixture.pending),
    ));
    assert!(!fixture.packages[0].0.exists());
    assert!(fixture.packages[1].0.exists());
    assert!(fixture.packages[2].0.exists());
    assert!(!fixture.packages[3].0.exists());
    drop(fixture.acquire_lock());
}

#[test]
fn no_pending_version_keeps_only_the_current_full_package() {
    let fixture = Fixture::new();

    assert!(cleanup_old_packages_under_lock(
        &fixture.directory(),
        fixture.packages.clone(),
        &fixture.current,
        None,
    ));
    assert!(!fixture.packages[0].0.exists());
    assert!(fixture.packages[1].0.exists());
    assert!(!fixture.packages[2].0.exists());
    assert!(!fixture.packages[3].0.exists());
    drop(fixture.acquire_lock());
}

#[test]
fn unavailable_packages_directory_skips_cleanup() {
    let fixture = Fixture::new();

    assert!(!cleanup_old_packages_under_lock(
        &fixture.root.path().join("missing"),
        fixture.packages.clone(),
        &fixture.current,
        Some(&fixture.pending),
    ));
    for (path, _) in &fixture.packages {
        assert!(path.exists());
    }
}
