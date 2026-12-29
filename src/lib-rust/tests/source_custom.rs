//! A custom source written like in any other crate: CI compiles this file with the default features of the library.

use std::path::Path;
use std::sync::{mpsc::Sender, Arc};
use velopack::sources::{Manifest, RangeError, RangeReader, UpdateSource};
use velopack::{Error, VelopackAsset, VelopackAssetFeed};

const PACKAGE: &[u8] = b"0123456789";

struct MemorySource;

struct MemoryReader;

impl RangeReader for MemoryReader {
    fn len(&self) -> Option<u64> {
        Some(PACKAGE.len() as u64)
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), RangeError> {
        let start = offset as usize;
        let bytes = PACKAGE
            .get(start..start + buf.len())
            .ok_or_else(|| RangeError::Unavailable("outside the package".to_string()))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
}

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

    fn open_range_reader(&self, _asset: &VelopackAsset) -> Result<Option<Box<dyn RangeReader>>, Error> {
        Ok(Some(Box::new(MemoryReader)))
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

    let mut bytes = [0; 3];
    let reader = source.open_range_reader(&asset).unwrap().expect("a ranged reader");
    reader.read_exact_at(4, &mut bytes).unwrap();
    assert_eq!(&bytes, b"456");
}

#[test]
fn boxed_and_shared_sources_forward_every_method() {
    assert_is_the_memory_source(MemorySource);
    assert_is_the_memory_source(Box::new(MemorySource) as Box<dyn UpdateSource>);
    assert_is_the_memory_source(Arc::new(MemorySource) as Arc<dyn UpdateSource>);
}
