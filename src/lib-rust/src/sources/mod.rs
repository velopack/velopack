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
mod range;

pub use file::FileSource;
pub use flow::VelopackFlowSource;
pub use gitea::GiteaSource;
pub use github::GithubSource;
pub use gitlab::GitlabSource;
pub use http::HttpSource;
pub use range::{RangeError, RangeReader};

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
    /// Opens byte-range access to the specified VelopackAsset, used by chunk-based updates to fetch only
    /// the parts of a package that are not already installed. Returns `None` when ranged access is not
    /// available for this asset, in which case the full package is downloaded instead.
    fn open_range_reader(&self, _asset: &VelopackAsset) -> Result<Option<Box<dyn RangeReader>>, Error> {
        Ok(None)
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

            fn open_range_reader(&self, asset: &VelopackAsset) -> Result<Option<Box<dyn RangeReader>>, Error> {
                (**self).open_range_reader(asset)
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

    fn open_range_reader(&self, asset: &VelopackAsset) -> Result<Option<Box<dyn RangeReader>>, Error> {
        self.source.open_range_reader(asset)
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

/// Opens ranged access to an asset of a git release through the pooled range agent.
fn open_git_range_reader(asset_url: &str, options: &download::HttpOptions) -> Result<Option<Box<dyn RangeReader>>, Error> {
    info!("Opening ranged access to URL '{}'", asset_url);
    let reader =
        download::HttpRangeReader::open(download::create_range_agent(), asset_url, &options.Headers).map_err(|e| Error::Other(e.to_string()))?;
    Ok(Some(Box::new(reader)))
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
