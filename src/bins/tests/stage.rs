//! The `stage` command: an update is built in its prepared directory from the installed app and from what the library
//! downloads, run by run, and nothing but a complete and right tree ever becomes ready.

mod common;
use common::package::*;
use common::*;

use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use tempfile::{tempdir, TempDir};
use velopack::misc::to_hex;
use velopack::store::{self, Record, RecordState};
use velopack::VelopackAsset;
use velopack_bins::delta::stage::{Invalid, Report};
use velopack_bins::prepared::files::{self, LISTED};
use velopack_bins::prepared::{dir, sweep};
use velopack_bins::{commands, shared};
use wait_timeout::ChildExt;

const APP: &str = "StageTestApp";

/// An installed app and an empty store in a temporary folder.
struct Installed {
    tmp: TempDir,
    store: PathBuf,
    root: PathBuf,
}

fn installed_as(app_id: &str, tree: &Tree) -> Installed {
    let tmp = tempdir().unwrap();
    let folder = store::resolve_root(tmp.path());
    let root = install(&folder.join("apps"), app_id, tree);
    Installed {
        tmp,
        store: folder.join("store"),
        root,
    }
}

fn installed(tree: &Tree) -> Installed {
    installed_as(APP, tree)
}

impl Installed {
    /// The records of the store with their ids.
    fn records(&self) -> Vec<(String, Record)> {
        store::read_records(&self.store)
    }

    /// The one record of the store, which is in the given state, and its prepared directory.
    fn only_update(&self, state: RecordState) -> (Record, PathBuf) {
        let records = self.records();
        let [(id, record)] = &records[..] else {
            panic!("not one record: {records:?}")
        };
        assert_eq!(record.State, state);
        (record.clone(), dir::locate(&self.store, id, &self.root).unwrap())
    }

    /// The files and links of the installed app, by their paths relative to the folder of its root.
    fn read(&self) -> Tree {
        let name = self.root.file_name().unwrap().to_str().unwrap();
        let mut tree = read_tree(self.root.parent().unwrap(), &[name]);
        // on Windows the prepared directories are inside the root
        tree.retain(|path, _| !path.contains("/.velopack-"));
        tree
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

    /// Checks that the update to `tree` is ready, complete and alone, and that nothing it was built from is left.
    fn assert_ready(&self, app_id: &str, tree: &Tree) {
        let (record, dir) = self.only_update(RecordState::Ready);
        assert_eq!(self.directories(), std::slice::from_ref(&dir));
        assert!(
            read_tree(&dir, &LISTED) == placed(app_id, tree, true),
            "the tree is not the one of the package"
        );
        files::verify(&dir, &record.FilesSHA256).unwrap();
        assert_eq!(record.BaseStamp, store::base_stamp(&self.root));
        assert_eq!(
            store::find_pending(&self.store, &self.root).unwrap().1.Asset.Version,
            record.Asset.Version
        );
        for entry in fs::read_dir(&dir).unwrap() {
            let name = entry.unwrap().file_name();
            assert!(name == "files.txt" || LISTED.iter().any(|part| name == *part), "{name:?} is left");
        }
    }
}

/// What a run of `stage` told the library.
#[derive(Debug, Default)]
struct Run {
    /// The exit code of the command.
    code: i32,
    area: Option<PathBuf>,
    needs: Vec<(u64, u64)>,
    need_package: bool,
    progress: Vec<i16>,
    error: String,
}

impl Run {
    fn dir(&self) -> &Path {
        self.area.as_ref().unwrap()
    }
}

const READY: i32 = 0;
const NEEDS_MORE: i32 = 3;
const INVALID: i32 = 2;

/// Runs `stage` in this process, as the given app and as a process that is elevated or not.
fn stage_as(app: &Installed, app_id: &str, asset: &VelopackAsset, whole: bool, elevated: bool) -> Run {
    let run = RefCell::new(Run::default());
    let result = commands::stage(&app.store, &app.root, app_id, asset, whole, elevated, &|report| {
        let mut run = run.borrow_mut();
        match report {
            Report::Area(dir) => run.area = Some(dir.to_path_buf()),
            Report::Progress(percent) => run.progress.push(percent),
            Report::Need(offset, length) => run.needs.push((offset, length)),
            Report::NeedPackage => run.need_package = true,
        }
    });
    let mut run = run.into_inner();
    match result {
        Ok(true) => run.code = READY,
        Ok(false) => run.code = NEEDS_MORE,
        Err(e) => {
            run.code = if e.is::<Invalid>() {
                INVALID
            } else {
                1
            };
            run.error = format!("{e:#}");
        }
    }
    run
}

fn stage(app: &Installed, asset: &VelopackAsset, whole: bool) -> Run {
    stage_as(app, APP, asset, whole, false)
}

/// The update binary where it finds the manifest of the app.
fn updater(app: &Installed) -> PathBuf {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_update"));
    if !cfg!(target_os = "linux") {
        return binary;
    }
    // the updater of an AppImage runs from where the image is mounted
    let mounted = app.tmp.path().join("mount/usr/bin");
    let updater = mounted.join("UpdateNix");
    if !updater.exists() {
        fs::create_dir_all(&mounted).unwrap();
        fs::write(mounted.join("sq.version"), manifest_of(APP, "1.0.0")).unwrap();
        fs::hard_link(&binary, &updater)
            .or_else(|_| fs::copy(&binary, &updater).map(|_| ()))
            .unwrap();
    }
    updater
}

/// The `stage` command for `app` with the given arguments. It is not started yet.
fn stage_command(app: &Installed, args: &[&str]) -> Command {
    let mut command = Command::new(updater(app));
    command.arg("stage").args(args);
    command.arg("--rootDir").arg(&app.root).arg("--storeDir").arg(&app.store);
    command.arg("--log").arg(app.tmp.path().join("update.log"));
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    command
}

/// Runs the `stage` command as the library does, with the asset on its standard input, and reads what it prints.
fn run_command(mut command: Command, input: &str) -> Run {
    let mut child = command.spawn().unwrap();
    // a command that ends early does not read it
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let mut run = Run {
        code: output.status.code().unwrap(),
        ..Run::default()
    };
    let text = String::from_utf8(output.stdout).unwrap();
    let mut lines = text.lines().filter(|line| line.starts_with("VPK:"));
    assert_eq!(lines.next(), Some("VPK:STAGE 1"), "{text}");
    for line in lines {
        let (name, value) = line.split_once(' ').unwrap_or((line, ""));
        match name {
            "VPK:AREA" => run.area = Some(PathBuf::from(value)),
            "VPK:PROGRESS" => run.progress.push(value.parse().unwrap()),
            "VPK:NEED" => {
                let (offset, length) = value.split_once(' ').unwrap();
                run.needs.push((offset.parse().unwrap(), length.parse().unwrap()));
            }
            "VPK:NEED-PACKAGE" => run.need_package = true,
            "VPK:ERROR" => run.error = value.to_owned(),
            _ => panic!("unknown line: {line}"),
        }
    }
    run
}

/// Runs the `stage` command of the update binary for `asset`, up to the kill point with the given name.
fn stage_binary(app: &Installed, asset: &VelopackAsset, whole: bool, kill_point: &str) -> Run {
    let parent = std::process::id().to_string();
    let mut command = stage_command(app, &["--parentPid", &parent]);
    command.args(whole.then_some("--whole")).env("VELOPACK_FAILPOINT", kill_point);
    run_command(command, &serde_json::to_string(asset).unwrap())
}

/// A record of `ranges.bin` as the library appends it.
fn range_record(offset: u64, bytes: &[u8]) -> Vec<u8> {
    [b"VRNG", &offset.to_le_bytes()[..], &(bytes.len() as u32).to_le_bytes(), bytes].concat()
}

fn range_of(package: &[u8], (offset, length): (u64, u64)) -> &[u8] {
    &package[offset as usize..(offset + length) as usize]
}

fn append(dir: &Path, bytes: &[u8]) {
    let mut ranges = File::options().append(true).create(true).open(dir.join("ranges.bin")).unwrap();
    ranges.write_all(bytes).unwrap();
}

/// Does what the library does after a run: downloads what the run asked for into the prepared directory.
fn download(run: &Run, package: &[u8]) {
    if run.need_package {
        fs::write(run.dir().join("package.nupkg"), package).unwrap();
    }
    for need in &run.needs {
        append(run.dir(), &range_record(need.0, range_of(package, *need)));
    }
}

/// Runs `stage` and downloads what it asks for until the update is ready. Returns the runs.
fn update_by(package: &Package, stage: impl Fn(&VelopackAsset) -> Run) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    loop {
        let run = stage(&package.asset);
        assert!(run.code == READY || run.code == NEEDS_MORE, "{run:?} after {runs:?}");
        assert_eq!(run.code == NEEDS_MORE, run.need_package || !run.needs.is_empty(), "{run:?}");
        assert!(runs.len() < 5, "the update does not get ready: {runs:?}");
        download(&run, &package.bytes);
        runs.push(run);
        if runs.last().unwrap().code == READY {
            return runs;
        }
    }
}

