use std::{
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::Sender,
};

use crate::bundle::Manifest;
use crate::*;

use super::UpdateSource;

#[derive(Clone)]
/// Retrieves available updates from a local or network-attached disk. The directory
/// must contain one or more valid packages, as well as a 'releases.{channel}.json' index file.
pub struct FileSource {
    path: PathBuf,
}

impl FileSource {
    /// Create a new FileSource with the specified base directory.
    pub fn new<P: AsRef<Path>>(path: P) -> FileSource {
        let path = path.as_ref();
        FileSource { path: PathBuf::from(path) }
    }

    /// The file of `asset`. The feed can name one in a folder below the directory, but none outside of it.
    fn asset_path(&self, asset: &VelopackAsset) -> Result<PathBuf, Error> {
        #[cfg(windows)]
        let name = &asset.FileName.replace('\\', "/");
        #[cfg(not(windows))]
        let name = &asset.FileName;
        match names::check_path(name, names::PathRules::NATIVE) {
            Ok(()) => Ok(self.path.join(&asset.FileName)),
            Err(e) => Err(Error::NotSupported(format!(
                "The package is not in the directory '{}': {}",
                self.path.display(),
                e
            ))),
        }
    }
}

impl UpdateSource for FileSource {
    fn get_release_feed(&self, channel: &str, _: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        let releases_name = format!("releases.{}.json", channel);
        let releases_path = self.path.join(&releases_name);

        info!("Reading releases from file: {:?}", releases_path);
        let json = std::fs::read_to_string(releases_path)?;
        let feed: VelopackAssetFeed = serde_json::from_str(&json)?;
        Ok(feed)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        let asset_path = self.asset_path(asset)?;
        info!("About to copy from file '{:?}' to file '{:?}'", asset_path, local_file);
        if let Some(progress_sender) = &progress_sender {
            let _ = progress_sender.send(50);
        }
        std::fs::copy(asset_path, local_file)?;
        if let Some(progress_sender) = &progress_sender {
            let _ = progress_sender.send(100);
        }
        Ok(())
    }

    fn download_release_entry_range(&self, asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let asset_path = self.asset_path(asset)?;
        let mut file = File::open(&asset_path).map_err(|e| match e.kind() {
            // to try again does not help
            ErrorKind::NotFound => Error::NotSupported(format!("The file '{:?}' does not exist.", asset_path)),
            _ => e.into(),
        })?;
        if offset.saturating_add(length as u64) > file.metadata()?.len() {
            return Err(Error::NotSupported(format!("The range is outside of the file '{:?}'.", asset_path)));
        }
        let mut bytes = vec![0; length];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}
