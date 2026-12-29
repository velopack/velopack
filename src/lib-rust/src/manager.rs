use semver::Version;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::sync::Arc;
use std::{process::exit, sync::mpsc::Sender};

use crate::{
    constants,
    locator::{self, LocationContext, VelopackLocator, VelopackLocatorConfig},
    sources::{UpdateSource, VelopackFlowSource},
    staging, Error,
};

/// Configure how the update process should wait before applying updates.
pub enum ApplyWaitMode {
    /// NOT RECOMMENDED: Will not wait for any process before continuing. This could result in the update process being
    /// killed, or the update process itself failing.
    NoWait,
    /// Will wait for the current process to exit before continuing. This is the default and recommended mode.
    WaitCurrentProcess,
    /// Wait for the specified process ID to exit before continuing. This is useful if you are updating a program
    /// different from the one that is currently running.
    WaitPid(u32),
}

define_struct_case_insensitive! {
    /// A feed of Velopack assets, usually retrieved from a remote location.
    #[allow(non_snake_case)]
    #[derive(Serialize, Debug, Clone, Default)]
    pub struct VelopackAssetFeed {
        /// The list of assets in the (probably remote) update feed.
        pub Assets: Vec<VelopackAsset>,
    }
}

impl VelopackAssetFeed {
    /// Finds a release by name and returns a reference to the VelopackAsset in the feed, or None if not found.
    pub fn find(&self, release_name: &str) -> Option<&VelopackAsset> {
        self.Assets.iter().find(|x| x.FileName.eq_ignore_ascii_case(release_name))
    }
}

define_struct_case_insensitive! {
    /// An individual Velopack asset, could refer to an asset on-disk or in a remote package feed.
    #[allow(non_snake_case)]
    #[derive(Serialize, Debug, Clone, Default)]
    pub struct VelopackAsset {
        /// The name or Id of the package containing this release.
        pub PackageId: String,
        /// The version of this release.
        pub Version: String,
        /// The type of asset (eg. "Full" or "Delta").
        pub Type: String,
        /// The filename of the update package containing this release.
        pub FileName: String,
        /// The SHA1 checksum of the update package containing this release.
        pub SHA1: String,
        /// The SHA256 checksum of the update package containing this release.
        pub SHA256: String,
        /// The size in bytes of the update package containing this release.
        pub Size: u64,
        /// The release notes in markdown format, as passed to Velopack when packaging the release. This may be an empty string.
        pub NotesMarkdown: String,
        /// The release notes in HTML format, transformed from Markdown when packaging the release. This may be an empty string.
        pub NotesHtml: String,
        /// The byte offset of the chunk index trailer inside the package, or 0 if the package has no chunk index.
        pub ChunkIndexOffset: u64,
        /// The byte length of the chunk index trailer inside the package, or 0 if the package has no chunk index.
        pub ChunkIndexLength: u64,
        /// The SHA256 checksum (uppercase hex) of the chunk index trailer, or an empty string if the package has no chunk index.
        pub ChunkIndexSHA256: String,
    }
}

/// Holds information about the current version and pending updates, such as how many there are, and access to release notes.
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct UpdateInfo {
    /// The available version that we are updating to.
    pub TargetFullRelease: VelopackAsset,
    /// No longer used and never set: every update is made directly from the installed version.
    pub BaseRelease: Option<VelopackAsset>,
    /// No longer used and always empty: every update is made directly from the installed version.
    pub DeltasToTarget: Vec<VelopackAsset>,
    /// True if the update is a version downgrade or lateral move (such as when switching channels to the same version number).
    /// In this case, any local packages on disk newer than the downloaded version will be deleted.
    pub IsDowngrade: bool,
}

impl UpdateInfo {
    pub(crate) fn new_full(target: VelopackAsset, is_downgrade: bool) -> UpdateInfo {
        UpdateInfo {
            TargetFullRelease: target,
            BaseRelease: None,
            DeltasToTarget: Vec::new(),
            IsDowngrade: is_downgrade,
        }
    }
}

impl AsRef<VelopackAsset> for UpdateInfo {
    fn as_ref(&self) -> &VelopackAsset {
        &self.TargetFullRelease
    }
}

impl AsRef<VelopackAsset> for VelopackAsset {
    fn as_ref(&self) -> &VelopackAsset {
        self
    }
}

