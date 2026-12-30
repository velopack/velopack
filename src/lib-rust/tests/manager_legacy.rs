//! An app whose update binary is older than the library: the `stage` command is missing, so the whole package is
//! downloaded to a folder of its own and the `apply` command of the update binary installs it from there.

mod common;

use common::mock_server::Fault;
use common::*;
use sha2::Digest;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use velopack::locator::{VelopackLocator, VelopackLocatorConfig};
use velopack::sources::HttpSource;
use velopack::{staging, Error, UpdateInfo, UpdateManager, VelopackAsset};

const APP: &str = "Test.Squirrel-App";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures")
}

/// An installed app in a temporary folder, whose update binary is a copy of `updater` or else a file that cannot be
/// run.
fn installed(folder: &Path, updater: Option<&Path>) -> VelopackLocatorConfig {
    let root = folder.join("root");
    let current = root.join("current");
    fs::create_dir_all(&current).unwrap();
    let update_exe = root.join("Update.exe");
    match updater {
        Some(updater) => drop(fs::copy(updater, &update_exe).unwrap()),
        None => fs::write(&update_exe, []).unwrap(),
    }
    VelopackLocatorConfig {
        RootAppDir: root,
        UpdateExePath: update_exe,
        PackagesDir: folder.join("store"),
        ManifestPath: fixtures().join("Test.Squirrel-App.nuspec"),
        CurrentBinaryDir: current,
        IsPortable: true,
    }
}

/// The folder that the package of an update is downloaded to.
fn package_folder(config: &VelopackLocatorConfig) -> PathBuf {
    if cfg!(windows) {
        config.RootAppDir.join(".velopack-legacy")
    } else {
        config.PackagesDir.join("apps").join(APP).join("legacy")
    }
}

