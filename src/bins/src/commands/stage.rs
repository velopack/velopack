use crate::delta::stage::{clean_up, from_bundle, from_package, from_ranges, Invalid, Report};
use crate::prepared::{dir, files};
use crate::shared::{self, failpoint};
use anyhow::{Context, Result};
use std::cell::Cell;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use velopack::bundle::{BundleZip, Manifest};
use velopack::store::{self, Record, RecordState};
use velopack::VelopackAsset;

/// Runs `on_exit` on a background thread as soon as process `pid` has exited (or cannot be found). Where the system
/// cannot wait for a process, nothing is watched.
fn spawn_parent_watchdog(pid: u32, on_exit: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || match velopack::process::wait_for_pid_to_exit(pid, None) {
        // a Linux kernel before 5.3 cannot wait for a process that is not a child
        Err(e) if e.kind() == ErrorKind::Unsupported => warn!("Process {} cannot be watched ({}). Continuing...", pid, e),
        result => {
            debug!("Watched process {} has exited ({:?})", pid, result);
            on_exit();
        }
    });
}

/// The `stage` command: one run of [`stage`] for the library, which reads the lines that start with `VPK:` and the
/// exit code. The asset comes on stdin. Returns the exit code: 0 the update is ready, 3 the library has to download
/// what the `VPK:NEED` lines name and run the command again, 2 the package cannot be used, 4 a disk operation failed,
/// 1 anything else.
pub fn stage_command(store: &Path, root: &Path, app_id: &str, parent_pid: u32, whole: bool) -> i32 {
    // the parent holds the lock of the app, so nothing goes on without it
    spawn_parent_watchdog(parent_pid, move || {
        warn!("The parent process {} is gone, exiting.", parent_pid);
        std::process::exit(1);
    });

    let last_percent = Cell::new(-1);
    let print = |report: Report| match report {
        Report::Area(dir) => println!("VPK:AREA {}", dir.display()),
        Report::Progress(percent) if percent > last_percent.get() => {
            last_percent.set(percent);
            println!("VPK:PROGRESS {percent}");
        }
        Report::Progress(_) => {}
        Report::Need(offset, length) => println!("VPK:NEED {offset} {length}"),
        Report::NeedPackage => println!("VPK:NEED-PACKAGE"),
    };
    let asset = read_asset(std::io::stdin().lock()).context("The asset on the standard input cannot be read");
    match asset.and_then(|asset| stage(store, root, app_id, &asset, whole, shared::is_elevated(), &print)) {
        Ok(true) => 0,
        Ok(false) => 3,
        Err(e) => stage_failed(&e),
    }
}

/// Reads the asset that the library sends.
fn read_asset(mut input: impl Read) -> Result<VelopackAsset> {
    let mut json = Vec::new();
    input.read_to_end(&mut json)?;
    // .NET Framework writes a byte order mark first when the console of the app uses UTF-8
    Ok(serde_json::from_slice(json.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&json))?)
}

/// Tells the library why a run of the `stage` command failed. Returns the exit code.
pub fn stage_failed(e: &anyhow::Error) -> i32 {
    error!("Failed to stage the update: {:#}", e);
    println!("VPK:ERROR {}", format!("{e:#}").replace(['\r', '\n'], " "));
    if e.is::<Invalid>() {
        2
    } else if e.chain().any(|cause| cause.is::<std::io::Error>()) {
        4
    } else {
        1
    }
}

/// Builds the update to `asset` for the app at `root` in its prepared directory, as far as that goes with what is
/// there: every run starts from what is on disk, so a run after a kill is like any other. Returns whether the update
/// is ready to be applied; if not, `report` was told what has to be downloaded first. The caller holds the lock of
/// the app.
pub fn stage(store: &Path, root: &Path, app_id: &str, asset: &VelopackAsset, whole: bool, elevated: bool, report: &dyn Fn(Report)) -> Result<bool> {
    if asset.SHA256.is_empty() && asset.SHA1.is_empty() {
        return Err(Invalid("The asset has no checksum.".to_owned()).into());
    }
    let run = Run {
        store,
        root: store::resolve_root(root),
        elevated,
    };
    let (id, record, dir) = run.find_or_create(app_id, asset)?;
    report(Report::Area(&dir));
    if record.State != RecordState::Ready {
        let built = if whole {
            from_package(&dir, asset, report)
        } else {
            from_ranges(&dir, &run.root, asset, report)
        };
        let made_ready = built.and_then(|entries| match entries {
            Some(entries) => run.make_ready(&id, &dir, record, &entries).map(|_| true),
            None => Ok(false),
        });
        match made_ready {
            Ok(true) => {}
            Err(e) if e.is::<Invalid>() => {
                // nothing can be made of what the directory holds
                run.discard(|other, _| other == id);
                return Err(e);
            }
            other => return other,
        }
    }
    // also when an earlier run made the update ready and was killed before it got here
    clean_up(&dir);
    run.discard(|other, _| other != id);
    Ok(true)
}

