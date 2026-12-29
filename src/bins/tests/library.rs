//! The Rust library with the update binary: it downloads an update through a source in the rounds that the `stage`
//! command asks for, takes the whole package when the source has no ranges and never because a connection dropped,
//! and starts `apply-prepared` and `sweep` with arguments that the binary takes. No test waits for real before it
//! downloads again.

mod common;
use common::package::*;
use common::*;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tempfile::{tempdir, TempDir};
use velopack::bundle::Manifest;
use velopack::locator::{VelopackLocator, VelopackLocatorConfig};
use velopack::sources::UpdateSource;
use velopack::store::{self, RecordState};
use velopack::{staging, ApplyWaitMode, Error, UpdateCheck, UpdateManager, UpdateOptions, VelopackApp, VelopackAsset, VelopackAssetFeed};
use velopack_bins::prepared::dir;
use velopack_bins::prepared::files::{self, LISTED};

const APP: &str = "LibraryTestApp";

/// An installed app with the update binary as its updater, an empty store and the package of another version.
struct App {
    _tmp: TempDir,
    store: PathBuf,
    root: PathBuf,
    updater: PathBuf,
    /// The other version as its package has it.
    tree: Tree,
    package: Package,
}

fn app_with_update_to(version: &str) -> App {
    let tmp = tempdir().unwrap();
    let folder = store::resolve_root(tmp.path());
    let mut rng = Rng(11);
    let mut installed = random_tree(&mut rng, APP, "1.0.0", 4);
    let mut tree = next_version(&mut rng, APP, version, &installed);
    // Most of the app is one file that no version changes. Without it, all that could be reused can be in gaps that are
    // too small to be left out of a request. An AppImage has a single file, and that is large enough.
    if !cfg!(target_os = "linux") {
        let path = if cfg!(target_os = "macos") {
            "Contents/Resources/large.bin"
        } else {
            "large.bin"
        };
        let large = Item::File(rng.bytes(300_000));
        installed.insert(path.to_owned(), large.clone());
        tree.insert(path.to_owned(), large);
    }
    let root = install(&folder.join("apps"), APP, &installed);
    // an installed app is older than its update, and so is its manifest
    let manifest = store::manifest_path(&store::app_path(&root));
    let a_minute_ago = SystemTime::now() - Duration::from_secs(60);
    File::options().write(true).open(manifest).unwrap().set_modified(a_minute_ago).unwrap();
    // applying an update leaves the registry and the shortcuts of this machine alone
    #[cfg(windows)]
    fs::write(root.join(".portable"), "").unwrap();
    let package = pack(APP, version, &tree);
    let updater = install_updater(tmp.path(), &root, APP);
    App {
        store: folder.join("store"),
        _tmp: tmp,
        root,
        updater,
        tree,
        package,
    }
}

fn app() -> App {
    app_with_update_to("2.0.0")
}

impl App {
    fn config(&self) -> VelopackLocatorConfig {
        // the manifest of an AppImage is where the image is mounted, beside the updater
        let manifest = if cfg!(target_os = "linux") {
            self.updater.with_file_name("sq.version")
        } else {
            store::manifest_path(&store::app_path(&self.root))
        };
        VelopackLocatorConfig {
            RootAppDir: self.root.clone(),
            UpdateExePath: self.updater.clone(),
            PackagesDir: self.store.clone(),
            CurrentBinaryDir: manifest.parent().unwrap().to_path_buf(),
            ManifestPath: manifest,
            IsPortable: true,
        }
    }

    fn locator(&self) -> VelopackLocator {
        VelopackLocator::new(&self.config()).unwrap()
    }

    /// A source that has the package and downloads ranges of it as `answer` says.
    fn source(&self, answer: impl Fn(usize, u64) -> Answer + Send + Sync + 'static) -> MemorySource {
        MemorySource {
            package: self.package.bytes.clone(),
            asset: self.package.asset.clone(),
            answer: Box::new(answer),
            range_requests: Mutex::new(Vec::new()),
            package_failures: AtomicUsize::new(0),
            package_downloads: AtomicUsize::new(0),
        }
    }

