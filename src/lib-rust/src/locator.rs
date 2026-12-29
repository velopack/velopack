use crate::{
    bundle::{self, Manifest},
    lockfile::LockFile,
    misc, store, Error,
};
use semver::Version;
use std::path::{Path, PathBuf};
use uuid::Uuid;

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    /// ShortcutLocationFlags is a bitflags enumeration of system shortcut locations.
    pub struct ShortcutLocationFlags: u32 {
        /// No shortcut.
        const NONE = 0;
        /// Start Menu shortcut inside a PackAuthor folder.
        const START_MENU = 1 << 0;
        /// Desktop shortcut.
        const DESKTOP = 1 << 1;
        /// Startup shortcut.
        const STARTUP = 1 << 2;
        //const APP_ROOT = 1 << 3,
        /// Start Menu shortcut at the root level (not inside an author/publisher folder).
        const START_MENU_ROOT = 1 << 4;
        /// User pinned to taskbar shortcut.
        const USER_PINNED = 1 << 5;
    }
}

impl ShortcutLocationFlags {
    /// Parses a string containing comma or semicolon delimited shortcut flags.
    pub fn from_string(input: &str) -> ShortcutLocationFlags {
        let mut flags = ShortcutLocationFlags::NONE;
        for part in input.split([',', ';']) {
            match part.trim().to_lowercase().as_str() {
                "none" => flags |= ShortcutLocationFlags::NONE,
                "startmenu" => flags |= ShortcutLocationFlags::START_MENU,
                "desktop" => flags |= ShortcutLocationFlags::DESKTOP,
                "startup" => flags |= ShortcutLocationFlags::STARTUP,
                "startmenuroot" => flags |= ShortcutLocationFlags::START_MENU_ROOT,
                _ => warn!("Warning: Unrecognized shortcut flag `{}`", part.trim()),
            }
        }
        flags
    }
}

/// VelopackLocator provides some utility functions for locating the current app important paths (eg. path to packages, update binary, and so forth).
#[allow(non_snake_case)]
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default)]
pub struct VelopackLocatorConfig {
    /// The root directory of the current app, or the path to the AppImage file on Linux.
    pub RootAppDir: PathBuf,
    /// The path to the Update.exe binary.
    pub UpdateExePath: PathBuf,
    /// The directory where Velopack keeps the state of the updates of this user. Empty means the default one.
    pub PackagesDir: PathBuf,
    /// The current app manifest.
    pub ManifestPath: PathBuf,
    /// The directory containing the application's user binaries.
    pub CurrentBinaryDir: PathBuf,
    /// Whether the current application is portable or installed.
    pub IsPortable: bool,
}

impl VelopackLocatorConfig {
    /// Load and parse the current app manifest from the manifest_path field. This will return an error if the manifest is missing.
    pub fn load_manifest(&self) -> Result<Manifest, Error> {
        read_current_manifest(&self.ManifestPath)
    }
}

/// VelopackLocator provides some utility functions for locating the current app important paths
#[derive(Clone)]
pub struct VelopackLocator {
    paths: VelopackLocatorConfig,
    manifest: Manifest,
}

impl TryFrom<VelopackLocatorConfig> for VelopackLocator {
    type Error = Error;
    fn try_from(config: VelopackLocatorConfig) -> Result<Self, Self::Error> {
        VelopackLocator::new(&config)
    }
}

impl TryFrom<&VelopackLocatorConfig> for VelopackLocator {
    type Error = Error;
    fn try_from(config: &VelopackLocatorConfig) -> Result<Self, Self::Error> {
        VelopackLocator::new(config)
    }
}

impl TryFrom<LocationContext> for VelopackLocator {
    type Error = Error;
    fn try_from(context: LocationContext) -> Result<Self, Self::Error> {
        auto_locate_app_manifest(context)
    }
}

impl TryFrom<&LocationContext> for VelopackLocator {
    type Error = Error;
    fn try_from(context: &LocationContext) -> Result<Self, Self::Error> {
        auto_locate_app_manifest(context.clone())
    }
}