/// Builds the update to the whole package `bundle`, whose manifest is `manifest`, for the app at `root`: for a caller
/// that has the package itself and applies the update at once. Returns the id of the update, its record with the list
/// of the tree and the stamp of the installed app, and its prepared directory. The record stays `Downloading` in the
/// store, so what a kill leaves is cleaned up like a download that nobody continues. The caller holds the lock of the
/// app.
pub fn stage_bundle(
    store: &Path,
    root: &Path,
    manifest: &Manifest,
    bundle: &BundleZip,
    elevated: bool,
    progress: &dyn Fn(i16),
) -> Result<(String, Record, PathBuf)> {
    let run = Run {
        store,
        root: store::resolve_root(root),
        elevated,
    };
    let asset = VelopackAsset {
        PackageId: manifest.id.clone(),
        Version: manifest.version.to_string(),
        Type: "Full".to_owned(),
        ..Default::default()
    };
    let (id, record, dir) = run.create(&manifest.id, &asset)?;
    match from_bundle(&dir, bundle, progress).and_then(|entries| run.list(&dir, record, &entries)) {
        Ok(record) => {
            clean_up(&dir);
            Ok((id, record, dir))
        }
        Err(e) => {
            run.discard(|other, _| other == id);
            Err(e)
        }
    }
}

/// Makes every update of the app at `root` garbage and deletes it. The caller holds the lock of the app.
pub fn discard_updates(store: &Path, root: &Path, elevated: bool) {
    let run = Run {
        store,
        root: store::resolve_root(root),
        elevated,
    };
    run.discard(|_, _| true);
}

/// Where and as whom a run works.
struct Run<'a> {
    store: &'a Path,
    root: PathBuf,
    elevated: bool,
}

impl Run<'_> {
    /// The records of the updates of this root, with their ids.
    fn records(&self) -> impl Iterator<Item = (String, Record)> + '_ {
        let records = store::read_records(self.store).into_iter();
        records.filter(|(_, record)| store::same_root(&record.Root, &self.root))
    }

    /// The update to `asset` that an earlier run left ready or began, else a new one. Returns its id, its record and
    /// its prepared directory.
    fn find_or_create(&self, app_id: &str, asset: &VelopackAsset) -> Result<(String, Record, PathBuf)> {
        let stamp = store::base_stamp(&self.root);
        for (id, record) in self.records().filter(|(_, record)| store::is_same_asset(&record.Asset, asset)) {
            let found = dir::locate(self.store, &id, &self.root);
            let is_usable = match record.State {
                RecordState::Ready => found.is_some() && record.BaseStamp == stamp,
                RecordState::Downloading => true,
                RecordState::Garbage => false,
            };
            if !is_usable {
                continue;
            }
            // an elevated process never uses what is in a place that the user can write
            if self.elevated && found.as_ref().is_some_and(|dir| dir.starts_with(dir::areas(self.store))) {
                self.discard(|other, _| other == id);
                continue;
            }
            if record.State == RecordState::Downloading {
                // the time of the record says when the download was last worked on
                record.write(&store::record_path(self.store, &id))?;
            }
            let dir = match found {
                Some(dir) => dir,
                // the run that wrote the record was killed before it created the directory
                None => dir::make(self.store, &id, &self.root, self.elevated)?,
            };
            return Ok((id, record, dir));
        }

        self.create(app_id, asset)
    }

    /// Begins a new update to `asset`, in the place of every other that was begun. Returns its id, its record and its
    /// prepared directory.
    fn create(&self, app_id: &str, asset: &VelopackAsset) -> Result<(String, Record, PathBuf)> {
        self.discard(|_, record| record.State == RecordState::Downloading);
        let record = Record {
            Format: store::RECORD_FORMAT,
            AppId: app_id.to_owned(),
            Root: self.root.to_string_lossy().into_owned(),
            State: RecordState::Downloading,
            BaseStamp: String::new(),
            FilesSHA256: String::new(),
            Asset: asset.clone(),
        };
        let (id, dir) = dir::create(self.store, &record, self.elevated)?;
        Ok((id, record, dir))
    }

    /// Writes the list of the tree in `dir`. Returns the record with the list and the stamp of the installed app.
    fn list(&self, dir: &Path, mut record: Record, entries: &[files::Entry]) -> Result<Record> {
        // an app counts as complete when its manifest is there, so a tree without one could never be applied
        let manifest = store::manifest_path(&dir.join("current"));
        if !manifest.exists() {
            return Err(Invalid("The package has no manifest where an app has it.".to_owned()).into());
        }
        // and it is found by what its manifest says, which on Linux is inside the AppImage
        #[cfg(not(target_os = "linux"))]
        read_manifest(&manifest).map_err(crate::delta::stage::package_error)?;
        record.FilesSHA256 = files::write(dir, entries)?;
        record.BaseStamp = store::base_stamp(&self.root);
        Ok(record)
    }

    /// Writes the list of the tree in `dir` and makes its update ready.
    fn make_ready(&self, id: &str, dir: &Path, record: Record, entries: &[files::Entry]) -> Result<()> {
        let mut record = self.list(dir, record, entries)?;
        failpoint::hit("before-ready");
        record.State = RecordState::Ready;
        record.write(&store::record_path(self.store, id))?;
        failpoint::hit("record-ready");
        Ok(())
    }

    /// Makes the updates of this root that `which` picks garbage and deletes them. What fails is left to a sweep.
    fn discard(&self, which: impl Fn(&str, &Record) -> bool) {
        for (id, mut record) in self.records().filter(|(id, record)| which(id, record)) {
            record.State = RecordState::Garbage;
            let marked = record.write(&store::record_path(self.store, &id)).map_err(anyhow::Error::from);
            if let Err(e) = marked.and_then(|_| dir::remove(self.store, &id, &self.root, self.elevated)) {
                warn!("Failed to remove the update {} of {}: {:#}", id, record.AppId, e);
            }
        }
    }
}

