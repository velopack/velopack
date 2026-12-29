//! An installed app with an update that is ready for it, as a download leaves them.

use super::package::*;
use std::fs::{self, File};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tempfile::{tempdir, TempDir};
use velopack::locator::VelopackLocator;
use velopack::store::{self, Record};
use velopack_bins::commands;
use velopack_bins::prepared::dir;

pub struct Update {
    pub tmp: TempDir,
    pub app_id: String,
    pub store: PathBuf,
    /// The resolved root of the installed app.
    pub root: PathBuf,
    pub id: String,
    /// The prepared directory.
    pub dir: PathBuf,
    /// The new version as its package has it.
    pub tree: Tree,
}

/// Installs version 1.0.0 of an app in a temporary folder and stages version 2.0.0 from its whole package.
pub fn prepare_update(app_id: &str) -> Update {
    let tmp = tempdir().unwrap();
    let folder = store::resolve_root(tmp.path());
    let store = folder.join("store");
    let mut rng = Rng(7);
    let installed = random_tree(&mut rng, app_id, "1.0.0", 3);
    let root = install(&folder.join("apps"), app_id, &installed);
    // An installed app is older than its update. The manifests of both versions have the same size, so only their times differ.
    let manifest = store::manifest_path(&store::app_path(&root));
    let a_minute_ago = SystemTime::now() - Duration::from_secs(60);
    File::options().write(true).open(manifest).unwrap().set_modified(a_minute_ago).unwrap();
    let tree = next_version(&mut rng, app_id, "2.0.0", &installed);
    let package = pack(app_id, "2.0.0", &tree);

    let stage = || commands::stage(&store, &root, app_id, &package.asset, true, false, &|_| {}).unwrap();
    assert!(!stage(), "the package has to be downloaded first");
    let (id, _) = store::read_records(&store).pop().unwrap();
    let dir = dir::locate(&store, &id, &root).unwrap();
    fs::write(dir.join("package.nupkg"), &package.bytes).unwrap();
    assert!(stage());
    Update {
        tmp,
        app_id: app_id.to_owned(),
        store,
        root,
        id,
        dir,
        tree,
    }
}

impl Update {
    pub fn record_path(&self) -> PathBuf {
        store::record_path(&self.store, &self.id)
    }

    pub fn record(&self) -> Option<Record> {
        Record::read(&self.record_path()).ok().flatten()
    }

    /// The files and links of the installed app, by their paths relative to the folder of its root.
    pub fn installed(&self) -> Tree {
        let name = self.root.file_name().unwrap().to_str().unwrap();
        let mut tree = read_tree(self.root.parent().unwrap(), &[name]);
        // on Windows the prepared directories are inside the root
        tree.retain(|path, _| !path.contains("/.velopack-"));
        tree
    }

    /// The locator of the installed app.
    pub fn locator(&self) -> VelopackLocator {
        // the update binary of an AppImage finds the app where the image is mounted, which a test has not
        #[cfg(target_os = "linux")]
        {
            let config = velopack::locator::VelopackLocatorConfig {
                RootAppDir: self.root.clone(),
                ..Default::default()
            };
            let manifest = velopack::bundle::read_manifest_from_string(&super::manifest_of(&self.app_id, "1.0.0")).unwrap();
            VelopackLocator::new_with_manifest(config, manifest)
        }
        #[cfg(not(target_os = "linux"))]
        {
            use velopack::locator::{auto_locate_app_manifest, LocationContext};
            auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(self.root.clone(), None)).unwrap()
        }
    }

    /// Checks that nothing is left of the update.
    pub fn assert_deleted(&self) {
        assert!(!self.record_path().exists(), "the record is left");
        assert!(dir::locate(&self.store, &self.id, &self.root).is_none(), "the directory is left");
    }
}