impl VelopackLocator {
    /// Creates a new VelopackLocator from the given paths, trying to auto-detect the manifest.
    pub fn new(config: &VelopackLocatorConfig) -> Result<VelopackLocator, Error> {
        if !config.UpdateExePath.exists() {
            return Err(Error::NotInstalled(format!(
                "Update.exe does not exist in the expected path ({})",
                config.UpdateExePath.display()
            )));
        }
        if !config.ManifestPath.exists() {
            return Err(Error::NotInstalled(format!(
                "Manifest file does not exist in the expected path ({})",
                config.ManifestPath.display()
            )));
        }

        let manifest = read_current_manifest(&config.ManifestPath)?;
        Ok(Self::new_with_manifest(config.clone(), manifest))
    }

    /// Creates a new VelopackLocator from the given paths and manifest.
    pub fn new_with_manifest(paths: VelopackLocatorConfig, manifest: Manifest) -> Self {
        Self { paths, manifest }
    }

    /// Returns the directory where Velopack keeps the state of the updates of this user: the configured one, else the
    /// default one.
    pub fn get_packages_dir(&self) -> PathBuf {
        if self.paths.PackagesDir.as_os_str().is_empty() {
            return store::default_store_dir().unwrap_or_default();
        }
        self.paths.PackagesDir.clone()
    }

    /// Returns the path to the ideal local nupkg path.
    #[deprecated(note = "Packages are no longer kept. A downloaded update is in a directory that only the update binary knows.")]
    pub fn get_ideal_local_nupkg_path(&self, id: Option<&str>, version: Option<Version>) -> PathBuf {
        let id = id.unwrap_or(&self.manifest.id);
        let version = version.unwrap_or(self.manifest.version.clone());
        self.get_packages_dir().join(format!("{}-{}-full.nupkg", id, version))
    }

    /// Returns the path to the current app temporary directory.
    pub fn get_temp_dir_root(&self) -> PathBuf {
        self.get_packages_dir().join("VelopackTemp")
    }

    /// Get the name of a new temporary directory inside get_temp_dir_root() with a random 16-character suffix.
    #[deprecated(note = "Nothing is kept in this directory any more.")]
    pub fn get_temp_dir_rand16(&self) -> PathBuf {
        self.get_temp_dir_root().join("tmp_".to_string() + &misc::random_string(16))
    }

    /// Returns the root directory of the current app.
    #[cfg(not(target_os = "linux"))]
    pub fn get_root_dir(&self) -> PathBuf {
        self.paths.RootAppDir.clone()
    }

    /// Returns the path to the AppImage file on Linux.
    #[cfg(target_os = "linux")]
    pub fn get_appimage_path(&self) -> PathBuf {
        self.paths.RootAppDir.clone()
    }

    /// Returns the path to the current app's Update.exe binary.
    pub fn get_update_path(&self) -> PathBuf {
        self.paths.UpdateExePath.clone()
    }

    /// Returns the path to the current app's main executable.
    pub fn get_main_exe_path(&self) -> PathBuf {
        self.paths.CurrentBinaryDir.join(&self.manifest.main_exe)
    }

    /// Returns the path to the current app's user binary directory.
    pub fn get_current_bin_dir(&self) -> PathBuf {
        self.paths.CurrentBinaryDir.clone()
    }

    /// Returns a clone of the current app's manifest.
    pub fn get_manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    /// Returns the current app's version.
    pub fn get_manifest_version(&self) -> Version {
        self.manifest.version.clone()
    }

    /// Returns unique identifier for this user which is used to calculate whether this user is eligible for staged roll outs.
    pub fn get_staged_user_id(&self) -> String {
        self.get_or_create_staged_user_id().clone()
    }

    /// Returns the current app's version as a string containing all parts.
    pub fn get_manifest_version_full_string(&self) -> String {
        self.manifest.version.to_string()
    }

    /// Returns the current app's version as a string in short format (eg. '1.2.3'),
    /// not including any semver release groups etc.
    pub fn get_manifest_version_short_string(&self) -> String {
        let ver = &self.manifest.version;
        format!("{}.{}.{}", ver.major, ver.minor, ver.patch)
    }

    /// Returns the current app package channel.
    pub fn get_manifest_channel(&self) -> String {
        self.manifest.channel.clone()
    }

    /// Returns the current app's Id.
    pub fn get_manifest_id(&self) -> String {
        self.manifest.id.clone()
    }