/// Options to customise the behaviour of UpdateManager.
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct UpdateOptions {
    /// Allows UpdateManager to update to a version that's lower than the current version (i.e. downgrading).
    /// This could happen if a release has bugs and was retracted from the release feed, or if you're using
    /// ExplicitChannel to switch channels to another channel where the latest version on that
    /// channel is lower than the current version.
    pub AllowVersionDowngrade: bool,
    /// **This option should usually be left None**.
    /// Overrides the default channel used to fetch updates.
    /// The default channel will be whatever channel was specified on the command line when building this release.
    /// For example, if the current release was packaged with '--channel beta', then the default channel will be 'beta'.
    /// This allows users to automatically receive updates from the same channel they installed from. This options
    /// allows you to explicitly switch channels, for example if the user wished to switch back to the 'stable' channel
    /// without having to reinstall the application.
    pub ExplicitChannel: Option<String>,
    /// Set to a negative number (eg. -1) to always download the full update package, instead of only the parts of it that
    /// differ from the installed version. Any other value has no effect.
    pub MaximumDeltasBeforeFallback: i32,
}

struct UpdateManagerInner {
    options: UpdateOptions,
    source: Box<dyn UpdateSource>,
    locator: VelopackLocator,
}

/// Provides functionality for checking for updates, downloading updates, and applying updates to the current application.
#[derive(Clone)]
pub struct UpdateManager {
    inner: Arc<UpdateManagerInner>,
}

/// Represents the result of a call to check for updates.
pub enum UpdateCheck {
    /// The remote feed is empty, so no update check was performed
    RemoteIsEmpty,
    /// The remote feed had releases, but none were newer or more relevant than the current version
    NoUpdateAvailable,
    /// The remote feed had an update available
    UpdateAvailable(Box<UpdateInfo>),
}

impl UpdateManager {
    /// Create a new UpdateManager instance using a `VelopackFlowSource`, which retrieves
    /// updates from the hosted Velopack Flow service (https://velopack.io).
    /// This is a convenience function which is equivalent to creating a `VelopackFlowSource`
    /// and passing it to `UpdateManager::new`.
    /// This will return an error if the application is not yet installed.
    /// ## Example:
    /// ```rust
    /// use velopack::*;
    ///
    /// let um = UpdateManager::new_flow(None, None);
    /// ```
    pub fn new_flow(options: Option<UpdateOptions>, locator: Option<VelopackLocatorConfig>) -> Result<UpdateManager, Error> {
        UpdateManager::new(VelopackFlowSource::new(None), options, locator)
    }