/// A package of the app as far as the library reads one: its manifest and, for Windows, its update binary.
fn package(version: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let manifest = fs::read_to_string(fixtures().join("Test.Squirrel-App.nuspec")).unwrap();
    let manifest = manifest.replace("<version>1.0.0</version>", &format!("<version>{version}</version>"));
    assert!(manifest.contains(version));
    zip.start_file(format!("{APP}.nuspec"), zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    zip.start_file("lib/app/Squirrel.exe", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"the update binary of the package").unwrap();
    zip.finish().unwrap().into_inner()
}

fn asset_of(package: &[u8], version: &str, file_name: &str) -> VelopackAsset {
    VelopackAsset {
        PackageId: APP.to_string(),
        Version: version.to_string(),
        Type: "Full".to_string(),
        FileName: file_name.to_string(),
        SHA256: sha2::Sha256::digest(package).iter().map(|b| format!("{:02X}", b)).collect(),
        Size: package.len() as u64,
        // the feed of a new vpk, for an app that an older vpk packed
        ChunkIndexOffset: 100,
        ChunkIndexLength: 10,
        ChunkIndexSHA256: "0".repeat(64),
        ..Default::default()
    }
}

/// A server with the package of version 2.0.0 and a source for it.
fn served() -> (MockHttpServer, HttpSource, Vec<u8>) {
    let server = MockHttpServer::empty();
    let package = package("2.0.0");
    server.add_file("/Test.Squirrel-App-2.0.0-full.nupkg", package.clone());
    let source = HttpSource::new(server.url());
    (server, source, package)
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The update binary of version 0.0.1298, which has no `stage` command, out of the app that this version packed.
fn updater_of_version_1298(folder: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let image = folder.join("old.AppImage");
        fs::copy(fixtures().join("LegacyTestApp-Velopack1298-linux.AppImage"), &image).unwrap();
        fs::set_permissions(&image, fs::Permissions::from_mode(0o755)).unwrap();
        let mut extract = std::process::Command::new(&image);
        extract.args(["--appimage-extract", "usr/bin/UpdateNix"]).current_dir(folder);
        assert!(extract.stdout(std::process::Stdio::null()).status().unwrap().success());
        folder.join("squashfs-root/usr/bin/UpdateNix")
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let zip = fs::File::open(fixtures().join("LegacyTestApp-Velopack1298-osx-Portable.zip")).unwrap();
        let mut zip = zip::ZipArchive::new(zip).unwrap();
        let name = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .find(|name| name.ends_with("Contents/MacOS/UpdateMac"))
            .unwrap();
        let updater = folder.join("UpdateMac");
        std::io::copy(&mut zip.by_name(&name).unwrap(), &mut fs::File::create(&updater).unwrap()).unwrap();
        fs::set_permissions(&updater, fs::Permissions::from_mode(0o755)).unwrap();
        updater
    }
    #[cfg(windows)]
    {
        // Setup has its package behind itself and says where: the offset and the length come before these bytes
        const SIGNATURE: [u8; 8] = [0x94, 0xf0, 0xb1, 0x7b, 0x68, 0x93, 0xe0, 0x29];
        let setup = fs::read(fixtures().join("LegacyTestApp-Velopack1298-Setup.exe")).unwrap();
        let header = setup.windows(8).position(|bytes| bytes == SIGNATURE).unwrap() - 16;
        let offset = u64::from_le_bytes(setup[header..header + 8].try_into().unwrap()) as usize;
        let length = u64::from_le_bytes(setup[header + 8..header + 16].try_into().unwrap()) as usize;
        let bundle = velopack::bundle::load_bundle_from_memory(&setup[offset..offset + length]).unwrap();
        let updater = folder.join("Update-1298.exe");
        bundle
            .extract_zip_predicate_to_path(|name| name.ends_with("Squirrel.exe"), &updater)
            .unwrap();
        updater
    }
}

#[test]
fn an_update_binary_without_the_stage_command_gets_the_whole_package() {
    let tmp = tempfile::tempdir().unwrap();
    let old_updater = updater_of_version_1298(tmp.path());
    // the feed may name packages in a folder beside it (#596), and never a place outside of the folder of the packages
    let cases = [
        (None, "Test.Squirrel-App-2.0.0-full.nupkg"),
        (Some(old_updater.as_path()), "Test.Squirrel-App-2.0.0-full.nupkg"),
        (None, "2.0.0/Test.Squirrel-App-2.0.0-full.nupkg"),
        (None, "../../Test.Squirrel-App-2.0.0-full.nupkg"),
    ];
    for (number, (updater, file_name)) in cases.into_iter().enumerate() {
        let folder = tmp.path().join(number.to_string());
        let config = installed(&folder, updater);
        let package = package("2.0.0");
        let server = MockHttpServer::empty();
        server.add_route(MockRoute {
            path_contains: "Test.Squirrel-App-2.0.0-full.nupkg".to_string(),
            response_code: 200,
            response_body: package.clone(),
            expected_headers: vec![],
        });
        // what an earlier download left
        let packages = package_folder(&config);
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("Test.Squirrel-App-1.5.0-full.nupkg"), "an older package").unwrap();
        fs::write(packages.join("Test.Squirrel-App-1.6.0-full.partial"), "half a package").unwrap();

        let update = UpdateInfo {
            TargetFullRelease: asset_of(&package, "2.0.0", file_name),
            ..Default::default()
        };
        let manager = UpdateManager::new(HttpSource::new(server.url()), None, Some(config.clone())).unwrap();
        let (sender, progress) = std::sync::mpsc::channel();
        let installed_updater = fs::read(&config.UpdateExePath).unwrap();
        manager.download_updates(&update, Some(sender)).unwrap();

        assert_eq!(
            fs::read(packages.join("Test.Squirrel-App-2.0.0-full.nupkg")).unwrap(),
            package,
            "{file_name}"
        );
        assert_eq!(names_in(&packages), ["Test.Squirrel-App-2.0.0-full.nupkg"]);
        // nothing of the package is in use before the app applies the update
        assert_eq!(fs::read(&config.UpdateExePath).unwrap(), installed_updater);
        assert_eq!(progress.try_iter().last(), Some(100));
        assert_eq!(manager.get_update_pending_restart().unwrap().Version, "2.0.0");
        assert!(server.requests().iter().all(|request| request.range.is_none()), "{file_name}");

        // a second call finds the package and downloads nothing
        let requests = server.requests().len();
        manager.download_updates(&update, None).unwrap();
        assert_eq!(server.requests().len(), requests);
    }
}