    /// Returns the current app's friendly / display name.
    pub fn get_manifest_title(&self) -> String {
        self.manifest.title.clone()
    }

    /// Returns the current app authors / publishers string.
    pub fn get_manifest_authors(&self) -> String {
        self.manifest.authors.clone()
    }

    /// Returns a flags enumeration of desired shortcut locations, or NONE if no shortcuts are desired.
    pub fn get_manifest_shortcut_locations(&self) -> ShortcutLocationFlags {
        if self.manifest.shortcut_locations.is_empty() {
            return ShortcutLocationFlags::NONE;
        }
        if self.manifest.shortcut_locations.eq_ignore_ascii_case("none") {
            return ShortcutLocationFlags::NONE;
        }
        ShortcutLocationFlags::from_string(&self.manifest.shortcut_locations)
    }

    /// Returns the desired shortcut AUMID, or None if no AUMID has been provided.
    pub fn get_manifest_shortcut_aumid(&self) -> Option<String> {
        if self.manifest.shortcut_aumid.is_empty() {
            return None;
        }
        Some(self.manifest.shortcut_aumid.clone())
    }

    /// Returns the release notes (markdown) of the current app, as provided to `vpk pack --releaseNotes`.
    /// Returns None if the release was packed without release notes.
    pub fn get_manifest_release_notes(&self) -> Option<String> {
        non_empty_trimmed(&self.manifest.release_notes)
    }

    /// Returns the release notes (rendered HTML) of the current app, as provided to `vpk pack --releaseNotes`.
    /// Returns None if the release was packed without release notes.
    pub fn get_manifest_release_notes_html(&self) -> Option<String> {
        non_empty_trimmed(&self.manifest.release_notes_html)
    }

    /// Returns the Application User Model ID for this app.
    /// If a custom AUMID was specified during packaging, it will be returned.
    /// Otherwise, falls back to "velopack.{AppId}".
    pub fn get_app_user_model_id(&self) -> String {
        self.get_manifest_shortcut_aumid()
            .unwrap_or_else(|| format!("velopack.{}", self.manifest.id))
    }

    /// Returns a copy of the current VelopackLocator with the manifest field set to the given manifest.
    pub fn clone_self_with_new_manifest(&self, manifest: &Manifest) -> VelopackLocator {
        VelopackLocator {
            paths: self.paths.clone(),
            manifest: manifest.clone(),
        }
    }

    /// Returns whether the app is portable or installed.
    pub fn get_is_portable(&self) -> bool {
        self.paths.IsPortable
    }

    /// Returns whether the app was installed via MSI (indicated by a `.msi-installed` marker file).
    #[cfg(windows)]
    pub fn get_is_msi_install(&self) -> bool {
        self.paths.RootAppDir.join(".msi-installed").exists()
    }

    /// Attemps to open / lock a file in the app's package directory for exclusive write access.
    /// Fails immediately if the lock cannot be acquired.
    pub fn try_get_exclusive_lock(&self) -> Result<LockFile, Error> {
        info!("Attempting to acquire exclusive lock on packages directory (non-blocking)...");
        let packages_dir = self.get_packages_dir();
        std::fs::create_dir_all(&packages_dir)?;
        let lock_file_path = packages_dir.join(".velopack_lock");
        let lock_file = LockFile::try_acquire_lock(&lock_file_path)?;
        Ok(lock_file)
    }