fn update(app: &Installed, package: &Package, whole: bool) -> Vec<Run> {
    update_by(package, |asset| stage(app, asset, whole))
}

/// The ranges that the runs asked for, in the order of the package.
fn needs_of(runs: &[Run]) -> Vec<(u64, u64)> {
    let mut needs: Vec<(u64, u64)> = runs.iter().flat_map(|run| run.needs.clone()).collect();
    needs.sort_unstable();
    needs
}

fn downloaded(runs: &[Run]) -> u64 {
    needs_of(runs).iter().map(|(_, length)| length).sum()
}

/// Two versions of an app that have a lot in common, and the package of the second.
fn two_versions(seed: u64) -> (Tree, Tree, Package) {
    let mut rng = Rng(seed);
    let old = random_tree(&mut rng, APP, "1.0.0", 6);
    let new = next_version(&mut rng, APP, "1.1.0", &old);
    let package = pack(APP, "1.1.0", &new);
    (old, new, package)
}

// ---- building

#[test]
fn any_version_is_built_from_any_other() {
    for seed in 1..=3 {
        let mut rng = Rng(seed);
        let first = random_tree(&mut rng, APP, "1.0.0", 5);
        let second = next_version(&mut rng, APP, "1.1.0", &first);
        let third = next_version(&mut rng, APP, "1.2.0", &second);
        let unrelated = random_tree(&mut rng, APP, "0.9.0", 3);
        let versions = [("1.0.0", first), ("1.1.0", second), ("1.2.0", third), ("0.9.0", unrelated)];
        let packages = versions.map(|(version, tree)| (pack(APP, version, &tree), tree));

        for (from, (_, old)) in packages.iter().enumerate() {
            for (to, (package, new)) in packages.iter().enumerate() {
                let case = format!("seed {seed}, version {from} to {to}");
                let app = installed(old);
                let runs = update(&app, package, false);
                app.assert_ready(APP, new);
                assert!(app.read() == placed(APP, old, false), "{case}: the installed app changed");

                if from == to {
                    // everything is in the installed app
                    assert_eq!(
                        needs_of(&runs),
                        [(package.asset.ChunkIndexOffset, package.asset.ChunkIndexLength)],
                        "{case}"
                    );
                } else {
                    assert_eq!(runs.len(), 3, "{case}: the index, the data, ready");
                    assert!(downloaded(&runs) < package.asset.Size, "{case}");
                }
                assert_eq!(runs.last().unwrap().progress.last(), Some(&100), "{case}");

                // the whole package gives the same tree with the same list
                let other = installed(old);
                let whole = update(&other, package, true);
                assert_eq!(whole.len(), 2, "{case}: the package, ready");
                other.assert_ready(APP, new);
                let list = |runs: &[Run]| fs::read(runs[0].dir().join("files.txt")).unwrap();
                assert!(list(&runs) == list(&whole), "{case}: the lists differ");
            }
        }
    }
}

/// A file with `len` bytes that do not deflate.
fn noise(rng: &mut Rng, len: usize) -> Item {
    Item::File((0..len).map(|_| rng.next() as u8).collect())
}

/// The path in a package of a file of the app, which an AppImage does not have.
fn app_file(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("Contents/Resources/{name}")
    } else {
        name.to_owned()
    }
}

#[test]
fn only_what_the_installed_app_does_not_have_is_downloaded() {
    let mut rng = Rng(11);
    let mut old = random_tree(&mut rng, APP, "1.0.0", 0);
    let (big, moved) = if cfg!(target_os = "linux") {
        (old.keys().next().unwrap().clone(), None)
    } else {
        (app_file("big.bin"), Some(app_file("moved.bin")))
    };
    old.insert(big.clone(), noise(&mut rng, 400_000));
    let mut new = old.clone();
    let Some(Item::File(content)) = new.get_mut(&big) else { unreachable!() };
    content[200_000] ^= 1;
    if let Some(moved) = &moved {
        // content that the app has in another file, and new content that the package has twice
        new.insert(moved.clone(), old[&big].clone());
        new.insert(app_file("new 1.bin"), noise(&mut Rng(12), 100_000));
        new.insert(app_file("new 2.bin"), noise(&mut Rng(12), 100_000));
    }
    let package = pack(APP, "1.0.1", &new);

    let app = installed(&old);
    let runs = update(&app, &package, false);
    app.assert_ready(APP, &new);
    let chunks = downloaded(&runs) - package.asset.ChunkIndexLength;
    let expected = if moved.is_some() {
        100_000
    } else {
        0
    };
    assert!(
        chunks >= expected && chunks <= expected + 2 * CDC.max as u64,
        "{chunks} bytes of chunks were downloaded"
    );
}