    /// The asset of the package with checksums that are not those of the package: the whole package would be
    /// refused, so an update that gets ready was built from ranges.
    fn asset_for_ranges_only(&self) -> VelopackAsset {
        VelopackAsset {
            SHA1: "0".repeat(40),
            SHA256: "0".repeat(64),
            ..self.package.asset.clone()
        }
    }

    /// The asset of the package as an older vpk writes it.
    fn asset_without_index(&self) -> VelopackAsset {
        asset_of(APP, "2.0.0", &self.package.bytes)
    }

    /// The prepared directories at the home of the app.
    fn directories(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(dir::home(&self.root).unwrap()).unwrap();
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| dir::id_of(path.file_name().unwrap()).is_some())
            .collect()
    }

    /// Checks that the update is ready, that it is exactly the version of the package, and that nothing it was built
    /// from is left.
    fn assert_ready(&self) {
        let (id, record) = store::find_pending(&self.store, &self.root).expect("an update that is ready");
        let dir = dir::locate(&self.store, &id, &self.root).unwrap();
        assert!(
            read_tree(&dir, &LISTED) == placed(APP, &self.tree, true),
            "the tree is not the one of the package"
        );
        files::verify(&dir, &record.FilesSHA256).unwrap();
        for name in ["ranges.bin", "package.nupkg", "part"] {
            assert!(!dir.join(name).exists(), "{name} is left");
        }
        assert_eq!(self.directories(), [dir]);
    }

    /// The file of the installed app that tells its version: its manifest, on Linux the AppImage itself.
    fn installed_manifest(&self) -> Vec<u8> {
        fs::read(store::manifest_path(&store::app_path(&self.root))).unwrap()
    }

    /// The same file of the other version.
    fn manifest_of_update(&self) -> &Item {
        let is_manifest = |path: &str, item: &Item| matches!(item, Item::File(_)) && (cfg!(target_os = "linux") || path.ends_with("sq.version"));
        self.tree.iter().find(|(path, item)| is_manifest(path, item)).unwrap().1
    }
}

/// What the range method of a [`MemorySource`] does with a request.
#[derive(Clone, Copy)]
enum Answer {
    Bytes,
    Fail,
    NotSupported,
    /// One byte less than asked for.
    Short,
}

/// A custom source that has one package in memory.
struct MemorySource {
    package: Vec<u8>,
    asset: VelopackAsset,
    /// What to do with a range request, by its number (from 0) and its offset.
    answer: Box<dyn Fn(usize, u64) -> Answer + Send + Sync>,
    /// Offset and length of every range request.
    range_requests: Mutex<Vec<(u64, usize)>>,
    /// How often the download of the whole package fails before it works.
    package_failures: AtomicUsize,
    package_downloads: AtomicUsize,
}

impl MemorySource {
    fn range_requests(&self) -> Vec<(u64, usize)> {
        self.range_requests.lock().unwrap().clone()
    }

    fn package_downloads(&self) -> usize {
        self.package_downloads.load(Ordering::Relaxed)
    }
}

impl UpdateSource for MemorySource {
    fn get_release_feed(&self, _channel: &str, _app: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        Ok(VelopackAssetFeed {
            Assets: vec![self.asset.clone()],
        })
    }

    fn download_release_entry(&self, _asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        if self.package_downloads.fetch_add(1, Ordering::Relaxed) < self.package_failures.load(Ordering::Relaxed) {
            return Err(Error::Other("the download failed".to_owned()));
        }
        progress_sender.map(|sender| sender.send(50));
        Ok(fs::write(local_file, &self.package)?)
    }