    fn get_or_create_staged_user_id(&self) -> String {
        let folder = self.get_packages_dir().join("apps").join(&self.manifest.id);
        let beta_id_path = folder.join(".betaId");
        if let Ok(beta_id) = std::fs::read_to_string(&beta_id_path) {
            return beta_id.trim().to_owned();
        }
        // versions before this one kept the id with their packages
        let mut old_dirs = self.old_packages_dirs();
        old_dirs.push(self.get_packages_dir());
        let old_id = old_dirs.iter().find_map(|dir| std::fs::read_to_string(dir.join(".betaId")).ok());
        let beta_id = match old_id {
            Some(id) => id.trim().to_owned(),
            None => Uuid::new_v4().to_string(),
        };
        if let Err(e) = std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&beta_id_path, &beta_id)) {
            warn!("Couldn't write out staging userId: {}", e);
        }
        beta_id
    }

    /// Where versions before this one kept the packages of this app, unless they were told another place.
    fn old_packages_dirs(&self) -> Vec<PathBuf> {
        #[cfg(windows)]
        {
            let mut dirs = vec![self.paths.RootAppDir.join("packages")];
            if let Ok(local_app_data) = crate::known_path::get_local_app_data() {
                dirs.push(local_app_data.join(&self.manifest.id).join("packages"));
            }
            dirs
        }
        #[cfg(target_os = "linux")]
        {
            vec![PathBuf::from("/var/tmp/velopack").join(&self.manifest.id).join("packages")]
        }
        #[cfg(target_os = "macos")]
        {
            #[allow(deprecated)]
            let home = std::env::home_dir();
            home.map(|home| home.join("Library/Caches/velopack").join(&self.manifest.id).join("packages"))
                .into_iter()
                .collect()
        }
    }
}

/// Create a paths object containing default / ideal paths for a given root directory
/// Generally, this should not be used except for installing the app for the first time.
#[cfg(target_os = "windows")]
pub fn create_config_from_root_dir<P: AsRef<std::path::Path>>(root_dir: P) -> VelopackLocatorConfig {
    // A root found from a verbatim (`\\?\`) exe path would not match the paths Windows reports for running processes
    // or in shortcuts (velopack/velopack#1196).
    let root_dir = crate::misc::simplify_verbatim_path(root_dir);
    let root_dir = root_dir.as_path();
    VelopackLocatorConfig {
        RootAppDir: root_dir.to_path_buf(),
        UpdateExePath: root_dir.join("Update.exe"),
        PackagesDir: root_dir.join("packages"),
        ManifestPath: root_dir.join("current").join("sq.version"),
        CurrentBinaryDir: root_dir.join("current"),
        IsPortable: root_dir.join(".portable").exists(),
    }
}

/// LocationContext is an enumeration of possible contexts for locating the current app manifest.
#[derive(Debug, Clone)]
pub enum LocationContext {
    /// Should not really be used, will try a few other enumerations to locate the app manifest.
    Unknown,
    /// Locates the app manifest by assuming the current process is Update.exe.
    IAmUpdateExe,
    /// Locates the app manifest by assuming the current process is inside the application current/binary directory.
    FromCurrentExe,
    /// Locates the app manifest by assuming the app is installed in the specified root directory,
    /// with an optional packages directory override.
    FromSpecifiedRootDir(PathBuf, Option<PathBuf>),
    /// Locates the app manifest by assuming the specified path is inside the application current/binary directory.
    FromSpecifiedAppExecutable(PathBuf),
}

/// Automatically locates the current app's important paths. If the app is not installed, it will return an error.
#[cfg(target_os = "windows")]
pub fn auto_locate_app_manifest(context: LocationContext) -> Result<VelopackLocator, Error> {
    info!("Auto-locating app manifest...");
    match context {
        LocationContext::Unknown => {
            warn!("Unknown location context, trying to auto-locate from current exe location...");
            if let Ok(locator) = auto_locate_app_manifest(LocationContext::FromCurrentExe) {
                return Ok(locator);
            }
            if let Ok(locator) = auto_locate_app_manifest(LocationContext::IAmUpdateExe) {
                return Ok(locator);
            }
        }
        LocationContext::FromCurrentExe => {
            let current_exe = std::env::current_exe()?;
            return auto_locate_app_manifest(LocationContext::FromSpecifiedAppExecutable(current_exe));
        }
        LocationContext::FromSpecifiedRootDir(root_dir, package_dir) => {
            let mut config = create_config_from_root_dir(&root_dir);
            if let Some(pkg_dir) = package_dir {
                config.PackagesDir = pkg_dir;
            }
            let locator = VelopackLocator::new(&config)?;
            return Ok(locator);
        }
        LocationContext::FromSpecifiedAppExecutable(exe_path) => {
            // check if Update.exe exists in parent dir, if it does, that's the root dir.
            if let Some(parent_dir) = exe_path.parent() {
                if parent_dir.join("Update.exe").exists() {
                    info!("Found Update.exe in parent directory: {}", parent_dir.to_string_lossy());
                    return locate_app_in_root_dir(parent_dir);
                }
            }

            // see if we can find the current dir in the current path, if we're more nested than that.
            let path = exe_path.to_string_lossy();
            let idx = path.rfind("\\current\\");
            if let Some(i) = idx {
                let maybe_root = &path[..i];
                let maybe_root = PathBuf::from(maybe_root);
                if maybe_root.join("Update.exe").exists() {
                    info!(
                        "Found Update.exe by current path pattern search in directory: {}",
                        maybe_root.to_string_lossy()
                    );
                    return locate_app_in_root_dir(&maybe_root);
                }
            }
        }
        LocationContext::IAmUpdateExe => {
            let exe_path = std::env::current_exe()?;
            if let Some(parent_dir) = exe_path.parent() {
                let config = create_config_from_root_dir(parent_dir);
                let locator = VelopackLocator::new(&config)?;
                return Ok(locator);
            }
        }
    };

    Err(Error::NotInstalled("Could not auto-locate app manifest".to_owned()))
}