/// The .NET library may have begun to download the whole package before the update was built from ranges.
#[test]
fn a_package_that_was_not_downloaded_completely_is_deleted_when_the_update_is_ready() {
    let (old, new, package) = two_versions(20);
    let app = installed(&old);
    let run = stage(&app, &package.asset, true);
    fs::write(run.dir().join("package.nupkg.partial"), &package.bytes[..1000]).unwrap();
    update(&app, &package, false);
    app.assert_ready(APP, &new);
}

#[test]
fn files_that_cannot_be_read_are_just_not_used() {
    let (old, new, package) = two_versions(21);
    let with_the_app = downloaded(&update(&installed(&old), &package, false));

    let app = installed(&old);
    download(&stage(&app, &package.asset, false), &package.bytes);
    // the files of the app are not where they are looked for
    let files = store::app_path(&app.root);
    let hidden = files.with_extension("hidden");
    fs::rename(&files, &hidden).unwrap();
    let run = stage(&app, &package.asset, false);
    fs::rename(&hidden, &files).unwrap();
    assert_eq!(run.code, NEEDS_MORE, "{run:?}");
    assert!(downloaded(std::slice::from_ref(&run)) > with_the_app);

    download(&run, &package.bytes);
    assert_eq!(stage(&app, &package.asset, false).code, READY);
    app.assert_ready(APP, &new);
}

/// The packages that vpk made, with chunks as its zip writer deflates them.
#[test]
fn the_package_of_vpk_for_this_os_is_built() {
    const ID: &str = "ChunkTestApp";
    let os = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let bytes = fs::read(find_fixtures().join("chunk-index").join(format!("{ID}-1.0.0-{os}-full.nupkg"))).unwrap();
    let pointer = {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let index = zip.by_name("package/velopack/chunks.idx").unwrap();
        (index.data_start().unwrap(), index.size())
    };
    let asset = VelopackAsset {
        ChunkIndexOffset: pointer.0,
        ChunkIndexLength: pointer.1,
        ChunkIndexSHA256: to_hex(&Sha256::digest(range_of(&bytes, pointer))),
        ..asset_of(ID, "1.0.0", &bytes)
    };
    let package = Package { bytes, asset };
    let other_app = random_tree(&mut Rng(31), ID, "0.1.0", 2);

    let app = installed_as(ID, &other_app);
    update_by(&package, |asset| stage_as(&app, ID, asset, true, false));
    let (record, dir) = app.only_update(RecordState::Ready);
    files::verify(&dir, &record.FilesSHA256).unwrap();
    let whole = read_tree(&dir, &LISTED);
    assert!(!whole.is_empty());

    // from an app that has nothing of it: every chunk is downloaded
    let app = installed_as(ID, &other_app);
    let runs = update_by(&package, |asset| stage_as(&app, ID, asset, false, false));
    let (record, dir) = app.only_update(RecordState::Ready);
    files::verify(&dir, &record.FilesSHA256).unwrap();
    assert!(read_tree(&dir, &LISTED) == whole);
    assert_eq!(runs.len(), 3);

    // from the same version: nothing but the index is downloaded
    let installed_place = |path: &String| match path.split_once('/') {
        Some(("updater", _)) => place(ID, "Squirrel.exe", false),
        Some(("stubs", name)) => place(ID, &name.replace(".exe", "_ExecutionStub.exe"), false),
        Some((_, path)) => place(ID, path, false),
        None => place(ID, "", false),
    };
    let app = installed_as(ID, &Tree::new());
    write_tree(
        app.root.parent().unwrap(),
        &whole.iter().map(|(path, item)| (installed_place(path), item.clone())).collect(),
    );
    let runs = update_by(&package, |asset| stage_as(&app, ID, asset, false, false));
    assert_eq!(needs_of(&runs), [pointer]);
    assert!(read_tree(&app.only_update(RecordState::Ready).1, &LISTED) == whole);
}

#[test]
fn a_package_without_an_index_is_built_from_the_whole_package() {
    let (old, new, _) = two_versions(41);
    let package = pack_with(APP, "1.1.0", &new, |index| index.clear());
    let app = installed(&old);
    let run = stage(&app, &package.asset, false);
    assert_eq!(run.code, INVALID, "{run:?}");
    assert!(app.records().is_empty() && app.directories().is_empty());
    update(&app, &package, true);
    app.assert_ready(APP, &new);
}

#[test]
fn an_asset_with_only_the_older_checksum_is_built_and_found_again() {
    let (old, new, mut package) = two_versions(42);
    package.asset.SHA256 = String::new();
    package.asset.SHA1 = "0".repeat(40);
    let app = installed(&old);
    let run = stage(&app, &package.asset, true);
    download(&run, &package.bytes);
    assert_eq!(stage(&app, &package.asset, true).code, INVALID, "a package with another checksum");

    package.asset.SHA1 = sha1_smol::Sha1::from(&package.bytes).digest().to_string();
    update(&app, &package, true);
    app.assert_ready(APP, &new);
    assert_eq!(stage(&app, &package.asset, true).code, READY);
    assert_eq!(app.records().len(), 1);

    package.asset.SHA1 = String::new();
    let run = stage(&app, &package.asset, true);
    assert_eq!(run.code, INVALID, "an asset without a checksum is refused");
    app.assert_ready(APP, &new);
}

/// Builds the update to the package `bytes` as the `apply` command of an old library and Setup do: from a package
/// that the caller has itself.
fn stage_bundle(app: &Installed, bytes: &[u8]) -> anyhow::Result<(String, Record, PathBuf)> {
    let package = app.tmp.path().join("has.nupkg");
    fs::write(&package, bytes).unwrap();
    let mut bundle = velopack::bundle::load_bundle_from_file(&package).unwrap();
    let manifest = bundle.read_manifest().unwrap();
    commands::stage_bundle(&app.store, &app.root, &manifest, &bundle, false, &|_| {})
}