    fn download_release_entry_range(&self, _asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let number = {
            let mut requests = self.range_requests.lock().unwrap();
            requests.push((offset, length));
            requests.len() - 1
        };
        let bytes = &self.package[offset as usize..][..length];
        match (self.answer)(number, offset) {
            Answer::Bytes => Ok(bytes.to_vec()),
            Answer::Fail => Err(Error::Other("the range failed".to_owned())),
            Answer::NotSupported => Err(Error::NotSupported("this source has no ranges".to_owned())),
            Answer::Short => Ok(bytes[1..].to_vec()),
        }
    }
}

/// A custom source as it was written before sources could download ranges.
struct SourceWithoutRanges(MemorySource);

impl UpdateSource for SourceWithoutRanges {
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        self.0.get_release_feed(channel, app, staged_user_id)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        self.0.download_release_entry(asset, local_file, progress_sender)
    }
}

/// What a download call did.
struct Download {
    result: Result<(), Error>,
    /// The waits before retries.
    waits: Vec<Duration>,
    progress: Vec<i16>,
}

fn download_as(app: &App, source: &dyn UpdateSource, asset: &VelopackAsset) -> Download {
    let waits = Mutex::new(Vec::new());
    let sleep = |wait| waits.lock().unwrap().push(wait);
    let (sender, receiver) = channel();
    let result = staging::download(&app.locator(), source, asset, Some(sender), &sleep);
    Download {
        result,
        waits: waits.into_inner().unwrap(),
        progress: receiver.try_iter().collect(),
    }
}

fn download(app: &App, source: &dyn UpdateSource) -> Download {
    download_as(app, source, &app.package.asset)
}

fn assert_progress(progress: &[i16]) {
    assert!(progress.windows(2).all(|pair| pair[0] < pair[1]), "{progress:?}");
    assert_eq!(progress.last(), Some(&100));
}

#[test]
fn a_custom_source_with_ranges_downloads_only_what_the_installed_version_lacks() {
    let app = app();
    let source = app.source(|_, _| Answer::Bytes);
    let asset = app.asset_for_ranges_only();
    let run = download_as(&app, &source, &asset);
    run.result.unwrap();

    app.assert_ready();
    assert_eq!(source.package_downloads(), 0);
    assert!(run.waits.is_empty());
    assert_progress(&run.progress);
    let requests = source.range_requests();
    assert_eq!(
        requests[0],
        (asset.ChunkIndexOffset, asset.ChunkIndexLength as usize),
        "the index comes first"
    );
    let downloaded: usize = requests.iter().map(|(_, length)| length).sum();
    assert!(
        downloaded < app.package.bytes.len() * 3 / 4,
        "{downloaded} of {} bytes",
        app.package.bytes.len()
    );

    // a second call finds the update ready and asks for nothing
    let again = download_as(&app, &source, &asset);
    again.result.unwrap();
    assert_eq!(again.progress, [100]);
    assert_eq!(source.range_requests().len(), requests.len());
}

#[test]
fn the_update_manager_downloads_and_tells_that_an_update_waits() {
    let app = app();
    let source = app.source(|_, _| Answer::Bytes);
    let manager = UpdateManager::new(source, None, Some(app.config())).unwrap();
    assert!(manager.get_update_pending_restart().is_none());
    let UpdateCheck::UpdateAvailable(update) = manager.check_for_updates().unwrap() else {
        panic!("no update was found")
    };

    let (sender, receiver) = channel();
    manager.download_updates(&update, Some(sender)).unwrap();
    assert_progress(&receiver.try_iter().collect::<Vec<_>>());
    app.assert_ready();
    assert_eq!(manager.get_update_pending_restart().unwrap().Version, "2.0.0");
}