/// Locates the app in `root_dir` for the app itself: it keeps the state of its updates in the default directory of the
/// user. The update binary still looks in the `packages` directory of the root, where apps with an older library have
/// their packages.
#[cfg(target_os = "windows")]
fn locate_app_in_root_dir(root_dir: &Path) -> Result<VelopackLocator, Error> {
    let mut config = create_config_from_root_dir(root_dir);
    config.PackagesDir = PathBuf::new();
    VelopackLocator::new(&config)
}

#[cfg(target_os = "linux")]
/// Automatically locates the current app's important paths. If the app is not installed, it will return an error.
pub fn auto_locate_app_manifest(context: LocationContext) -> Result<VelopackLocator, Error> {
    let mut search_path = std::env::current_exe()?;
    let mut package_dir_override: Option<PathBuf> = None;
    let mut appimage_path_override: Option<PathBuf> = None;
    match context {
        LocationContext::FromSpecifiedRootDir(dir, pkg_dir) => {
            if dir.is_file() {
                // Newer libraries pass the AppImage file path directly.
                appimage_path_override = Some(dir);
            }
            // If dir is a directory (older libraries pass the mounted root),
            // ignore it — we derive paths from current_exe() and $APPIMAGE instead.
            package_dir_override = pkg_dir;
        }
        LocationContext::FromSpecifiedAppExecutable(exe) => search_path = exe,
        _ => {}
    }

    let search_string = search_path.to_string_lossy();
    let idx = search_string.find("/usr/bin/");
    if idx.is_none() {
        return Err(Error::NotInstalled(format!(
            "Could not locate '/usr/bin/' in executable path {}",
            search_string
        )));
    }
    let idx = idx.unwrap();
    let mount_dir = PathBuf::from(search_string[..idx].to_string());
    let contents_dir = mount_dir.join("usr").join("bin");
    let update_exe_path = contents_dir.join("UpdateNix");
    let metadata_path = contents_dir.join("sq.version");

    if !update_exe_path.exists() {
        return Err(Error::NotInstalled(format!(
            "UpdateNix does not exist at the expected path: {}",
            update_exe_path.to_string_lossy()
        )));
    }

    let appimage_from_env = std::env::var("APPIMAGE")
        .ok()
        .filter(|v| !v.is_empty() && PathBuf::from(v).exists())
        .map(PathBuf::from);

    let appimage_path = if let Some(p) = appimage_path_override {
        if p.exists() {
            p
        } else if let Some(fallback) = appimage_from_env.clone() {
            error!(
                "Specified AppImage path '{}' does not exist, falling back to $APPIMAGE='{}'",
                p.to_string_lossy(),
                fallback.to_string_lossy()
            );
            fallback
        } else {
            return Err(Error::NotInstalled(format!(
                "The specified AppImage path does not exist: {}",
                p.to_string_lossy()
            )));
        }
    } else if let Some(p) = appimage_from_env {
        p
    } else {
        let env_val = std::env::var("APPIMAGE").unwrap_or_default();
        return Err(Error::NotInstalled(if env_val.is_empty() {
            "The $APPIMAGE environment variable is not set. Is this app running as an AppImage?".to_string()
        } else {
            format!("The $APPIMAGE environment variable points to a path that does not exist: {}", env_val)
        }));
    };
    info!("Resolved AppImage path: {}", appimage_path.to_string_lossy());

    let app = read_current_manifest(&metadata_path)?;
    let config = VelopackLocatorConfig {
        RootAppDir: appimage_path,
        UpdateExePath: update_exe_path,
        PackagesDir: package_dir_override.unwrap_or_default(),
        ManifestPath: metadata_path,
        CurrentBinaryDir: contents_dir,
        IsPortable: true,
    };

    Ok(VelopackLocator::new_with_manifest(config, app))
}