#[test]
fn a_package_that_the_caller_has_is_built_in_one_run() {
    let (old, new, package) = two_versions(43);
    let app = installed(&old);
    // a download that was begun gives way to it
    assert_eq!(stage(&app, &pack(APP, "1.2.0", &new).asset, true).code, NEEDS_MORE);

    let (id, record, dir) = stage_bundle(&app, &package.bytes).unwrap();
    let (stored, located) = app.only_update(RecordState::Downloading);
    assert_eq!((located, app.records()[0].0.clone()), (dir.clone(), id));
    assert_eq!((stored.AppId.as_str(), stored.Asset.Version.as_str()), (APP, "1.1.0"));
    assert!(store::find_pending(&app.store, &app.root).is_none(), "nobody else applies it");
    assert!(
        read_tree(&dir, &LISTED) == placed(APP, &new, true),
        "the tree is not the one of the package"
    );
    files::verify(&dir, &record.FilesSHA256).unwrap();
    assert_eq!(record.BaseStamp, store::base_stamp(&app.root));
    for entry in fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(name == "files.txt" || LISTED.iter().any(|part| name == *part), "{name:?} is left");
    }
}

#[test]
fn a_package_that_the_caller_has_and_that_cannot_be_used_leaves_nothing() {
    let (old, _, _) = two_versions(44);
    let app = installed(&old);
    let mut zip = Zip::default();
    let manifest = manifest_of(APP, "1.1.0");
    zip.add(&format!("{APP}.nuspec"), 0, manifest.as_bytes(), manifest.as_bytes());
    zip.add("lib/app/../../../outside.txt", 0, b"outside", b"outside");

    let error = stage_bundle(&app, &zip.finish()).unwrap_err();
    assert!(error.is::<Invalid>(), "{error:#}");
    assert!(app.records().is_empty() && app.directories().is_empty());
}

// ---- finding and replacing updates

#[test]
fn an_update_that_is_ready_is_found_again() {
    let (old, new, package) = two_versions(51);
    let app = installed(&old);
    let runs = update(&app, &package, false);
    let before = fs::read(store::record_path(&app.store, &app.records()[0].0)).unwrap();

    for whole in [false, true] {
        let run = stage(&app, &package.asset, whole);
        assert_eq!(run.code, READY);
        assert_eq!(run.area, runs[0].area);
        assert!(run.needs.is_empty() && !run.need_package);
    }
    app.assert_ready(APP, &new);
    assert_eq!(fs::read(store::record_path(&app.store, &app.records()[0].0)).unwrap(), before);
}

/// The manifest of the installed app, which tells what an update was made for.
fn installed_manifest(app: &Installed) -> PathBuf {
    store::manifest_path(&store::app_path(&app.root))
}

#[test]
fn an_update_that_was_made_for_another_app_is_made_again() {
    let (old, _, package) = two_versions(52);
    let app = installed(&old);
    let made_before = update(&app, &package, false);
    // Setup, or another user, replaced the app
    let mut replaced = File::options().append(true).open(installed_manifest(&app)).unwrap();
    replaced.write_all(b" ").unwrap();
    drop(replaced);
    assert!(store::find_pending(&app.store, &app.root).is_none());

    let run = stage(&app, &package.asset, false);
    assert_eq!(run.code, NEEDS_MORE);
    assert_ne!(run.area, made_before[0].area);
    assert_eq!(app.records().len(), 2, "the earlier one stays until this one is ready");
    update(&app, &package, false);
    assert_eq!(app.only_update(RecordState::Ready).1, run.dir());
    assert!(!made_before[0].dir().exists());
}

/// #1167: what is ready stays ready while something newer is downloaded, however that ends.
#[test]
fn a_new_download_ends_an_unfinished_one_and_a_ready_update_only_when_it_is_ready() {
    let mut rng = Rng(53);
    let old = random_tree(&mut rng, APP, "1.0.0", 3);
    let versions = ["1.1.0", "1.2.0", "1.3.0"].map(|version| (version, next_version(&mut rng, APP, version, &old)));
    let [first, second, third] = [0, 1, 2].map(|number| pack(APP, versions[number].0, &versions[number].1));
    let app = installed(&old);

    let ready = update(&app, &first, false);
    let unfinished = stage(&app, &second.asset, false);
    download(&unfinished, &second.bytes);
    assert_eq!(app.records().len(), 2);
    assert!(store::find_pending(&app.store, &app.root).is_some());

    let newest = stage(&app, &third.asset, false);
    assert!(
        !unfinished.dir().exists(),
        "a download that nobody continues is given up for the next one"
    );
    assert_eq!(app.records().len(), 2);
    assert_eq!(app.directories().len(), 2);
    assert_eq!(store::find_pending(&app.store, &app.root).unwrap().1.Asset.Version, "1.1.0");
    files::verify(ready[0].dir(), &store::find_pending(&app.store, &app.root).unwrap().1.FilesSHA256).unwrap();

    download(&newest, &third.bytes);
    update(&app, &third, false);
    app.assert_ready(APP, &versions[2].1);
    assert!(!ready[0].dir().exists());
}

#[test]
fn every_run_renews_the_time_of_an_unfinished_download() {
    let (old, _, package) = two_versions(54);
    let app = installed(&old);
    let run = stage(&app, &package.asset, false);
    let record = store::record_path(&app.store, &app.records()[0].0);
    let long_ago = SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
    File::options().write(true).open(&record).unwrap().set_modified(long_ago).unwrap();

    assert_eq!(stage(&app, &package.asset, false).area, run.area);
    let age = fs::metadata(&record).unwrap().modified().unwrap().elapsed().unwrap();
    assert!(age < Duration::from_secs(60), "{age:?}");
    // so a sweep does not take it for abandoned
    sweep::sweep(
        &app.store,
        Some(&app.root),
        false,
        SystemTime::now() + Duration::from_secs(20 * 24 * 60 * 60),
    );
    assert!(run.dir().exists());
}

