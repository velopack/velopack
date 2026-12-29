//! Downloads and applies updates with the update binary of the installed app. Its `stage` command builds the new
//! version in a prepared directory, run by run, and this module downloads what a run asks for with the update source.
//! The directory of Velopack (`PackagesDir` of the locator) holds a record of the update, which says when it is ready.

pub mod fetch;
mod legacy;
mod runner;

use crate::locator::VelopackLocator;
use crate::sources::UpdateSource;
use crate::{store, Error, VelopackAsset};
use fetch::Fetched;
use semver::Version;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the `stage` command runs for a download of ranges before the whole package is taken instead. An update
/// takes three runs, and one more whenever downloaded data turns out damaged.
const MAX_RANGED_RUNS: u32 = 5;
const MAX_WHOLE_RUNS: u32 = 3;
/// The waits before the second and the third attempt to download a whole package.
const PACKAGE_RETRY_WAITS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(8)];
const SWEEP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The parts of the progress bar: the runs of `stage` before the download, the download, the runs after it.
const BEFORE_DOWNLOAD: (i16, i16) = (0, 10);
const DOWNLOAD: (i16, i16) = (10, 85);
const AFTER_DOWNLOAD: (i16, i16) = (85, 99);

/// Reports progress to the caller, never a lower number than before.
#[derive(Clone)]
struct Progress {
    sender: Option<Sender<i16>>,
    last: Arc<Mutex<i16>>,
}

impl Progress {
    fn send(&self, percent: i16) {
        let mut last = self.last.lock().unwrap();
        if percent > *last {
            *last = percent;
            if let Some(sender) = &self.sender {
                let _ = sender.send(percent);
            }
        }
    }

    /// Reports `percent` of one part of the bar.
    fn send_part(&self, (from, to): (i16, i16), percent: i16) {
        self.send(from + (to - from) * percent.clamp(0, 100) / 100);
    }
}

/// The root of the app as the update binary knows it.
fn root_of(locator: &VelopackLocator) -> PathBuf {
    #[cfg(target_os = "linux")]
    return locator.get_appimage_path();
    #[cfg(not(target_os = "linux"))]
    locator.get_root_dir()
}

