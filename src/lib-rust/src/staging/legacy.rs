//! Updates for an app whose update binary is older than this library and has no `stage` command: the whole package is
//! downloaded to a folder, and the `apply` command installs it from there.

use super::Progress;
use crate::locator::{self, VelopackLocator};
use crate::sources::UpdateSource;
use crate::{misc, store, Error, VelopackAsset};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folders that can hold the package: on Windows one in the root of the app and, only for a user who may not
/// write there, one in the directory of Velopack. An elevated process installs nothing that comes from where every
/// process of the user can write, so it does not look at the second.
fn folders(locator: &VelopackLocator, elevated: bool) -> Vec<PathBuf> {
    let in_store = locator.get_packages_dir().join("apps").join(locator.get_manifest_id()).join("legacy");
    #[cfg(windows)]
    {
        if elevated {
            vec![folder_in_root(locator)]
        } else {
            vec![folder_in_root(locator), in_store]
        }
    }
    #[cfg(not(windows))]
    {
        let _ = elevated;
        vec![in_store]
    }
}

#[cfg(windows)]
fn folder_in_root(locator: &VelopackLocator) -> PathBuf {
    locator.get_root_dir().join(".velopack-legacy")
}

/// Whether this process is elevated, which only Windows knows.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    return crate::process::is_current_process_elevated();
    #[cfg(not(windows))]
    false
}

/// Downloads the whole package of `asset`, in the place of every other one.
pub fn download(
    locator: &VelopackLocator,
    source: &dyn UpdateSource,
    asset: &VelopackAsset,
    elevated: bool,
    progress: &Progress,
    sleep: &(dyn Fn(Duration) + Sync),
) -> Result<(), Error> {
    let mut created = Err(ErrorKind::NotFound.into());
    for folder in folders(locator, elevated) {
        created = fs::create_dir_all(&folder).map(|_| folder);
        if !created.as_ref().is_err_and(|e| e.kind() == ErrorKind::PermissionDenied) {
            break;
        }
    }
    let folder = created?;
    let package = folder.join(misc::get_safe_filename(&asset.FileName));
    if verify_checksum(&package, asset).is_err() {
        let partial = package.with_extension("partial");
        super::download_package(source, asset, &partial, progress, sleep)?;
        if let Err(e) = verify_checksum(&partial, asset) {
            let _ = fs::remove_file(&partial);
            return Err(e);
        }
        fs::rename(&partial, &package)?;
    }
    for other in fs::read_dir(&folder)?.flatten().map(|entry| entry.path()).filter(|path| *path != package) {
        let _ = fs::remove_file(other);
    }
    info!("Downloaded '{}'.", package.display());
    progress.send(100);
    Ok(())
}

fn verify_checksum(file: &Path, asset: &VelopackAsset) -> Result<(), Error> {
    let file_size = file.metadata()?.len();
    if file_size != asset.Size {
        return Err(Error::SizeInvalid(file.to_path_buf(), asset.Size, file_size));
    }
    // SHA256 is preferred, but a feed that an older vpk wrote has only SHA1
    let (sha1, sha256) = misc::calculate_sha1_sha256(file)?;
    let (expected, actual) = if asset.SHA256.is_empty() {
        (&asset.SHA1, sha1)
    } else {
        (&asset.SHA256, sha256)
    };
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(Error::ChecksumInvalid(file.to_path_buf(), expected.clone(), actual));
    }
    Ok(())
}

/// The newest package that is downloaded, as an asset.
pub fn find_pending(locator: &VelopackLocator, elevated: bool) -> Option<VelopackAsset> {
    let packages = folders(locator, elevated)
        .into_iter()
        .filter_map(|folder| locator::find_latest_full_package(&folder));
    let (path, manifest) = packages.max_by(|(_, a), (_, b)| a.version.cmp(&b.version))?;
    Some(VelopackAsset {
        PackageId: manifest.id.clone(),
        Version: manifest.version.to_string(),
        Type: "Full".to_string(),
        FileName: path.file_name()?.to_string_lossy().to_string(),
        Size: path.metadata().map(|m| m.len()).unwrap_or(0),
        NotesMarkdown: manifest.release_notes.clone(),
        NotesHtml: manifest.release_notes_html.clone(),
        ..Default::default()
    })
}

/// The downloaded package of `asset`, its folder and the update binary that installs it: on Windows the one of the
/// package, which is put in place here, so only when the app applies the update.
pub fn find_package(locator: &VelopackLocator, asset: &VelopackAsset, elevated: bool) -> Result<(PathBuf, PathBuf, PathBuf), Error> {
    let name = misc::get_safe_filename(&asset.FileName);
    let folder = folders(locator, elevated)
        .into_iter()
        .find(|folder| folder.join(&name).exists())
        .ok_or_else(|| Error::Other(format!("The update to version {} is not downloaded.", asset.Version)))?;
    let package = folder.join(name);
    // a package that the start of the app found has no checksum of a feed
    if !(asset.SHA256.is_empty() && asset.SHA1.is_empty()) {
        verify_checksum(&package, asset)?;
    }
    // The update binary of the new version installs it. In the root it takes the place of the installed one, because
    // one that is too old to know `--rootDir` finds the app only from there.
    #[cfg(windows)]
    let updater = {
        let of_package = if folder == folder_in_root(locator) {
            locator.get_update_path()
        } else {
            folder.join("Update.exe")
        };
        let extracted = crate::bundle::load_bundle_from_file(&package)
            .and_then(|bundle| bundle.extract_zip_predicate_to_path(|name| name == "lib/app/Squirrel.exe", &of_package));
        match extracted {
            Ok(_) => of_package,
            Err(e) => {
                error!("Error extracting Update.exe from the package: {}", e);
                locator.get_update_path()
            }
        }
    };
    #[cfg(not(windows))]
    let updater = locator.get_update_path();
    Ok((package, folder, updater))
}

/// Deletes the folders that hold no package for a newer version than the installed one, unless the lock of the app
/// is held: a download that is running has only a part of its package yet.
pub fn clean(locator: &VelopackLocator, elevated: bool) {
    let folders: Vec<PathBuf> = folders(locator, elevated).into_iter().filter(|folder| folder.exists()).collect();
    if folders.is_empty() {
        return;
    }
    let Ok(_lock) = store::try_lock_app(&locator.get_packages_dir(), &locator.get_manifest_id()) else {
        return;
    };
    let installed = locator.get_manifest_version();
    for folder in folders {
        if !locator::find_latest_full_package(&folder).is_some_and(|(_, manifest)| manifest.version > installed) {
            info!("Removing '{}', which holds no newer version.", folder.display());
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::bundle::Manifest;
    use crate::locator::VelopackLocatorConfig;

    #[test]
    fn an_elevated_process_looks_only_in_the_root() {
        let config = VelopackLocatorConfig {
            RootAppDir: PathBuf::from(r"C:\Program Files\App"),
            PackagesDir: PathBuf::from(r"C:\Users\me\AppData\Local\velopack"),
            ..Default::default()
        };
        let manifest = Manifest {
            id: "App".to_string(),
            ..Default::default()
        };
        let locator = VelopackLocator::new_with_manifest(config, manifest);
        let in_root = PathBuf::from(r"C:\Program Files\App\.velopack-legacy");
        let in_store = PathBuf::from(r"C:\Users\me\AppData\Local\velopack\apps\App\legacy");
        assert_eq!(folders(&locator, false), [in_root.clone(), in_store]);
        assert_eq!(folders(&locator, true), [in_root]);
    }
}