/// A process that is elevated or runs as root works only where the user cannot write, whatever a record says.
#[test]
fn an_elevated_run_uses_nothing_that_is_in_the_store() {
    let (old, new, package) = two_versions(55);
    for ready in [false, true] {
        let app = installed(&old);
        let run = if ready {
            update(&app, &package, false).remove(0)
        } else {
            stage(&app, &package.asset, false)
        };
        // as if this user could not write at the home of the app
        let in_store = dir::areas(&app.store).join(run.dir().file_name().unwrap());
        fs::create_dir_all(dir::areas(&app.store)).unwrap();
        fs::rename(run.dir(), &in_store).unwrap();
        fs::write(in_store.join("planted.txt"), "by the user").unwrap();
        let unelevated = stage(&app, &package.asset, false);
        assert_eq!(unelevated.dir(), in_store);
        assert_eq!(unelevated.code == READY, ready);

        let elevated = stage_as(&app, APP, &package.asset, false, true);
        assert_eq!(elevated.code, NEEDS_MORE, "{elevated:?}");
        assert_eq!(elevated.dir().parent(), dir::home(&app.root).as_deref());
        assert!(!in_store.exists());
        assert_eq!(fs::read_dir(dir::areas(&app.store)).unwrap().count(), 0);
        app.only_update(RecordState::Downloading);

        update_by(&package, |asset| stage_as(&app, APP, asset, false, true));
        app.assert_ready(APP, &new);
    }
}

/// The record, the home of the directory and the sweep all take the root with its links resolved.
#[cfg(unix)]
#[test]
fn an_app_that_was_started_through_a_link_has_its_update_beside_the_app() {
    let (old, new, package) = two_versions(56);
    let app = installed(&old);
    let link = app.tmp.path().join("desktop").join("App link");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&app.root, &link).unwrap();
    let through_link = Installed {
        tmp: tempdir().unwrap(),
        store: app.store.clone(),
        root: link.clone(),
    };

    update(&through_link, &package, false);
    app.assert_ready(APP, &new);
    assert_eq!(fs::read_dir(link.parent().unwrap()).unwrap().count(), 1);

    // the app is replaced, so the update is not for it any more: a sweep that is given the link finds all of it
    fs::write(installed_manifest(&app), "another app").unwrap();
    commands::sweep(&app.store, Some(&link)).unwrap();
    assert!(app.records().is_empty() && app.directories().is_empty());
}

// ---- kills

#[test]
fn a_killed_run_is_continued_by_the_next_one() {
    let (old, new, package) = two_versions(61);
    let expected_needs = needs_of(&update(&installed(&old), &package, false));
    let earlier = pack(APP, "1.0.5", &next_version(&mut Rng(60), APP, "1.0.5", &old));
    let cases = [
        ("record-written", false),
        ("directory-created", false),
        ("file-staged", false),
        ("before-ready", false),
        ("record-ready", false),
        ("directory-created", true),
        ("before-ready", true),
        ("record-ready", true),
    ];
    for (kill_point, whole) in cases {
        let case = format!("{kill_point}, whole: {whole}");
        let app = installed(&old);
        // an update that is ready stays so until the next one is
        update(&app, &earlier, false);
        let mut runs = Vec::new();
        loop {
            let run = stage_binary(&app, &package.asset, whole, kill_point);
            if run.code == shared::failpoint::EXIT_CODE {
                break;
            }
            assert_eq!(run.code, NEEDS_MORE, "{case}: {run:?}");
            download(&run, &package.bytes);
            runs.push(run);
        }
        let states: Vec<(String, RecordState)> = app
            .records()
            .into_iter()
            .map(|(_, record)| (record.Asset.Version, record.State))
            .collect();
        let state = if kill_point == "record-ready" {
            RecordState::Ready
        } else {
            RecordState::Downloading
        };
        assert_eq!(states.len(), 2, "{case}: {states:?}");
        assert!(states.contains(&("1.0.5".to_owned(), RecordState::Ready)), "{case}: {states:?}");
        assert!(states.contains(&("1.1.0".to_owned(), state)), "{case}: {states:?}");
        assert_eq!(app.directories().len(), 1 + usize::from(kill_point != "record-written"), "{case}");

        let after = update_by(&package, |asset| stage_binary(&app, asset, whole, ""));
        app.assert_ready(APP, &new);
        if kill_point == "record-ready" {
            assert_eq!(after.len(), 1, "{case}: the update was ready");
        }
        // nothing that was there is downloaded again
        let packages = runs.iter().chain(&after).filter(|run| run.need_package).count();
        assert_eq!(packages, usize::from(whole), "{case}");
        runs.extend(after);
        assert_eq!(
            needs_of(&runs),
            if whole {
                Vec::new()
            } else {
                expected_needs.clone()
            },
            "{case}"
        );
    }
}

#[test]
fn a_download_that_was_killed_while_it_appended_goes_on_from_its_last_whole_record() {
    let mut rng = Rng(62);
    let mut old = random_tree(&mut rng, APP, "1.0.0", 0);
    let big = if cfg!(target_os = "linux") {
        old.keys().next().unwrap().clone()
    } else {
        app_file("big.bin")
    };
    old.insert(big.clone(), noise(&mut rng, 600_000));
    let mut new = old.clone();
    let Some(Item::File(content)) = new.get_mut(&big) else { unreachable!() };
    // two changes that are too far from each other for one request
    content[100_000] ^= 1;
    content[500_000] ^= 1;
    let package = pack(APP, "1.0.1", &new);

    let app = installed(&old);
    download(&stage(&app, &package.asset, false), &package.bytes);
    let run = stage(&app, &package.asset, false);
    let [first, second] = run.needs[..] else {
        panic!("not two requests: {run:?}")
    };
    let ranges = run.dir().join("ranges.bin");
    append(run.dir(), &range_record(first.0, range_of(&package.bytes, first)));
    let whole_records = fs::metadata(&ranges).unwrap().len();
    let torn = range_record(second.0, range_of(&package.bytes, second));
    append(run.dir(), &torn[..torn.len() / 2]);

    let next = stage(&app, &package.asset, false);
    assert_eq!(next.needs, [second], "only what is not there whole is asked for again");
    assert_eq!(fs::metadata(&ranges).unwrap().len(), whole_records, "the torn record is cut off");
    download(&next, &package.bytes);
    assert_eq!(stage(&app, &package.asset, false).code, READY);
    app.assert_ready(APP, &new);
}

// ---- what is wrong never becomes ready