#[test]
fn a_package_with_a_wrong_checksum_is_not_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), None);
    let (server, source, package) = served();
    let update = UpdateInfo {
        TargetFullRelease: VelopackAsset {
            SHA256: "0".repeat(64),
            ..asset_of(&package, "2.0.0", "Test.Squirrel-App-2.0.0-full.nupkg")
        },
        ..Default::default()
    };
    let manager = UpdateManager::new(source, None, Some(config.clone())).unwrap();
    let result = manager.download_updates(&update, None);
    assert!(matches!(result, Err(Error::ChecksumInvalid(..))), "{result:?}");
    assert_eq!(server.requests().len(), 1);
    assert!(names_in(&package_folder(&config)).is_empty());
    assert!(manager.get_update_pending_restart().is_none());
}

#[test]
fn the_download_of_a_package_is_tried_three_times() {
    for (faults, is_downloaded) in [(2, true), (3, false)] {
        let tmp = tempfile::tempdir().unwrap();
        let config = installed(tmp.path(), None);
        let (server, source, package) = served();
        server.push_faults(vec![Fault::Status(503); faults]);
        let asset = asset_of(&package, "2.0.0", "Test.Squirrel-App-2.0.0-full.nupkg");

        let waits = Mutex::new(Vec::new());
        let sleep = |wait| waits.lock().unwrap().push(wait);
        let locator = VelopackLocator::new(&config).unwrap();
        let result = staging::download(&locator, &source, &asset, None, &sleep);
        assert_eq!(result.is_ok(), is_downloaded, "{result:?}");
        assert_eq!(waits.into_inner().unwrap(), [Duration::from_secs(2), Duration::from_secs(8)]);
        assert_eq!(server.requests().len(), 3);
    }
}

/// An update binary that writes the arguments of each of its runs to a file beside itself, one a line, and has no
/// `stage` command.
#[cfg(unix)]
fn recording_updater(folder: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let updater = folder.join("recording updater");
    fs::write(&updater, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.$1\"\n").unwrap();
    fs::set_permissions(&updater, fs::Permissions::from_mode(0o755)).unwrap();
    updater
}

#[cfg(unix)]
fn recorded_arguments(config: &VelopackLocatorConfig, command: &str) -> Vec<String> {
    let file = config.UpdateExePath.with_file_name(format!("Update.exe.{command}"));
    for _ in 0..200 {
        if let Ok(arguments) = fs::read_to_string(&file) {
            if arguments.ends_with('\n') {
                return arguments.lines().map(str::to_owned).collect();
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the update binary was not run with the command {command}");
}

#[cfg(unix)]
#[test]
fn the_apply_command_of_the_update_binary_installs_the_package() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), Some(&recording_updater(tmp.path())));
    let (_server, source, package) = served();
    let update = UpdateInfo {
        TargetFullRelease: asset_of(&package, "2.0.0", "Test.Squirrel-App-2.0.0-full.nupkg"),
        ..Default::default()
    };
    let manager = UpdateManager::new(source, None, Some(config.clone())).unwrap();
    manager.download_updates(&update, None).unwrap();
    manager
        .wait_exit_then_apply_updates(&update, true, false, ["an argument", "--another"])
        .unwrap();

    let packages = package_folder(&config);
    let package = packages.join("Test.Squirrel-App-2.0.0-full.nupkg");
    let pid = std::process::id().to_string();
    let mut expected = vec![
        "apply",
        "--package",
        package.to_str().unwrap(),
        "--waitPid",
        &pid,
        "--silent",
        "--norestart",
    ];
    // version 0.0.1298 does not know the next argument and reads none after it; on Linux the root is not passed
    if !cfg!(target_os = "linux") {
        expected.extend(["--rootDir", config.RootAppDir.to_str().unwrap()]);
    }
    expected.extend(["--packageDir", packages.to_str().unwrap(), "--", "an argument", "--another"]);
    assert_eq!(recorded_arguments(&config, "apply"), expected);
}