#[cfg(target_os = "macos")]
/// Automatically locates the current app's important paths. If the app is not installed, it will return an error.
pub fn auto_locate_app_manifest(context: LocationContext) -> Result<VelopackLocator, Error> {
    let mut search_path = std::env::current_exe()?;
    let mut package_dir_override: Option<PathBuf> = None;
    match context {
        LocationContext::FromSpecifiedRootDir(dir, pkg_dir) => {
            search_path = dir.join("dummy");
            package_dir_override = pkg_dir;
        }
        LocationContext::FromSpecifiedAppExecutable(exe) => search_path = exe,
        _ => {}
    }

    let search_string = search_path.to_string_lossy();
    let idx = search_string.find(".app/");
    if idx.is_none() {
        return Err(Error::NotInstalled(format!(
            "Could not locate '.app' in executable path {}",
            search_string
        )));
    }
    let idx = idx.unwrap();
    let path = search_string[..(idx + 4)].to_string();

    let root_app_dir = PathBuf::from(&path);
    let contents_dir = root_app_dir.join("Contents").join("MacOS");
    let update_exe_path = contents_dir.join("UpdateMac");
    let metadata_path = contents_dir.join("sq.version");
    let resources_metadata_path = root_app_dir.join("Contents").join("Resources").join("sq.version");

    if !update_exe_path.exists() {
        return Err(Error::NotInstalled("UpdateMac does not exist in the expected path".to_owned()));
    }

    let (app, resolved_metadata_path) = read_current_manifest(&metadata_path)
        .map(|m| (m, metadata_path))
        .or_else(|_| read_current_manifest(&resources_metadata_path).map(|m| (m, resources_metadata_path)))?;

    let config = VelopackLocatorConfig {
        RootAppDir: root_app_dir,
        UpdateExePath: update_exe_path,
        PackagesDir: package_dir_override.unwrap_or_default(),
        ManifestPath: resolved_metadata_path,
        CurrentBinaryDir: contents_dir,
        IsPortable: true,
    };

    Ok(VelopackLocator::new_with_manifest(config, app))
}

fn read_current_manifest(nuspec_path: &Path) -> Result<Manifest, Error> {
    if nuspec_path.exists() {
        if let Ok(nuspec) = misc::retry_io(|| std::fs::read_to_string(nuspec_path)) {
            return bundle::read_manifest_from_string(&nuspec);
        }
    }
    Err(Error::NotInstalled(format!(
        "Manifest file does not exist or is not readable: {:?}",
        nuspec_path
    )))
}

/// Returns all full packages (path + manifest) found in the given directory.
pub fn find_local_full_packages(packages_dir: &Path) -> Vec<(PathBuf, Manifest)> {
    let packages_dir_str = packages_dir.to_string_lossy();
    info!("Searching for local packages in: {:?}", packages_dir_str);
    let mut results = Vec::new();
    let search_glob = format!("{}/*-full.nupkg", packages_dir_str);
    if let Ok(paths) = glob::glob(search_glob.as_str()) {
        for path in paths.into_iter().flatten() {
            trace!("Checking package: '{:?}'", path);
            if let Ok(mut bun) = bundle::load_bundle_from_file(&path) {
                if let Ok(mani) = bun.read_manifest() {
                    info!("Found {}: '{:?}'", mani.version, path);
                    results.push((path, mani));
                }
            }
        }
    }
    results
}