/// The package installs from a whole download when its index, or what the feed says of it, cannot be used.
#[test]
fn an_index_that_cannot_be_used_ends_the_download_by_ranges() {
    type Change = fn(&mut Vec<u8>);
    let unusable: [(&str, Change); 6] = [
        ("a later format", |index| index[4] = 2),
        ("another way to cut chunks", |index| index[7] = 2),
        ("chunks that are too small", |index| index[12..16].copy_from_slice(&1024u32.to_le_bytes())),
        ("truncated", |index| index.truncate(index.len() - 1)),
        ("a path that leaves the tree", |index| index[48..51].copy_from_slice(b"../")),
        ("the content of the last file is not what its chunks are", |index| {
            let number = |at: usize| u32::from_le_bytes(index[at..at + 4].try_into().unwrap()) as usize;
            let last_file = 48 + number(32) + (number(24) - 1) * 64;
            index[last_file + 32] ^= 1;
        }),
    ];
    let (old, new, good) = two_versions(71);
    let mut cases: Vec<(&str, Package, Vec<u8>)> = Vec::new();
    for (name, change) in unusable {
        let package = pack_with(APP, "1.1.0", &new, change);
        let served = package.bytes.clone();
        cases.push((name, package, served));
    }
    // what the feed says, and what a server sends, is not the index of the package
    let mut other_checksum = pack(APP, "1.1.0", &new);
    other_checksum.asset.ChunkIndexSHA256 = to_hex(&[7; 32]);
    cases.push(("another checksum in the feed", other_checksum, good.bytes.clone()));
    let mut damaged = good.bytes.clone();
    damaged[good.asset.ChunkIndexOffset as usize + 100] ^= 1;
    cases.push(("damaged on the way", pack(APP, "1.1.0", &new), damaged));
    for (offset, length) in [(u64::MAX, 100), (good.asset.Size - 50, 100), (100, 0), (0, 65 * 1024 * 1024)] {
        let mut wrong_place = pack(APP, "1.1.0", &new);
        (wrong_place.asset.ChunkIndexOffset, wrong_place.asset.ChunkIndexLength) = (offset, length);
        cases.push(("an index that is not in the package", wrong_place, good.bytes.clone()));
    }

    for (name, package, served) in cases {
        let app = installed(&old);
        let mut run = stage(&app, &package.asset, false);
        for _ in 0..2 {
            if run.code == NEEDS_MORE {
                download(&run, &served);
                run = stage(&app, &package.asset, false);
            }
        }
        assert_eq!(run.code, INVALID, "{name}: {run:?}");
        assert!(
            app.records().is_empty() && app.directories().is_empty(),
            "{name}: the directory is deleted"
        );

        update(&app, &package, true);
        app.assert_ready(APP, &new);
    }
}

#[test]
fn chunks_that_arrive_damaged_are_asked_for_again() {
    let mut rng = Rng(72);
    let old = random_tree(&mut rng, APP, "1.0.0", 0);
    let mut new = old.clone();
    // content of many chunks that the app does not have
    let big = if cfg!(target_os = "linux") {
        old.keys().next().unwrap().clone()
    } else {
        app_file("big.bin")
    };
    new.insert(big, noise(&mut rng, 400_000));
    let package = pack(APP, "1.0.1", &new);
    let app = installed(&old);
    download(&stage(&app, &package.asset, false), &package.bytes);
    let run = stage(&app, &package.asset, false);
    let [hit] = run.needs[..] else { panic!("not one request: {run:?}") };
    // the second half of the request is lost
    let (middle, end) = (hit.0 + hit.1 / 2, hit.0 + hit.1);
    let mut damaged = package.bytes.clone();
    damaged[middle as usize..end as usize].fill(0);
    download(&run, &damaged);

    let next = stage(&app, &package.asset, false);
    assert_eq!(next.code, NEEDS_MORE);
    let [(offset, length)] = next.needs[..] else {
        panic!("not one request: {next:?}")
    };
    assert!(
        offset <= middle && offset + CDC.max as u64 > middle && offset + length == end,
        "every chunk that was hit and no other: {next:?}"
    );
    // a copy that is damaged too changes nothing, and of several copies the right one counts
    download(&next, &damaged);
    assert_eq!(stage(&app, &package.asset, false).needs, next.needs);
    download(&next, &package.bytes);
    assert_eq!(stage(&app, &package.asset, false).code, READY);
    app.assert_ready(APP, &new);
}

#[test]
fn a_package_that_is_not_the_one_of_the_feed_is_refused() {
    let (old, new, package) = two_versions(73);
    type Change = fn(&mut Vec<u8>);
    let changes: [(&str, Change); 3] = [
        ("one other byte", |package| package[1000] ^= 1),
        ("one more byte", |package| package.push(0)),
        ("the same bytes in another order", |package| package.reverse()),
    ];
    for (name, change) in changes {
        let app = installed(&old);
        let run = stage(&app, &package.asset, true);
        assert!(run.need_package && run.code == NEEDS_MORE, "{run:?}");
        // a download that is not complete yet
        fs::write(run.dir().join("package.nupkg"), &package.bytes[..package.bytes.len() - 1]).unwrap();
        assert!(stage(&app, &package.asset, true).need_package);

        let mut served = package.bytes.clone();
        change(&mut served);
        download(&run, &served);
        let refused = stage(&app, &package.asset, true);
        assert_eq!(refused.code, INVALID, "{name}: {refused:?}");
        assert!(app.records().is_empty() && app.directories().is_empty(), "{name}");

        update(&app, &package, true);
        app.assert_ready(APP, &new);
    }
}

#[test]
fn a_package_that_cannot_be_an_app_is_refused() {
    let manifest = manifest_of(APP, "1.1.0");
    let (old, new, _) = two_versions(74);
    let good = pack_with(APP, "1.1.0", &new, |index| index.clear()).bytes;
    let outside = "lib/app/../../../outside.txt";
    let mut leaves = Zip::default();
    let mut no_app = Zip::default();
    for zip in [&mut leaves, &mut no_app] {
        zip.add(&format!("{APP}.nuspec"), 0, manifest.as_bytes(), manifest.as_bytes());
    }
    leaves.add(outside, 0, b"outside", b"outside");
    no_app.add("lib/app/readme.txt", 0, b"no app", b"no app");
    let cases = [
        ("an entry that leaves the tree", leaves.finish()),
        ("no app in it", no_app.finish()),
        ("not a zip", b"not a zip".repeat(100)),
        ("half a zip", good[..good.len() / 2].to_vec()),
    ];
    for (name, bytes) in cases {
        let package = Package {
            asset: asset_of(APP, "1.1.0", &bytes),
            bytes,
        };
        let app = installed(&old);
        download(&stage(&app, &package.asset, true), &package.bytes);
        let run = stage(&app, &package.asset, true);
        assert_eq!(run.code, INVALID, "{name}: {run:?}");
        assert!(app.records().is_empty() && app.directories().is_empty(), "{name}");
        for folder in [app.tmp.path(), app.root.parent().unwrap(), &app.root] {
            assert!(!folder.join("outside.txt").exists(), "{name}");
        }
    }
}

