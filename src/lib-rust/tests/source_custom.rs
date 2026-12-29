//! A custom source written like in any other crate: CI compiles this file with the default features of the library.

use std::path::Path;
use std::sync::{mpsc::Sender, Arc};
use velopack::sources::{Manifest, UpdateSource};
use velopack::{Error, VelopackAsset, VelopackAssetFeed};

const PACKAGE: &[u8] = b"0123456789";

struct MemorySource;

impl UpdateSource for MemorySource {
    fn get_release_feed(&self, _channel: &str, app: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        let asset = VelopackAsset {
            PackageId: app.id.clone(),
            ..Default::default()
        };
        Ok(VelopackAssetFeed { Assets: vec![asset] })
    }

    fn download_release_entry(&self, _asset: &VelopackAsset, local_file: &Path, _progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        Ok(std::fs::write(local_file, PACKAGE)?)
    }

    fn download_release_entry_range(&self, _asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let start = offset as usize;
        let bytes = PACKAGE.get(start..start + length);
        Ok(bytes.ok_or_else(|| Error::NotSupported("outside the package".to_string()))?.to_vec())
    }
}

/// A source as it was written before sources could download ranges.
struct WholeSource;

impl UpdateSource for WholeSource {
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        MemorySource.get_release_feed(channel, app, staged_user_id)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        MemorySource.download_release_entry(asset, local_file, progress_sender)
    }
}

fn assert_is_the_memory_source(source: impl UpdateSource) {
    let app = Manifest {
        id: "MyApp".to_string(),
        ..Default::default()
    };
    let asset = source.get_release_feed("stable", &app, "").unwrap().Assets.remove(0);
    assert_eq!(asset.PackageId, "MyApp");

    let file = tempfile::NamedTempFile::new().unwrap();
    source.download_release_entry(&asset, file.path(), None).unwrap();
    assert_eq!(std::fs::read(file.path()).unwrap(), PACKAGE);

    assert_eq!(source.download_release_entry_range(&asset, 4, 3).unwrap(), b"456");
    assert!(matches!(source.download_release_entry_range(&asset, 8, 3), Err(Error::NotSupported(_))));
}

#[test]
fn boxed_and_shared_sources_forward_every_method() {
    assert_is_the_memory_source(MemorySource);
    assert_is_the_memory_source(Box::new(MemorySource) as Box<dyn UpdateSource>);
    assert_is_the_memory_source(Arc::new(MemorySource) as Arc<dyn UpdateSource>);
}

#[test]
fn a_source_without_the_range_method_does_not_support_ranges() {
    let asset = VelopackAsset::default();
    for source in [Box::new(WholeSource) as Box<dyn UpdateSource>, Box::new(Arc::new(WholeSource))] {
        assert!(matches!(source.download_release_entry_range(&asset, 0, 1), Err(Error::NotSupported(_))));
    }
}