/// Downloads the update to `asset` and has the update binary build it, so that it is ready to be applied. Only the
/// parts of the package that the installed version does not have are downloaded, as long as the package and the
/// source allow it; otherwise the whole package is. `sleep` waits before a retry.
pub fn download(
    locator: &VelopackLocator,
    source: &dyn UpdateSource,
    asset: &VelopackAsset,
    progress: Option<Sender<i16>>,
    sleep: &(dyn Fn(Duration) + Sync),
) -> Result<(), Error> {
    let store = locator.get_packages_dir();
    let root = root_of(locator);
    store::check_owner(&store)?;
    let _lock = store::lock_app(&store, &locator.get_manifest_id())
        .map_err(|e| Error::Other(format!("The lock of the app is not free, another update may be in progress: {}", e)))?;
    let progress = Progress {
        sender: progress,
        last: Arc::new(Mutex::new(-1)),
    };
    if store::find_pending(&store, &root).is_some_and(|(_, record)| store::is_same_asset(&record.Asset, asset)) {
        info!("The update to {} is ready already.", asset.Version);
        progress.send(100);
        return Ok(());
    }

    let mut ranged =
        asset.ChunkIndexLength > 0 && asset.ChunkIndexSHA256.len() == 64 && asset.ChunkIndexSHA256.bytes().all(|b| b.is_ascii_hexdigit());
    let mut ranges_arrived = false;
    let mut stage_part = BEFORE_DOWNLOAD;
    let (mut ranged_runs, mut whole_runs) = (0, 0);
    loop {
        if ranged && ranged_runs == MAX_RANGED_RUNS {
            warn!("The update is not ready after {} runs, downloading the whole package.", MAX_RANGED_RUNS);
            ranged = false;
        }
        if !ranged && whole_runs == MAX_WHOLE_RUNS {
            return Err(Error::Other(format!(
                "The update is not ready after {} runs with the whole package.",
                MAX_WHOLE_RUNS
            )));
        }
        if ranged {
            ranged_runs += 1;
        } else {
            whole_runs += 1;
        }

        let report = |percent| progress.send_part(stage_part, percent);
        let Some(run) = runner::run_stage(&locator.get_update_path(), &root, &store, asset, !ranged, &report)? else {
            return legacy::download(locator, source, asset, legacy::is_elevated(), &progress, sleep);
        };
        match (run.exit_code, run.area) {
            (0, _) => {
                progress.send(100);
                return Ok(());
            }
            (3, Some(dir)) if run.need_package => {
                download_package(source, asset, &dir.join("package.nupkg"), &progress, sleep)?;
                stage_part = AFTER_DOWNLOAD;
            }
            (3, Some(dir)) => {
                // the first thing that a run asks for is the index of the package, which is small
                let is_index = run.needs == [(asset.ChunkIndexOffset, asset.ChunkIndexLength as u32)];
                let total: u64 = run.needs.iter().map(|(_, length)| *length as u64).sum();
                let report = |bytes: u64| {
                    if !is_index {
                        progress.send_part(DOWNLOAD, (bytes * 100 / total.max(1)) as i16);
                    }
                };
                let (fetched, arrived) = fetch::fetch_ranges(source, asset, &run.needs, &dir.join("ranges.bin"), sleep, &report)?;
                ranges_arrived |= arrived > 0;
                match fetched {
                    Fetched::All if is_index => {}
                    Fetched::All => stage_part = AFTER_DOWNLOAD,
                    Fetched::NotSupported(reason) => {
                        info!("Downloading the whole package: {}", reason);
                        ranged = false;
                    }
                    // what arrived is kept, and the next call goes on from there
                    Fetched::GaveUp(e) if ranges_arrived => return Err(e),
                    Fetched::GaveUp(e) => {
                        warn!("No range of the package could be downloaded, downloading the whole package: {}", e);
                        ranged = false;
                    }
                }
            }
            (2, _) if ranged => {
                warn!("The update cannot be built from ranges, downloading the whole package: {}", run.error);
                ranged = false;
            }
            (2, _) => return Err(Error::InvalidPackage(run.error)),
            (code, _) => {
                return Err(Error::Other(format!(
                    "The update binary failed to build the update (exit code {}): {}",
                    code, run.error
                )))
            }
        }
    }
}

/// Downloads the whole package of `asset` to `file` with the source, in up to three attempts.
fn download_package(
    source: &dyn UpdateSource,
    asset: &VelopackAsset,
    file: &Path,
    progress: &Progress,
    sleep: &(dyn Fn(Duration) + Sync),
) -> Result<(), Error> {
    let attempt = || {
        // the source reports 0 to 100 for its download, which is one part of the bar
        let (sender, receiver) = std::sync::mpsc::channel();
        let progress = progress.clone();
        std::thread::spawn(move || receiver.iter().for_each(|percent| progress.send_part(DOWNLOAD, percent)));
        info!("Downloading the whole package '{}' to '{}'.", asset.FileName, file.display());
        source.download_release_entry(asset, file, Some(sender))
    };
    for wait in PACKAGE_RETRY_WAITS {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(e) => warn!("Failed to download '{}', trying again in {:?}: {}", asset.FileName, wait, e),
        }
        sleep(wait);
    }
    attempt()
}

/// The update that is downloaded and waits to be applied, if it is to a newer version than the installed one.
pub fn find_pending(locator: &VelopackLocator) -> Option<VelopackAsset> {
    let installed = locator.get_manifest_version();
    let ready = store::find_pending(&locator.get_packages_dir(), &root_of(locator)).map(|(_, record)| record.Asset);
    let pending = ready.or_else(|| legacy::find_pending(locator, legacy::is_elevated()))?;
    Version::parse(&pending.Version)
        .is_ok_and(|version| version > installed)
        .then_some(pending)
}