/// Reads the manifest file of an app.
#[cfg(not(target_os = "linux"))]
fn read_manifest(path: &Path) -> Result<Manifest, velopack::Error> {
    velopack::bundle::read_manifest_from_string(&std::fs::read_to_string(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_asset_can_begin_with_a_byte_order_mark() {
        for json in ["{\"FileName\":\"a.nupkg\"}", "\u{feff}{\"FileName\":\"a.nupkg\"}"] {
            assert_eq!(read_asset(json.as_bytes()).unwrap().FileName, "a.nupkg");
        }
    }

    /// A manifest that the system does not let the run read says nothing about the package.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_manifest_that_cannot_be_read_is_a_failure_of_the_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let run = Run {
            store: tmp.path(),
            root: tmp.path().join("root"),
            elevated: false,
        };
        let record = Record {
            Format: store::RECORD_FORMAT,
            AppId: "App".to_owned(),
            Root: String::new(),
            State: RecordState::Downloading,
            BaseStamp: String::new(),
            FilesSHA256: String::new(),
            Asset: VelopackAsset::default(),
        };
        let manifest = store::manifest_path(&tmp.path().join("current"));

        // a folder cannot be read as a file
        std::fs::create_dir_all(&manifest).unwrap();
        assert_eq!(stage_failed(&run.list(tmp.path(), record.clone(), &[]).unwrap_err()), 4);

        std::fs::remove_dir(&manifest).unwrap();
        std::fs::write(&manifest, "not a manifest").unwrap();
        assert_eq!(stage_failed(&run.list(tmp.path(), record, &[]).unwrap_err()), 2);
    }

    #[cfg(windows)]
    #[test]
    fn watchdog_fires_when_the_parent_exits() {
        use std::time::{Duration, Instant};
        // a parent that lives about 2 seconds
        let mut parent = std::process::Command::new("cmd")
            .args(["/c", "ping -n 3 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        spawn_parent_watchdog(parent.id(), move || {
            let _ = tx.send(Instant::now());
        });
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "fired while the parent was alive");
        let fired = rx.recv_timeout(Duration::from_secs(15)).expect("fired after the parent exited");
        let _ = parent.wait();
        assert!(
            fired.duration_since(started) >= Duration::from_secs(1),
            "fired after {:?}",
            fired.duration_since(started)
        );
    }
}