/// Trims `value` and returns it, or None if nothing but whitespace remains. The nuspec writer wraps
/// release notes in a CDATA section padded with newlines, so the raw manifest text is never clean.
fn non_empty_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Returns the path and manifest of the latest full package in the given directory.
pub fn find_latest_full_package(packages_dir: &Path) -> Option<(PathBuf, Manifest)> {
    find_local_full_packages(packages_dir)
        .into_iter()
        .max_by(|(_, a), (_, b)| a.version.cmp(&b.version))
}

#[cfg(windows)]
#[test]
fn test_create_config_from_verbatim_root_dir() {
    // velopack/velopack#1196: Update.exe launched by its `\\?\` path derives a verbatim root from current_exe()
    let config = create_config_from_root_dir(r"\\?\C:\Users\me\AppData\Local\MyApp");
    assert_eq!(config.RootAppDir, PathBuf::from(r"C:\Users\me\AppData\Local\MyApp"));
    assert_eq!(config.UpdateExePath, PathBuf::from(r"C:\Users\me\AppData\Local\MyApp\Update.exe"));
    assert_eq!(config.CurrentBinaryDir, PathBuf::from(r"C:\Users\me\AppData\Local\MyApp\current"));
}

#[cfg(test)]
fn locator_with_store(store: &Path) -> VelopackLocator {
    let paths = VelopackLocatorConfig {
        PackagesDir: store.to_path_buf(),
        ..Default::default()
    };
    let manifest = Manifest {
        id: "StagedIdTestApp".to_string(),
        ..Default::default()
    };
    VelopackLocator::new_with_manifest(paths, manifest)
}

#[test]
fn test_locator_staged_id_for_new_user() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let locator = locator_with_store(&tmp_dir.path().join("store"));

    let staged_user_id = locator.get_staged_user_id();

    assert_ne!(staged_user_id, "");
    let beta_id_path = tmp_dir.path().join("store").join("apps").join("StagedIdTestApp").join(".betaId");
    assert_eq!(std::fs::read_to_string(beta_id_path).unwrap(), staged_user_id);
    assert_eq!(locator.get_staged_user_id(), staged_user_id);
}

#[test]
fn test_locator_staged_id_for_existing_user() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let locator = locator_with_store(tmp_dir.path());
    let folder = tmp_dir.path().join("apps").join("StagedIdTestApp");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(".betaId"), "test user id\r\n").unwrap();

    assert_eq!(locator.get_staged_user_id(), "test user id");
}

/// The update binary deletes the packages directory of earlier versions, which held the id.
#[cfg(windows)]
#[test]
fn test_locator_staged_id_is_taken_over_from_the_packages_dir() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let mut locator = locator_with_store(&tmp_dir.path().join("store"));
    locator.paths.RootAppDir = tmp_dir.path().join("root");
    let packages_dir = tmp_dir.path().join("root").join("packages");
    std::fs::create_dir_all(&packages_dir).unwrap();
    std::fs::write(packages_dir.join(".betaId"), "old user id").unwrap();

    assert_eq!(locator.get_staged_user_id(), "old user id");
    std::fs::remove_dir_all(packages_dir).unwrap();
    assert_eq!(locator.get_staged_user_id(), "old user id");
}

#[test]
fn test_locator_uses_the_default_store_unless_another_is_configured() {
    let locator = VelopackLocator::new_with_manifest(VelopackLocatorConfig::default(), Manifest::default());
    assert!(locator.get_packages_dir().ends_with("velopack"));
    assert_eq!(locator_with_store(Path::new("custom")).get_packages_dir(), Path::new("custom"));
}

#[test]
fn test_locator_release_notes_are_trimmed_and_none_when_absent() {
    let locator = VelopackLocator::new_with_manifest(VelopackLocatorConfig::default(), Manifest::default());
    assert_eq!(locator.get_manifest_release_notes(), None);
    assert_eq!(locator.get_manifest_release_notes_html(), None);

    let mut manifest = Manifest::default();
    manifest.release_notes = "\n# Notes\n\n- one\n".to_string();
    manifest.release_notes_html = "   ".to_string();
    let locator = VelopackLocator::new_with_manifest(VelopackLocatorConfig::default(), manifest);
    assert_eq!(locator.get_manifest_release_notes().as_deref(), Some("# Notes\n\n- one"));
    assert_eq!(locator.get_manifest_release_notes_html(), None);
}