/// A package without a chunk index that has `tree` as its app and the `extra` entries after it.
fn package_with(tree: &Tree, extra: &[(&str, &str)]) -> Package {
    let mut zip = Zip::default();
    let manifest = manifest_of(APP, "1.1.0");
    zip.add(&format!("{APP}.nuspec"), 0, manifest.as_bytes(), manifest.as_bytes());
    for (path, item) in tree {
        match item {
            Item::File(content) => zip.add(&format!("lib/app/{path}"), 0, content, content),
            Item::Link(target) => zip.add(&format!("lib/app/{path}.__symlink"), 0, target.as_bytes(), target.as_bytes()),
        };
    }
    for (name, content) in extra {
        zip.add(name, 0, content.as_bytes(), content.as_bytes());
    }
    let bytes = zip.finish();
    Package {
        asset: asset_of(APP, "1.1.0", &bytes),
        bytes,
    }
}

/// Runs `stage` and downloads what it asks for until it asks for nothing more. Returns the last run.
#[cfg(not(target_os = "linux"))]
fn stage_to_the_end(app: &Installed, package: &Package, whole: bool) -> Run {
    let mut run = stage(app, &package.asset, whole);
    for _ in 0..4 {
        if run.code == NEEDS_MORE {
            download(&run, &package.bytes);
            run = stage(app, &package.asset, whole);
        }
    }
    run
}

/// The app of a package is in one folder below `lib`. Nothing else of the package becomes a file of the app.
#[test]
fn only_the_folder_of_the_app_is_installed() {
    let (old, new, _) = two_versions(76);
    let extra = [
        ("xlib/app/one.txt", "one"),
        ("package/lib/app/two.txt", "two"),
        ("lib/other/three.txt", "three"),
        ("lib/four.txt", "four"),
    ];
    let app = installed(&old);
    update(&app, &package_with(&new, &extra), true);
    app.assert_ready(APP, &new);
}

/// A link of a package leads to a place in the app, and nothing is created through a link: whichever way the package
/// comes, and whatever the disk makes of two names that differ by case.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_package_with_a_link_that_leaves_the_app_is_refused() {
    let (old, new, _) = two_versions(77);
    let elsewhere = tempdir().unwrap();
    let outside = elsewhere.path().to_str().unwrap();
    let link = |path: &str, target: &str| (app_file(path), Item::Link(target.to_owned()));
    let mut cases = vec![
        ("an absolute target", vec![link("out", outside)]),
        ("a target above the app", vec![link("out", &format!("{}outside", "../".repeat(8)))]),
        ("a target that goes up after a name", vec![link("up", "data/../../../..")]),
        ("a target on another machine", vec![link("out", "//localhost/share")]),
        ("a link below a link", vec![link("d", "nothing here"), link("d/planted", "x")]),
    ];
    if cfg!(windows) {
        cases.push(("a target on a drive", vec![link("out", "C:/outside")]));
        cases.push(("a target on a share", vec![link("out", "\\\\localhost\\share\\x")]));
    }
    for (name, links) in cases {
        let mut tree = new.clone();
        tree.extend(links);
        let package = pack(APP, "1.1.0", &tree);
        for whole in [true, false] {
            let app = installed(&old);
            let run = stage_to_the_end(&app, &package, whole);
            assert_eq!(run.code, INVALID, "{name}, whole {whole}: {run:?}");
            assert!(app.records().is_empty() && app.directories().is_empty(), "{name}");
            assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0, "{name}");
        }
    }

    // a link in the place of a file
    let app = installed(&old);
    let empty = format!("lib/app/{}.__symlink", app_file("empty.txt"));
    let run = stage_to_the_end(&app, &package_with(&new, &[(&empty, "data")]), true);
    assert_eq!(run.code, INVALID, "{run:?}");
}

/// What a run finds in the tree can be what an earlier run left of another index. A file is not written through a
/// link, and a link in the place of a file is replaced by the file.
#[cfg(target_os = "macos")]
#[test]
fn a_file_is_not_written_through_a_link_that_is_in_the_tree() {
    let mut rng = Rng(78);
    let old = random_tree(&mut rng, APP, "1.0.0", 3);
    let mut new = next_version(&mut rng, APP, "1.1.0", &old);
    new.insert(app_file("sub/new.bin"), noise(&mut rng, 10_000));
    let package = pack(APP, "1.1.0", &new);
    let elsewhere = tempdir().unwrap();

    let app = installed(&old);
    let folder = stage(&app, &package.asset, false).dir().join(place(APP, &app_file("sub"), true));
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), &folder).unwrap();
    let run = stage_to_the_end(&app, &package, false);
    assert_eq!(run.code, INVALID, "{run:?}");
    assert!(app.records().is_empty() && app.directories().is_empty());
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    let app = installed(&old);
    let file = stage(&app, &package.asset, false).dir().join(place(APP, &app_file("sub/new.bin"), true));
    let other = elsewhere.path().join("other.bin");
    fs::write(&other, "elsewhere").unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    update(&app, &package, false);
    app.assert_ready(APP, &new);
    assert_eq!(fs::read(&other).unwrap(), b"elsewhere");
}

/// Windows: a name that the system does not keep as it is written is refused in a whole package as it is in a chunk
/// index.
#[cfg(windows)]
#[test]
fn a_package_with_a_name_that_windows_does_not_keep_is_refused() {
    let (old, new, _) = two_versions(79);
    for name in ["COM1", "sub/nul.txt", "a.", "a /b", "a:b", "a\\..\\b", "CON_ExecutionStub.exe"] {
        let app = installed(&old);
        let run = stage_to_the_end(&app, &package_with(&new, &[(&format!("lib/app/{name}"), "content")]), true);
        assert_eq!(run.code, INVALID, "{name}: {run:?}");
        assert!(app.records().is_empty() && app.directories().is_empty(), "{name}");
    }
}

/// An installed app is found by its manifest, and folders are named after the id in it.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_package_whose_manifest_cannot_be_used_is_refused() {
    let (old, mut new, _) = two_versions(80);
    for id in ["../x", "..", "a/b"] {
        new.insert(app_file("sq.version"), Item::File(manifest_of(id, "1.1.0").into_bytes()));
        let package = pack(APP, "1.1.0", &new);
        for whole in [true, false] {
            let app = installed(&old);
            let run = stage_to_the_end(&app, &package, whole);
            assert_eq!(run.code, INVALID, "{id}, whole {whole}: {run:?}");
            assert!(app.records().is_empty() && app.directories().is_empty(), "{id}");
        }
    }
}

