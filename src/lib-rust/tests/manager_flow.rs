use std::path::{Path, PathBuf};
use std::{fs, sync::mpsc::Sender};

use velopack::sources::{Manifest, UpdateSource};
use velopack::{locator::VelopackLocatorConfig, Error, UpdateCheck, UpdateManager, VelopackAsset, VelopackAssetFeed};

fn test_manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("test")
        .join("fixtures")
        .join("Test.Squirrel-App.nuspec")
}

/// An installed app of version 1.0.0 in `folder`.
fn installed(folder: &Path) -> VelopackLocatorConfig {
    let root_dir = folder.join("root");
    let packages_dir = root_dir.join("packages");
    let current_binary_dir = root_dir.join("current");
    let update_exe_path = root_dir.join("Update.exe");

    fs::create_dir_all(&packages_dir).unwrap();
    fs::create_dir_all(&current_binary_dir).unwrap();
    fs::write(&update_exe_path, []).unwrap();

    VelopackLocatorConfig {
        RootAppDir: root_dir,
        UpdateExePath: update_exe_path,
        PackagesDir: packages_dir,
        ManifestPath: test_manifest_path(),
        CurrentBinaryDir: current_binary_dir,
        IsPortable: true,
    }
}

#[test]
fn new_flow_creates_manager_without_explicit_source() {
    let temp_dir = tempfile::tempdir().unwrap();
    let manager = UpdateManager::new_flow(None, Some(installed(temp_dir.path()))).unwrap();

    assert_eq!(manager.get_app_id(), "Test.Squirrel-App");
    assert_eq!(manager.get_current_version_as_string(), "1.0.0");
    assert_eq!(
        manager.get_current_release_notes_markdown().as_deref(),
        Some("# Release 1.0.0\n\n- Initial release")
    );
    assert_eq!(
        manager.get_current_release_notes_html().as_deref(),
        Some("<h1>Release 1.0.0</h1>\n<ul>\n<li>Initial release</li>\n</ul>")
    );
}

/// A source with a feed of the given types and versions of assets.
struct FeedSource(&'static [(&'static str, &'static str)]);

impl UpdateSource for FeedSource {
    fn get_release_feed(&self, _channel: &str, _app: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        let asset = |(kind, version): &(&str, &str)| VelopackAsset {
            Type: kind.to_string(),
            Version: version.to_string(),
            ..Default::default()
        };
        Ok(VelopackAssetFeed {
            Assets: self.0.iter().map(asset).collect(),
        })
    }

    fn download_release_entry(&self, _asset: &VelopackAsset, _local_file: &Path, _progress: Option<Sender<i16>>) -> Result<(), Error> {
        unreachable!()
    }
}

/// A feed keeps the delta packages of an older vpk, for apps with a library before v2.
#[test]
fn delta_packages_in_a_feed_are_ignored() {
    let temp_dir = tempfile::tempdir().unwrap();
    let check = |feed| {
        let manager = UpdateManager::new(FeedSource(feed), None, Some(installed(temp_dir.path()))).unwrap();
        manager.check_for_updates().unwrap()
    };
    let UpdateCheck::UpdateAvailable(update) = check(&[("Delta", "3.0.0"), ("Full", "2.0.0"), ("Delta", "2.0.0")]) else {
        panic!("no update was found")
    };
    assert_eq!(
        (update.TargetFullRelease.Type.as_str(), update.TargetFullRelease.Version.as_str()),
        ("Full", "2.0.0")
    );
    assert!(matches!(check(&[("Delta", "3.0.0")]), UpdateCheck::RemoteIsEmpty));
}