#[test]
fn a_source_without_ranges_downloads_the_whole_package_once() {
    let whole_only = |app: &App| SourceWithoutRanges(app.source(|_, _| unreachable!()));
    let says_so = |app: &App| app.source(|_, _| Answer::NotSupported);
    let wrong_length = |app: &App| app.source(|_, _| Answer::Short);

    let app = app();
    let source = whole_only(&app);
    let run = download(&app, &source);
    run.result.unwrap();
    app.assert_ready();
    assert_eq!((source.0.package_downloads(), run.waits.len()), (1, 0));
    assert_progress(&run.progress);

    for source_of in [says_so, wrong_length] {
        let app = self::app();
        let source = source_of(&app);
        let run = download(&app, &source);
        run.result.unwrap();
        app.assert_ready();
        // the first answer tells, and nothing is tried again
        assert_eq!((source.range_requests().len(), source.package_downloads(), run.waits.len()), (1, 1, 0));
    }
}

#[test]
fn a_range_method_that_only_fails_ends_in_the_whole_package() {
    let app = app();
    let source = app.source(|_, _| Answer::Fail);
    let run = download(&app, &source);
    run.result.unwrap();
    app.assert_ready();
    assert_eq!((source.range_requests().len(), run.waits.len(), source.package_downloads()), (9, 8, 1));
}

#[test]
fn ranges_that_fail_now_and_then_are_tried_again() {
    let app = app();
    let source = app.source(|number, _| {
        if number % 3 == 0 {
            Answer::Fail
        } else {
            Answer::Bytes
        }
    });
    let run = download_as(&app, &source, &app.asset_for_ranges_only());
    run.result.unwrap();
    app.assert_ready();
    assert_eq!(source.package_downloads(), 0);
    assert!(!run.waits.is_empty());
}

/// A connection that drops is not answered with the download of the whole package: the call fails, and the next one
/// downloads what is still missing.
#[test]
fn a_download_that_fails_after_ranges_arrived_is_continued_by_the_next_call() {
    let app = app();
    let asset = app.asset_for_ranges_only();
    let index_offset = asset.ChunkIndexOffset;
    let broken = app.source(move |_, offset| {
        if offset == index_offset {
            Answer::Bytes
        } else {
            Answer::Fail
        }
    });
    let run = download_as(&app, &broken, &asset);
    assert!(matches!(run.result, Err(Error::Other(_))), "{:?}", run.result);
    assert_eq!(broken.package_downloads(), 0);
    assert!(store::find_pending(&app.store, &app.root).is_none());
    let (_, record) = store::read_records(&app.store).pop().unwrap();
    assert_eq!(record.State, RecordState::Downloading);
    let [dir] = &app.directories()[..] else {
        panic!("not one prepared directory")
    };
    assert!(dir.join("ranges.bin").metadata().unwrap().len() >= asset.ChunkIndexLength);

    let repaired = app.source(|_, _| Answer::Bytes);
    download_as(&app, &repaired, &asset).result.unwrap();
    app.assert_ready();
    assert_eq!(repaired.package_downloads(), 0);
    assert!(
        repaired.range_requests().iter().all(|(offset, _)| *offset != index_offset),
        "the index was downloaded twice"
    );
}

#[test]
fn the_whole_package_is_downloaded_when_the_feed_has_no_index() {
    let app = app();
    let source = app.source(|_, _| unreachable!());
    download_as(&app, &source, &app.asset_without_index()).result.unwrap();
    app.assert_ready();
    assert_eq!(source.package_downloads(), 1);
}

#[test]
fn the_download_of_the_whole_package_is_tried_three_times() {
    for (failures, is_ready) in [(2, true), (3, false)] {
        let app = app();
        let source = app.source(|_, _| unreachable!());
        source.package_failures.store(failures, Ordering::Relaxed);
        let run = download_as(&app, &source, &app.asset_without_index());
        assert_eq!(run.result.is_ok(), is_ready, "{:?}", run.result);
        assert_eq!(run.waits, [Duration::from_secs(2), Duration::from_secs(8)]);
        assert_eq!(source.package_downloads(), 3);
        assert_eq!(store::find_pending(&app.store, &app.root).is_some(), is_ready);
    }
}