/// Starts the update binary, which applies the downloaded update to `asset`. It waits for the process `wait_pid` to
/// exit first, and starts the app again with `restart_args` if `restart`.
pub fn apply(
    locator: &VelopackLocator,
    asset: &VelopackAsset,
    silent: bool,
    wait_pid: Option<u32>,
    restart: bool,
    restart_args: Vec<OsString>,
) -> Result<(), Error> {
    let store = locator.get_packages_dir();
    store::check_owner(&store)?;
    let root = root_of(locator);
    let mut updater = locator.get_update_path();
    let mut args: Vec<OsString> = Vec::new();
    let mut places: Vec<OsString> = Vec::new();
    let pending = store::find_pending(&store, &root).filter(|(_, record)| store::is_same_asset(&record.Asset, asset));
    if let Some((id, _)) = pending {
        args.extend(["apply-prepared".into(), "--id".into(), id.into()]);
        places.extend(["--rootDir".into(), root.into(), "--storeDir".into(), store.into()]);
    } else {
        let (package, folder, legacy_updater) = legacy::find_package(locator, asset, legacy::is_elevated())
            .ok_or_else(|| Error::Other(format!("The update to version {} is not downloaded.", asset.Version)))?;
        updater = legacy_updater;
        args.extend(["apply".into(), "--package".into(), package.into()]);
        // On Linux every update binary finds the app from its own path, and those of vpk 1.0 and 1.1 do not find it
        // in an AppImage file.
        if !cfg!(target_os = "linux") {
            places.extend(["--rootDir".into(), root.into()]);
        }
        places.extend(["--packageDir".into(), folder.into()]);
    }
    if let Some(pid) = wait_pid {
        args.extend(["--waitPid".into(), pid.to_string().into()]);
    }
    if silent {
        args.push("--silent".into());
    }
    if !restart {
        args.push("--norestart".into());
    }
    // an update binary that is too old to know `--rootDir` reads no argument after it, so the places come last
    args.extend(places);
    if !restart_args.is_empty() {
        args.push("--".into());
        args.extend(restart_args);
    }
    crate::process::run_process(&updater, args, updater.parent(), false, None)?;
    Ok(())
}

/// Whether the update binary should clean up now: at the first run of the app, and when it last did so a day ago.
fn is_sweep_due(store: &Path, first_run: bool) -> bool {
    let last_sweep = std::fs::metadata(store.join("sweep.stamp")).and_then(|stamp| stamp.modified());
    first_run || !last_sweep.is_ok_and(|time| time.elapsed().is_ok_and(|age| age < SWEEP_INTERVAL))
}

/// For the start of the app: has the update binary remove, in the background, what no app of this user needs any more.
pub fn clean_up(locator: &VelopackLocator, first_run: bool) {
    let store = locator.get_packages_dir();
    if let Err(e) = store::check_owner(&store) {
        warn!("Nothing is cleaned up: {}", e);
        return;
    }
    legacy::clean(locator, legacy::is_elevated());
    if !is_sweep_due(&store, first_run) {
        return;
    }
    // the sweep deletes the place where earlier versions kept this id, so it is taken over first
    locator.get_staged_user_id();
    let mut command = runner::background_command(&locator.get_update_path());
    command.arg("sweep").arg("--storeDir").arg(store).arg("--rootDir").arg(root_of(locator));
    match command.spawn() {
        // nobody needs its result, but a process that ended stays in the process list until it is waited for
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => warn!("Failed to start the update binary to clean up: {}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::time::SystemTime;

    #[test]
    fn progress_never_goes_back() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let progress = Progress {
            sender: Some(sender),
            last: Arc::new(Mutex::new(-1)),
        };
        progress.send_part(BEFORE_DOWNLOAD, 50);
        progress.send_part(DOWNLOAD, 100);
        progress.send_part(DOWNLOAD, 20);
        progress.send_part(AFTER_DOWNLOAD, 0);
        progress.send_part(AFTER_DOWNLOAD, 200);
        progress.send(100);
        drop(progress);
        assert_eq!(receiver.iter().collect::<Vec<_>>(), [5, 85, 99, 100]);
    }

    #[test]
    fn a_sweep_is_due_at_the_first_run_and_once_a_day() {
        let store = tempfile::tempdir().unwrap();
        assert!(is_sweep_due(store.path(), false), "there was no sweep yet");

        let stamp = File::create(store.path().join("sweep.stamp")).unwrap();
        assert!(!is_sweep_due(store.path(), false));
        assert!(is_sweep_due(store.path(), true), "the first run");

        stamp.set_modified(SystemTime::now() - Duration::from_secs(23 * 60 * 60)).unwrap();
        assert!(!is_sweep_due(store.path(), false));
        stamp.set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)).unwrap();
        assert!(is_sweep_due(store.path(), false));
    }
}