/// The list of a tree that was built from ranges has the checksums of the index. What changes a file after it was
/// built is therefore found when the update is applied. The tree of an AppImage is one file, which the last run builds.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_file_that_changes_between_two_runs_does_not_pass_the_check_of_apply() {
    let (old, _, package) = two_versions(75);
    let app = installed(&old);
    download(&stage(&app, &package.asset, false), &package.bytes);
    let run = stage(&app, &package.asset, false);
    let built = read_tree(run.dir(), &LISTED);
    let (path, _) = built
        .iter()
        .find(|(_, item)| matches!(item, Item::File(content) if !content.is_empty()))
        .unwrap();
    let mut changed = fs::read(run.dir().join(path)).unwrap();
    changed[0] ^= 1;
    fs::write(run.dir().join(path), changed).unwrap();

    download(&run, &package.bytes);
    assert_eq!(stage(&app, &package.asset, false).code, READY);
    let (record, dir) = app.only_update(RecordState::Ready);
    let error = files::verify(&dir, &record.FilesSHA256).unwrap_err().to_string();
    assert!(error.contains("is not what the file list says"), "{error}");
}

#[test]
fn a_tree_or_a_list_that_changes_after_the_update_is_ready_does_not_pass_the_check_of_apply() {
    let (old, _, package) = two_versions(76);
    for whole in [false, true] {
        type Change = fn(&Path);
        let changes: [Change; 3] = [
            |dir| fs::write(dir.join("current").join(app_file("added.dll")), "added").unwrap(),
            |dir| {
                let list = fs::read_to_string(dir.join("files.txt")).unwrap();
                fs::write(dir.join("files.txt"), list.replacen("file\t", "file\t0", 1)).unwrap()
            },
            |dir| {
                let tree = read_tree(dir, &LISTED);
                let (path, _) = tree
                    .iter()
                    .find(|(_, item)| matches!(item, Item::File(content) if !content.is_empty()))
                    .unwrap();
                let mut changed = fs::read(dir.join(path)).unwrap();
                *changed.last_mut().unwrap() ^= 1;
                fs::write(dir.join(path), changed).unwrap()
            },
        ];
        for (number, change) in changes.into_iter().enumerate() {
            if number == 0 && cfg!(target_os = "linux") {
                // the tree of an AppImage is one file
                continue;
            }
            let app = installed(&old);
            update(&app, &package, whole);
            let (record, dir) = app.only_update(RecordState::Ready);
            files::verify(&dir, &record.FilesSHA256).unwrap();
            change(&dir);
            assert!(files::verify(&dir, &record.FilesSHA256).is_err(), "change {number}, whole: {whole}");
        }
    }
}

// ---- the command

#[test]
fn the_command_tells_the_library_what_to_do_next() {
    let (old, new, package) = two_versions(81);
    let app = installed(&old);
    let runs = update_by(&package, |asset| stage_binary(&app, asset, false, ""));
    app.assert_ready(APP, &new);
    assert_eq!(runs.iter().map(|run| run.code).collect::<Vec<_>>(), [3, 3, 0]);
    assert!(runs.iter().all(|run| run.area == runs[0].area));
    assert_eq!(runs[0].needs, [(package.asset.ChunkIndexOffset, package.asset.ChunkIndexLength)]);
    let progress: Vec<i16> = runs.iter().flat_map(|run| run.progress.clone()).collect();
    assert!(
        progress.windows(2).all(|pair| pair[0] <= pair[1]) && progress.last() == Some(&100),
        "{progress:?}"
    );

    let app = installed(&old);
    let runs = update_by(&package, |asset| stage_binary(&app, asset, true, ""));
    app.assert_ready(APP, &new);
    assert_eq!(
        runs.iter().map(|run| (run.code, run.need_package)).collect::<Vec<_>>(),
        [(3, true), (0, false)]
    );
}

#[test]
fn the_command_tells_what_went_wrong_by_its_exit_code() {
    let (old, _, mut package) = two_versions(82);
    let app = installed(&old);
    let parent = std::process::id().to_string();

    // the first line is there whatever is wrong, so the library knows that the updater has the command
    let run = run_command(stage_command(&app, &[]), "");
    assert_eq!(run.code, 1, "no parent: {run:?}");
    assert!(run.error.contains("--parentPid"), "{run:?}");
    let run = run_command(stage_command(&app, &["--parentPid", &parent]), "not an asset");
    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.error.contains("The asset on the standard input cannot be read"), "{run:?}");
    assert!(!app.store.join("updates").exists());

    package.asset.ChunkIndexLength = 0;
    let run = stage_binary(&app, &package.asset, false, "");
    assert_eq!(run.code, INVALID, "{run:?}");
    assert!(run.error.contains("chunk index"), "{run:?}");

    // a disk operation that fails
    let app = installed(&old);
    fs::write(&app.store, "a file where the store should be").unwrap();
    let run = stage_binary(&app, &package.asset, true, "");
    assert_eq!(run.code, 4, "{run:?}");
    assert!(!run.error.is_empty() && !run.error.contains('\n'), "{run:?}");

    #[cfg(unix)]
    {
        // as root, a store that was given to somebody else; otherwise a folder of root
        let mut app = installed(&old);
        if shared::is_elevated() {
            fs::create_dir_all(&app.store).unwrap();
            std::os::unix::fs::chown(&app.store, Some(12345), None).unwrap();
        } else {
            app.store = PathBuf::from("/");
        }
        let run = stage_binary(&app, &package.asset, true, "");
        assert_eq!(run.code, 1, "{run:?}");
        assert!(run.error.contains("belongs to another user"), "{run:?}");
    }
}

/// The library holds the lock of the app for the command. When the library is gone, somebody else may hold it.
#[test]
fn the_command_ends_when_its_parent_is_gone() {
    let (old, _, _) = two_versions(83);
    let app = installed(&old);
    let mut parent = if cfg!(windows) {
        Command::new("cmd").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap()
    } else {
        Command::new("sleep").arg("2").spawn().unwrap()
    };
    let mut child = stage_command(&app, &["--parentPid", &parent.id().to_string()]).spawn().unwrap();
    // the command waits for the asset, which never comes
    let _input = child.stdin.take().unwrap();
    assert!(
        child.wait_timeout(Duration::from_millis(500)).unwrap().is_none(),
        "it ended while its parent was there"
    );
    let status = child.wait_timeout(Duration::from_secs(30)).unwrap();
    parent.wait().unwrap();
    if status.is_none() {
        child.kill().unwrap();
    }
    assert_eq!(status.and_then(|status| status.code()), Some(1));
}