#[test]
fn a_whole_package_with_a_wrong_checksum_is_an_error_and_leaves_nothing() {
    let app = app();
    let source = app.source(|_, _| unreachable!());
    let asset = VelopackAsset {
        SHA256: "0".repeat(64),
        ..app.asset_without_index()
    };
    let run = download_as(&app, &source, &asset);
    assert!(matches!(run.result, Err(Error::InvalidPackage(_))), "{:?}", run.result);
    assert_eq!(source.package_downloads(), 1);
    assert!(store::read_records(&app.store).is_empty());
    assert!(app.directories().is_empty());
}

#[test]
fn a_download_fails_while_another_one_holds_the_lock_of_the_app() {
    let app = app();
    let source = app.source(|_, _| Answer::Bytes);
    let held = store::try_lock_app(&app.store, APP).unwrap();
    let error = download(&app, &source).result.unwrap_err().to_string();
    assert!(error.contains("lock"), "{error}");
    assert!(source.range_requests().is_empty());

    drop(held);
    download(&app, &source).result.unwrap();
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let started = Instant::now();
    while !is_so() {
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// An upgrade, and a downgrade, which waits until the app itself asks to apply it.
#[test]
fn the_update_binary_applies_what_the_library_downloaded() {
    for (version, is_newer) in [("2.0.0", true), ("0.9.0", false)] {
        let app = app_with_update_to(version);
        let options = UpdateOptions {
            AllowVersionDowngrade: true,
            ..Default::default()
        };
        let manager = UpdateManager::new(app.source(|_, _| Answer::Bytes), Some(options), Some(app.config())).unwrap();
        let UpdateCheck::UpdateAvailable(update) = manager.check_for_updates().unwrap() else {
            panic!("no update to {version} was found")
        };
        manager.download_updates(&update, None).unwrap();
        assert_eq!(manager.get_update_pending_restart().is_some(), is_newer);

        manager
            .unsafe_apply_updates(&*update, true, ApplyWaitMode::NoWait, false, Vec::<String>::new())
            .unwrap();
        wait_until("the update was not applied", || store::read_records(&app.store).is_empty());
        assert!(
            Item::File(app.installed_manifest()) == *app.manifest_of_update(),
            "the app is not version {version}"
        );
        assert!(app.directories().is_empty());
        assert!(manager.get_update_pending_restart().is_none());
    }
}

#[test]
fn an_update_that_is_not_downloaded_is_not_applied() {
    let app = app();
    let manager = UpdateManager::new(app.source(|_, _| Answer::Bytes), None, Some(app.config())).unwrap();
    download(&app, &app.source(|_, _| Answer::Bytes)).result.unwrap();

    // another update waits, but this is not the one that was asked for
    let other = asset_of(APP, "3.0.0", b"another package");
    let result = manager.unsafe_apply_updates(&other, true, ApplyWaitMode::NoWait, false, Vec::<String>::new());
    assert!(result.unwrap_err().to_string().contains("3.0.0"));
    app.assert_ready();
}

#[test]
fn the_start_of_an_app_lets_the_update_binary_clean_up() {
    let app = app();
    // the time of a directory can be set only where a directory opens like a file
    #[cfg(unix)]
    let leftover = dir::home(&app.root).unwrap().join(dir::dir_name(&"a".repeat(32)));
    #[cfg(unix)]
    {
        fs::create_dir_all(&leftover).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
        File::open(&leftover).unwrap().set_modified(long_ago).unwrap();
    }

    VelopackApp::build().set_locator(app.config()).set_args(Vec::new()).run();
    wait_until("the sweep did not run", || app.store.join("sweep.stamp").exists());
    #[cfg(unix)]
    assert!(!leftover.exists(), "the sweep left a directory that nobody needs");
    assert!(app.store.join("apps").join(APP).join(".betaId").exists());
}