/// The update binary of the package installs it. An update binary as old as the installed one finds the app only from
/// its root, so it takes the place of the installed one, but not before the app applies the update.
#[cfg(windows)]
#[test]
fn the_update_binary_of_the_package_is_put_in_place_when_the_update_is_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), None);
    let (_server, source, package) = served();
    let update = UpdateInfo {
        TargetFullRelease: asset_of(&package, "2.0.0", "Test.Squirrel-App-2.0.0-full.nupkg"),
        ..Default::default()
    };
    let manager = UpdateManager::new(source, None, Some(config.clone())).unwrap();
    manager.download_updates(&update, None).unwrap();
    assert!(fs::read(&config.UpdateExePath).unwrap().is_empty());

    // the one of this package is no program, so it cannot be started
    let applied = manager.wait_exit_then_apply_updates(&update, true, false, Vec::<String>::new());
    assert!(applied.is_err());
    assert_eq!(fs::read(&config.UpdateExePath).unwrap(), b"the update binary of the package");
}

#[test]
fn a_package_that_changed_after_its_download_is_not_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), None);
    let (_server, source, package) = served();
    let update = UpdateInfo {
        TargetFullRelease: asset_of(&package, "2.0.0", "Test.Squirrel-App-2.0.0-full.nupkg"),
        ..Default::default()
    };
    let manager = UpdateManager::new(source, None, Some(config.clone())).unwrap();
    manager.download_updates(&update, None).unwrap();
    let downloaded = package_folder(&config).join("Test.Squirrel-App-2.0.0-full.nupkg");
    fs::write(&downloaded, self::package("2.0.1")).unwrap();

    let error = manager
        .wait_exit_then_apply_updates(&update, true, false, Vec::<String>::new())
        .unwrap_err();
    assert!(matches!(error, Error::SizeInvalid(..) | Error::ChecksumInvalid(..)), "{error}");
    assert!(fs::read(&config.UpdateExePath).unwrap().is_empty(), "nothing of the package is used");
}

#[test]
fn an_update_that_is_not_downloaded_cannot_be_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), None);
    let manager = UpdateManager::new(HttpSource::new("http://localhost:1"), None, Some(config)).unwrap();
    let error = manager
        .wait_exit_then_apply_updates(sample_asset(), true, false, Vec::<String>::new())
        .unwrap_err();
    assert!(error.to_string().contains("2.0.0 is not downloaded"), "{error}");
}

fn start_app(config: &VelopackLocatorConfig) {
    velopack::VelopackApp::build()
        .set_locator(config.clone())
        .set_args(Vec::new())
        .set_auto_apply_on_startup(false)
        .run();
}

/// The app is started once more while it downloads, which it does under its lock.
#[test]
fn the_start_of_the_app_leaves_the_package_of_a_running_download() {
    let tmp = tempfile::tempdir().unwrap();
    let config = installed(tmp.path(), None);
    let packages = package_folder(&config);
    fs::create_dir_all(&packages).unwrap();
    let partial = packages.join("Test.Squirrel-App-2.0.0-full.partial");
    fs::write(&partial, "half a package").unwrap();
    // no sweep is due: on macOS a process that is being started holds the locks of this one for a moment
    fs::create_dir_all(&config.PackagesDir).unwrap();
    fs::write(config.PackagesDir.join("sweep.stamp"), "").unwrap();

    let lock = velopack::store::try_lock_app(&config.PackagesDir, APP).unwrap();
    start_app(&config);
    assert!(partial.exists());

    drop(lock);
    start_app(&config);
    assert!(!packages.exists());
}

/// The start of the app: a package that the installed version does not need is deleted with its folder, a newer one
/// stays for the app to apply, and the update binary is asked to clean up.
#[cfg(unix)]
#[test]
fn the_start_of_the_app_removes_a_package_that_is_not_newer_and_starts_the_sweep() {
    for (version, is_kept) in [("1.0.0", false), ("2.0.0", true)] {
        let tmp = tempfile::tempdir().unwrap();
        let config = installed(tmp.path(), Some(&recording_updater(tmp.path())));
        let packages = package_folder(&config);
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join(format!("{APP}-{version}-full.nupkg")), package(version)).unwrap();

        start_app(&config);
        assert_eq!(packages.exists(), is_kept, "{version}");
        let expected = [
            "sweep",
            "--storeDir",
            config.PackagesDir.to_str().unwrap(),
            "--rootDir",
            config.RootAppDir.to_str().unwrap(),
        ];
        assert_eq!(recorded_arguments(&config, "sweep"), expected);
    }
}
