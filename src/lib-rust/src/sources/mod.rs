use std::{
    path::Path,
    sync::{mpsc::Sender, Arc},
};

use crate::*;

mod file;
mod flow;
mod gitea;
mod github;
mod gitlab;
mod http;

pub use file::FileSource;
pub use flow::VelopackFlowSource;
pub use gitea::GiteaSource;
pub use github::GithubSource;
pub use gitlab::GitlabSource;
pub use http::HttpSource;

pub use crate::bundle::Manifest;

/// Abstraction for finding and downloading updates from a package source / repository.
/// An implementation may copy a file from a local repository, download from a web address,
/// or even use third party services and parse proprietary data to produce a package feed.
pub trait UpdateSource: Send + Sync {
    /// Retrieve the list of available remote releases from the package source. These releases
    /// can subsequently be downloaded with download_release_entry.
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error>;
    /// Download the specified VelopackAsset to the provided local file path.
    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error>;
    /// Download `length` bytes of the specified VelopackAsset, starting at `offset`. An update downloads only the parts
    /// of a package that the installed version does not have, if the source can do this.
    /// - This is one plain request for exactly these bytes, without retry, resume or checksum: the caller tries again,
    ///   and every byte is verified before it is used.
    /// - It is called from up to 4 threads at once.
    /// - A call asks for at most 1 MiB, or for one part of the package that is larger (at most 64 MiB).
    /// - `Error::NotSupported` means that this source cannot download ranges, and so does a result that is not exactly
    ///   `length` bytes: the whole package is then downloaded with `download_release_entry`. Any other error is a
    ///   failure, after which the call is made again.
    /// - A request that the server lets hang must fail by itself: no timeout is set around this method.
    fn download_release_entry_range(&self, _asset: &VelopackAsset, _offset: u64, _length: usize) -> Result<Vec<u8>, Error> {
        Err(Error::NotSupported("This source does not download ranges.".to_owned()))
    }
}

macro_rules! impl_update_source_for_pointer {
    ($pointer:ident) => {
        impl<T: UpdateSource + ?Sized> UpdateSource for $pointer<T> {
            fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
                (**self).get_release_feed(channel, app, staged_user_id)
            }

            fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
                (**self).download_release_entry(asset, local_file, progress_sender)
            }

            fn download_release_entry_range(&self, asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
                (**self).download_release_entry_range(asset, offset, length)
            }
        }
    };
}

impl_update_source_for_pointer!(Box);
impl_update_source_for_pointer!(Arc);

/// A source that does not provide any update capability.
#[derive(Clone)]
pub struct NoneSource {}

impl UpdateSource for NoneSource {
    fn get_release_feed(&self, _channel: &str, _app: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        Err(Error::NotSupported("None source does not checking release feed".to_owned()))
    }
    fn download_release_entry(&self, _asset: &VelopackAsset, _local_file: &Path, _progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        Err(Error::NotSupported("None source does not support downloads".to_owned()))
    }
}

/// Automatically delegates to the appropriate source based on the provided input string. If the input is a local path,
/// it will use a FileSource. If the input is a URL, it will detect GitHub, GitLab, or Gitea by domain and use the
/// appropriate source, otherwise it will use an HttpSource.
pub struct AutoSource {
    source: Arc<dyn UpdateSource>,
}

impl Clone for AutoSource {
    fn clone(&self) -> Self {
        AutoSource {
            source: Arc::clone(&self.source),
        }
    }
}

impl AutoSource {
    /// Create a new AutoSource with the specified input string.
    pub fn new(input: &str) -> AutoSource {
        let source: Arc<dyn UpdateSource> = if Self::is_http_url(input) {
            if let Ok(url) = url::Url::parse(input) {
                if let Some(host) = url.host_str() {
                    if host.eq_ignore_ascii_case("github.com") {
                        Arc::new(GithubSource::new(input, None, false))
                    } else if host.eq_ignore_ascii_case("gitlab.com") {
                        Arc::new(GitlabSource::new(input, None, false))
                    } else if host.eq_ignore_ascii_case("gitea.com") {
                        Arc::new(GiteaSource::new(input, None, false))
                    } else {
                        Arc::new(HttpSource::new(input))
                    }
                } else {
                    Arc::new(HttpSource::new(input))
                }
            } else {
                Arc::new(HttpSource::new(input))
            }
        } else {
            Arc::new(FileSource::new(input))
        };
        AutoSource { source }
    }

    fn is_http_url(url: &str) -> bool {
        match url::Url::parse(url) {
            Ok(url) => url.scheme().eq_ignore_ascii_case("http") || url.scheme().eq_ignore_ascii_case("https"),
            _ => false,
        }
    }
}

impl UpdateSource for AutoSource {
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        self.source.get_release_feed(channel, app, staged_user_id)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        self.source.download_release_entry(asset, local_file, progress_sender)
    }

    fn download_release_entry_range(&self, asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        self.source.download_release_entry_range(asset, offset, length)
    }
}

// --- Shared helpers for git-based sources ---

/// Given a list of releases (already fetched and filtered by the specific source),
/// downloads the releases.{channel}.json asset from each release, parses it,
/// and merges all assets into a single VelopackAssetFeed. A release without that asset is skipped; any other
/// failure is an error, because a feed without the releases that failed could offer the wrong version.
fn get_git_release_feed<F>(channel: &str, options: &download::HttpOptions, release_count: usize, get_asset_url: F) -> Result<VelopackAssetFeed, Error>
where
    F: Fn(usize, &str) -> Result<String, Error>,
{
    let releases_file_name = format!("releases.{}.json", channel);
    let mut all_assets: Vec<VelopackAsset> = Vec::new();

    for i in 0..release_count {
        let asset_url = match get_asset_url(i, &releases_file_name) {
            Ok(url) => url,
            Err(e) => {
                trace!("Skipping release {}: {}", i, e);
                continue;
            }
        };

        match download::download_url_as_string(&asset_url, Some(options)) {
            Ok(json) => all_assets.extend(serde_json::from_str::<VelopackAssetFeed>(&json)?.Assets),
            Err(Error::Network(e)) if matches!(*e, NetworkError::Http(ureq::Error::StatusCode(404))) => {
                trace!("Skipping release {}: {}", i, e);
            }
            Err(e) => return Err(e),
        }
    }

    Ok(VelopackAssetFeed { Assets: all_assets })
}

/// Downloads an asset file from a git release.
fn download_git_release_entry(
    asset_url: &str,
    options: &download::HttpOptions,
    local_file: &Path,
    progress_sender: Option<Sender<i16>>,
) -> Result<(), Error> {
    info!("About to download from URL '{}' to file '{:?}'", asset_url, local_file);
    download::download_url_to_file(asset_url, local_file, Some(options), move |p| {
        if let Some(progress_sender) = &progress_sender {
            let _ = progress_sender.send(p);
        }
    })?;
    Ok(())
}
