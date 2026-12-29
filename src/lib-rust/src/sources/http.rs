use std::{path::Path, sync::mpsc::Sender};

use crate::bundle::Manifest;
use crate::download::{HttpOptions, RangeClient};
use crate::*;

use super::UpdateSource;

#[derive(Clone)]
/// Retrieves updates from a static file host or other web server.
/// Will perform a request for '{baseUri}/RELEASES' to locate the available packages,
/// and provides query parameters to specify the name of the requested package.
pub struct HttpSource {
    url: String,
    options: Option<HttpOptions>,
    ranges: RangeClient,
}

impl HttpSource {
    /// Create a new HttpSource with the specified base URL.
    pub fn new<S: AsRef<str>>(url: S) -> HttpSource {
        HttpSource {
            url: url.as_ref().to_owned(),
            options: None,
            ranges: RangeClient::default(),
        }
    }

    /// Create a new HttpSource with the specified base URL and custom HTTP options
    /// (eg. request headers, timeout).
    pub fn new_with_options<S: AsRef<str>>(url: S, options: HttpOptions) -> HttpSource {
        HttpSource {
            url: url.as_ref().to_owned(),
            options: Some(options),
            ranges: RangeClient::default(),
        }
    }

    fn get_asset_url(&self, asset: &VelopackAsset) -> Result<url::Url, Error> {
        let path = self.url.trim_end_matches('/').to_owned() + "/";
        Ok(url::Url::parse(&path)?.join(&asset.FileName)?)
    }
}

impl UpdateSource for HttpSource {
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        let releases_name = format!("releases.{}.json", channel);

        let path = self.url.trim_end_matches('/').to_owned() + "/";
        let url = url::Url::parse(&path)?;
        let mut releases_url = url.join(&releases_name)?;
        releases_url.set_query(Some(
            format!("localVersion={}&id={}&stagingId={}", app.version, app.id, staged_user_id).as_str(),
        ));

        info!("Downloading releases for channel {} from: {}", channel, releases_url);
        let json = download::download_url_as_string(releases_url.as_str(), self.options.as_ref())?;
        let feed: VelopackAssetFeed = serde_json::from_str(&json)?;
        Ok(feed)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        let asset_url = self.get_asset_url(asset)?;
        info!("About to download from URL '{}' to file '{:?}'", asset_url, local_file);
        download::download_url_to_file(asset_url.as_str(), local_file, self.options.as_ref(), move |p| {
            if let Some(progress_sender) = &progress_sender {
                let _ = progress_sender.send(p);
            }
        })?;
        Ok(())
    }

    fn download_release_entry_range(&self, asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let locate = || Ok((self.get_asset_url(asset)?.into(), self.options.clone().unwrap_or_default()));
        self.ranges.download(asset, offset, length, locate)
    }
}
