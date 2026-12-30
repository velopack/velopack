use crate::prepared::{self, dir, recover};
use crate::shared;
use anyhow::Result;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack::{scratch, store};

/// The `sweep` command: removes what nobody needs any more from `store` and, given the `root` of the app that started
/// it, around that app. It never waits for a lock and never prompts; what fails is logged and tried again by a later
/// sweep.
pub fn sweep(store: &Path, root: Option<&Path>) -> Result<()> {
    // the store must exist for its path to be resolved
    fs::create_dir_all(store)?;
    let root = root.map(store::resolve_root);
    let elevated = shared::is_elevated();
    if let Some(root) = &root {
        if let Err(e) = recover::recover(Some(store), root, Duration::ZERO) {
            warn!("Failed to recover {:?}: {:#}", root, e);
        }
        for path in old_state(store, root) {
            if is_outside(&path, store) {
                delete(&path, elevated);
            }
        }
    }
    prepared::sweep::sweep(store, root.as_deref(), elevated, SystemTime::now());
    scratch::sweep(&store.join("tmp"));
    // the time is set, because creating an empty file again need not change it
    File::create(store.join("sweep.stamp"))?.set_modified(SystemTime::now())?;
    Ok(())
}

/// Whether `path` exists and neither is nor holds the store in use, however the two are spelled or linked.
fn is_outside(path: &Path, store: &Path) -> bool {
    match (path.canonicalize(), store.canonicalize()) {
        (Ok(path), Ok(store)) => !store.starts_with(path),
        _ => false,
    }
}

/// The `sweep --elevatedChild` command, started when the app at `root` needs a repair that its user may not make. It
/// works inside `root` only and opens no store.
pub fn sweep_elevated_child(root: &Path) -> Result<()> {
    recover::recover(None, root, recover::SWAP_LOCK_WAIT)?;
    if let Some(updater) = old_updater(root) {
        delete(&updater, true);
    }
    Ok(())
}

/// The previous updater, which an apply leaves beside the one it put in place.
fn old_updater(root: &Path) -> Option<PathBuf> {
    (cfg!(windows) && root.join("Update.exe").exists()).then(|| root.join("Update.exe.old"))
}

/// What earlier versions left of the app at `root`: the packages directory at each of its default places, the folders
/// of legacy mode (an updater that sweeps has ended it), and the previous updater that an apply left.
fn old_state(store: &Path, root: &Path) -> Vec<PathBuf> {
    // a store that is an old packages directory still has what was kept there
    let mut paths = vec![store.join("VelopackTemp")];
    if let Ok(entries) = fs::read_dir(store) {
        paths.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|e| e == "nupkg")),
        );
    }
    paths.extend(old_updater(root));
    if cfg!(windows) {
        paths.extend([root.join("packages"), root.join(".velopack-legacy")]);
    }
    match auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root.to_path_buf(), None)) {
        Ok(locator) => {
            let app_id = locator.get_manifest_id();
            paths.push(store.join("apps").join(&app_id).join("legacy"));
            paths.extend(old_packages_places(&app_id));
        }
        Err(e) => info!("The app at {:?} is not installed ({}), so its old packages are not looked for.", root, e),
    }
    paths
}

/// Where the packages of an app were.
#[cfg(windows)]
fn old_packages_places(app_id: &str) -> Vec<PathBuf> {
    let local_app_data = velopack::known_path::get_local_app_data();
    local_app_data.map(|dir| fallback_places(&dir.join(app_id))).unwrap_or_default()
}

/// What an app whose root could not hold its packages kept in the folder with its name in the local app data. The same
/// folder is the default root of an install for this user, which is left alone, and a usual folder for the data of an
/// app, so it counts only with the copy of the updater that such an app made there.
#[cfg(windows)]
fn fallback_places(fallback: &Path) -> Vec<PathBuf> {
    if fallback.join("current").exists() || !fallback.join("Update.exe").exists() {
        return Vec::new();
    }
    vec![fallback.join("packages"), fallback.join("Update.exe")]
}

/// Where the packages of an app were.
#[cfg(target_os = "macos")]
pub fn old_packages_places(app_id: &str) -> Vec<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir();
    home.map(|home| home.join("Library/Caches/velopack").join(app_id)).into_iter().collect()
}

/// Where the packages of an app were.
#[cfg(target_os = "linux")]
fn old_packages_places(app_id: &str) -> Vec<PathBuf> {
    store::old_packages_place(app_id).into_iter().collect()
}

fn delete(path: &Path, elevated: bool) {
    let result = match fs::symlink_metadata(path) {
        Err(_) => return,
        Ok(meta) if meta.is_dir() => dir::delete_tree(path, elevated),
        Ok(_) => fs::remove_file(path),
    };
    match result {
        Ok(()) => info!("Deleted {:?}.", path),
        Err(e) => warn!("Failed to delete {:?}: {}", path, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_or_holds_the_store_is_known_by_any_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("App");
        fs::create_dir_all(app.join("packages")).unwrap();
        fs::create_dir_all(app.join("current")).unwrap();

        for store in [app.join("packages"), app.join("current").join("..").join("packages")] {
            assert!(!is_outside(&app, &store));
            assert!(!is_outside(&app.join("packages"), &store));
            assert!(!is_outside(&app.join("current").join("..").join("..").join("App"), &store));
            assert!(is_outside(&app.join("current"), &store));
            assert!(!is_outside(&app.join("missing"), &store), "nothing to delete");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_fallback_folder_is_left_alone_when_it_is_an_install_or_has_no_updater() {
        let tmp = tempfile::tempdir().unwrap();
        let fallback = tmp.path().join("App");
        fs::create_dir_all(fallback.join("packages")).unwrap();
        assert!(fallback_places(&fallback).is_empty(), "the folder of the app itself");
        fs::write(fallback.join("Update.exe"), "").unwrap();
        assert_eq!(fallback_places(&fallback), [fallback.join("packages"), fallback.join("Update.exe")]);
        fs::create_dir_all(fallback.join("current")).unwrap();
        assert!(fallback_places(&fallback).is_empty(), "an install");
    }
}