    /// Create a new UpdateManager instance using the specified UpdateSource.
    /// This will return an error if the application is not yet installed.
    /// ## Example:
    /// ```rust
    /// use velopack::*;
    ///
    /// let source = sources::HttpSource::new("https://the.place/you-host/updates");
    /// let um = UpdateManager::new(source, None, None);
    /// ```
    pub fn new<T: UpdateSource + 'static>(
        source: T,
        options: Option<UpdateOptions>,
        locator: Option<VelopackLocatorConfig>,
    ) -> Result<UpdateManager, Error> {
        UpdateManager::new_boxed(Box::new(source), options, locator)
    }

    /// Create a new UpdateManager instance using the specified UpdateSource.
    /// This will return an error if the application is not yet installed.
    /// ## Example:
    /// ```rust
    /// use velopack::*;
    ///
    /// let source = sources::HttpSource::new("https://the.place/you-host/updates");
    /// let um = UpdateManager::new_boxed(Box::new(source), None, None);
    /// ```
    pub fn new_boxed(
        source: Box<dyn UpdateSource>,
        options: Option<UpdateOptions>,
        locator: Option<VelopackLocatorConfig>,
    ) -> Result<UpdateManager, Error> {
        let locator = if let Some(config) = locator {
            warn!("Using explicit locator configuration, ignoring auto-locate.");
            VelopackLocator::new(&config)?
        } else {
            locator::auto_locate_app_manifest(LocationContext::FromCurrentExe)?
        };
        let options = options.unwrap_or_default();
        Ok(UpdateManager {
            inner: Arc::new(UpdateManagerInner { options, source, locator }),
        })
    }

    fn get_practical_channel(&self) -> String {
        let options_channel = self.inner.options.ExplicitChannel.as_deref();
        let app_channel = self.inner.locator.get_manifest_channel();
        let mut channel = options_channel.unwrap_or(&app_channel).to_string();
        if channel.is_empty() {
            warn!("Channel is empty, using default.");
            channel = constants::DEFAULT_CHANNEL_NAME.to_owned();
        }
        info!(
            "Chosen channel for updates: {:?} (explicit={:?}, memorized={:?})",
            channel, options_channel, app_channel
        );
        channel
    }

    /// Returns a reference to the current VelopackLocator.
    pub(crate) fn get_locator(&self) -> &VelopackLocator {
        &self.inner.locator
    }

    /// The currently installed app version as a string.
    pub fn get_current_version_as_string(&self) -> String {
        self.inner.locator.get_manifest_version_full_string()
    }

    /// The currently installed app version as a semver Version.
    pub fn get_current_version(&self) -> Version {
        self.inner.locator.get_manifest_version()
    }

    /// The currently installed app id.
    pub fn get_app_id(&self) -> String {
        self.inner.locator.get_manifest_id()
    }

    /// The release notes (markdown) of the currently installed version, as provided to `vpk pack --releaseNotes`.
    /// Returns None if the release was packed without release notes.
    pub fn get_current_release_notes_markdown(&self) -> Option<String> {
        self.inner.locator.get_manifest_release_notes()
    }

    /// The release notes (rendered HTML) of the currently installed version, as provided to `vpk pack --releaseNotes`.
    /// Returns None if the release was packed without release notes.
    pub fn get_current_release_notes_html(&self) -> Option<String> {
        self.inner.locator.get_manifest_release_notes_html()
    }

    /// Check if the app is in portable mode. This can be true or false on Windows.
    /// On Linux and MacOS, this will always return true.
    pub fn get_is_portable(&self) -> bool {
        self.inner.locator.get_is_portable()
    }

    /// Returns None if there is no update waiting to be applied. Returns a VelopackAsset
    /// if there is an update downloaded which has not yet been applied. In that case, the
    /// VelopackAsset can be applied by calling apply_updates_and_restart or wait_exit_then_apply_updates.
    pub fn get_update_pending_restart(&self) -> Option<VelopackAsset> {
        staging::find_pending(&self.inner.locator)
    }

    /// Get a list of available remote releases from the package source.
    pub fn get_release_feed(&self) -> Result<VelopackAssetFeed, Error> {
        let channel = self.get_practical_channel();
        let staged_user_id = self.inner.locator.get_staged_user_id();
        self.inner
            .source
            .get_release_feed(&channel, &self.inner.locator.get_manifest(), staged_user_id.as_str())
    }

    /// Checks for updates, returning None if there are none available. If there are updates available, this method will return an
    /// UpdateInfo object containing the latest available release.
    pub fn check_for_updates(&self) -> Result<UpdateCheck, Error> {
        let allow_downgrade = self.inner.options.AllowVersionDowngrade;
        let app_channel = self.inner.locator.get_manifest_channel();
        let app_version = self.inner.locator.get_manifest_version();
        let feed = self.get_release_feed()?;
        let assets = feed.Assets;

        let practical_channel = self.get_practical_channel();
        let is_non_default_channel = practical_channel != app_channel;

        if assets.is_empty() {
            return Ok(UpdateCheck::RemoteIsEmpty);
        }

        let mut latest: Option<&VelopackAsset> = None;
        let mut latest_version: Version = Version::parse("0.0.0")?;
        for asset in &assets {
            if let Ok(sv) = Version::parse(&asset.Version) {
                if asset.Type.eq_ignore_ascii_case("Full") {
                    debug!("Found full release: {} ({}).", asset.FileName, sv);
                    if latest.is_none() || (sv > latest_version) {
                        latest = Some(asset);
                        latest_version = sv;
                    }
                }
            }
        }

        if latest.is_none() {
            return Ok(UpdateCheck::RemoteIsEmpty);
        }

        let remote_version = latest_version;
        let remote_asset = latest.unwrap();

        debug!("Latest remote release: {} ({}).", remote_asset.FileName, remote_version);

        if remote_version > app_version {
            info!("Found newer remote release available ({} -> {}).", app_version, remote_version);
            Ok(UpdateCheck::UpdateAvailable(Box::new(UpdateInfo::new_full(remote_asset.clone(), false))))
        } else if remote_version < app_version && allow_downgrade {
            info!(
                "Found older remote release available and downgrade is enabled ({} -> {}).",
                app_version, remote_version
            );
            Ok(UpdateCheck::UpdateAvailable(Box::new(UpdateInfo::new_full(remote_asset.clone(), true))))
        } else if remote_version == app_version && allow_downgrade && is_non_default_channel {
            info!(
                "Latest remote release is the same version of a different channel, and downgrade is enabled ({} -> {}, {} -> {}).",
                app_version, remote_version, app_channel, practical_channel
            );
            Ok(UpdateCheck::UpdateAvailable(Box::new(UpdateInfo::new_full(remote_asset.clone(), true))))
        } else {
            Ok(UpdateCheck::NoUpdateAvailable)
        }
    }

    /// Downloads the specified update and prepares it, so that applying it only has to swap the app. Progress is reported
    /// back to the caller via an optional Sender, and never decreases within one call.
    /// This function will acquire a global update lock so may fail if there is already another update operation in progress.
    ///
    /// Only the parts of the package that the installed version does not have are downloaded, if the package and the
    /// update source allow it; otherwise the whole package is. A download that fails keeps what has arrived, and
    /// the next call goes on from there.
    pub fn download_updates(&self, update: &UpdateInfo, progress: Option<Sender<i16>>) -> Result<(), Error> {
        let ranged = self.inner.options.MaximumDeltasBeforeFallback >= 0;
        let asset = &update.TargetFullRelease;
        staging::download(&self.inner.locator, &self.inner.source, asset, ranged, progress, &std::thread::sleep)
    }

    /// This will exit your app immediately, apply updates, and then relaunch the app.
    /// If you need to save state or clean up, you should do that before calling this method.
    /// The user may be prompted during the update, if the update requires additional frameworks to be installed etc.
    pub fn apply_updates_and_restart<A>(&self, to_apply: A) -> Result<(), Error>
    where
        A: AsRef<VelopackAsset>,
    {
        self.wait_exit_then_apply_updates(to_apply, false, true, Vec::<String>::new())?;
        exit(0);
    }

    /// This will exit your app immediately, apply updates, and then relaunch the app using the specified
    /// restart arguments. If you need to save state or clean up, you should do that before calling this method.
    /// The user may be prompted during the update, if the update requires additional frameworks to be installed etc.
    pub fn apply_updates_and_restart_with_args<A, C, S>(&self, to_apply: A, restart_args: C) -> Result<(), Error>
    where
        A: AsRef<VelopackAsset>,
        S: AsRef<OsStr>,
        C: IntoIterator<Item = S>,
    {
        self.wait_exit_then_apply_updates(to_apply, false, true, restart_args)?;
        exit(0);
    }

    /// This will exit your app immediately and apply specified updates. It will not restart your app afterwards.
    /// If you need to save state or clean up, you should do that before calling this method.
    /// The user may be prompted during the update, if the update requires additional frameworks to be installed etc.
    pub fn apply_updates_and_exit<A>(&self, to_apply: A) -> Result<(), Error>
    where
        A: AsRef<VelopackAsset>,
    {
        self.wait_exit_then_apply_updates(to_apply, false, false, Vec::<String>::new())?;
        exit(0);
    }

    /// This will launch the Velopack updater and tell it to wait for this program to exit gracefully.
    /// You clean up any state and exit your app after calling this method.
    /// Once your app exists, the updater will apply updates and optionally restart your app.
    /// The updater will only wait for 60 seconds before giving up.
    pub fn wait_exit_then_apply_updates<A, C, S>(&self, to_apply: A, silent: bool, restart: bool, restart_args: C) -> Result<(), Error>
    where
        A: AsRef<VelopackAsset>,
        S: AsRef<OsStr>,
        C: IntoIterator<Item = S>,
    {
        self.unsafe_apply_updates(to_apply, silent, ApplyWaitMode::WaitCurrentProcess, restart, restart_args)?;
        Ok(())
    }

    /// This will launch the Velopack updater and optionally wait for a program to exit gracefully.
    /// This method is unsafe because it does not necessarily wait for any / the correct process to exit
    /// before applying updates. The `wait_exit_then_apply_updates` method is recommended for most use cases.
    pub fn unsafe_apply_updates<A, C, S>(
        &self,
        to_apply: A,
        silent: bool,
        wait_mode: ApplyWaitMode,
        restart: bool,
        restart_args: C,
    ) -> Result<(), Error>
    where
        A: AsRef<VelopackAsset>,
        S: AsRef<OsStr>,
        C: IntoIterator<Item = S>,
    {
        let wait_pid = match wait_mode {
            ApplyWaitMode::NoWait => None,
            ApplyWaitMode::WaitCurrentProcess => Some(std::process::id()),
            ApplyWaitMode::WaitPid(pid) => Some(pid),
        };
        let restart_args = restart_args.into_iter().map(|item| item.as_ref().to_os_string()).collect();
        staging::apply(&self.inner.locator, to_apply.as_ref(), silent, wait_pid, restart, restart_args)
    }
}
