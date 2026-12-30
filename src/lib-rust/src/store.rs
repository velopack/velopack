use crate::lockfile::LockFile;
use crate::{misc, names, Error, VelopackAsset};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The default store: the per-user directory where Velopack keeps the small state of every app of this user.
pub fn default_store_dir() -> Result<PathBuf, Error> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("VELOPACK_TEST_STORE") {
        return Ok(PathBuf::from(dir));
    }
    Ok(user_state_dir()?.join("velopack"))
}

#[cfg(windows)]
fn user_state_dir() -> Result<PathBuf, Error> {
    crate::known_path::get_local_app_data().map_err(|e| Error::Other(e.to_string()))
}

#[cfg(target_os = "macos")]
fn user_state_dir() -> Result<PathBuf, Error> {
    Ok(user_home_dir()?.join("Library/Application Support"))
}

#[cfg(target_os = "linux")]
fn user_state_dir() -> Result<PathBuf, Error> {
    // the XDG specification says to ignore a relative path
    match std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(dir) => Ok(dir),
        None => Ok(user_home_dir()?.join(".local/state")),
    }
}

#[cfg(unix)]
fn user_home_dir() -> Result<PathBuf, Error> {
    #[allow(deprecated)]
    std::env::home_dir().ok_or_else(|| Error::Other("Could not locate the user home directory".to_owned()))
}

/// Fails when the store belongs to another user, as under a `sudo` that keeps `$HOME`: what is written there would lock
/// that user out of their own updates.
pub fn check_owner(store: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::metadata(store).is_ok_and(|meta| meta.uid() != unsafe { libc::geteuid() }) {
            return Err(Error::Other(format!(
                "The Velopack directory '{}' belongs to another user. Updates are not possible as this user.",
                store.display()
            )));
        }
    }
    #[cfg(windows)]
    let _ = store;
    Ok(())
}

/// Linux: where versions before this one kept the packages of the app with the given id. It counts only when it and
/// `/var/tmp/velopack` belong to this user; otherwise it is neither used nor deleted.
#[cfg(target_os = "linux")]
pub fn old_packages_place(app_id: &str) -> Option<PathBuf> {
    own_folder_in(Path::new("/var/tmp/velopack"), app_id, unsafe { libc::geteuid() })
}

/// The folder `name` in `shared`, if both are real directories of the user `uid`.
#[cfg(target_os = "linux")]
fn own_folder_in(shared: &Path, name: &str, uid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let is_own = |dir: &Path| std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir() && meta.uid() == uid);
    let folder = shared.join(name);
    (is_own(shared) && is_own(&folder)).then_some(folder)
}

/// The format of the records this version reads and writes. A record of another format is left alone.
pub const RECORD_FORMAT: u32 = 1;

/// What a prepared directory is at the moment.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    /// The update is being downloaded and built; a later download of the same asset continues it.
    Downloading,
    /// The update is complete and can be applied to the app it was built for.
    Ready,
    /// Nobody needs the directory any more. It is deleted, and the record after it.
    Garbage,
}

/// The record of one prepared directory: `updates/<id>.json` in the store. The directory is `.velopack-<id>`, on the disk
/// of the app or, when this user may not write there, in `areas` of the store. Only the update binary writes records.
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Record {
    /// [`RECORD_FORMAT`].
    pub Format: u32,
    /// The id of the app the update is for.
    pub AppId: String,
    /// The root of the install the update is for (see [`resolve_root`]).
    pub Root: String,
    /// What the prepared directory is at the moment.
    pub State: RecordState,
    /// The [`base_stamp`] of the installed app when the record became `Ready`. The update is applied only to that app.
    pub BaseStamp: String,
    /// The SHA256 checksum (uppercase hex) of the list of prepared files, once the record is `Ready`.
    pub FilesSHA256: String,
    /// The feed asset the update was built from.
    pub Asset: VelopackAsset,
}

impl Record {
    /// Reads a record. `None` is a record of another format, which a newer Velopack wrote.
    pub fn read(path: &Path) -> Result<Option<Record>, Error> {
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        if json["Format"] != RECORD_FORMAT {
            return Ok(None);
        }
        let record: Record = serde_json::from_value(json)?;
        // the id becomes a folder name, and a record is not trusted
        if !names::is_plain_name(&record.AppId) {
            return Err(Error::Other(format!("The record '{}' has an invalid app id.", path.display())));
        }
        Ok(Some(record))
    }

    /// Writes the record so that a crash leaves either the previous or the new one.
    pub fn write(&self, path: &Path) -> Result<(), Error> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(misc::replace_file(path, &serde_json::to_vec_pretty(self)?)?)
    }
}

/// A new id for a record and its prepared directory: 32 random lowercase hex characters.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Whether `text` has the form of a record id.
pub fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The file of the record with the given id.
pub fn record_path(store: &Path, id: &str) -> PathBuf {
    store.join("updates").join(format!("{id}.json"))
}

/// Every record of the store that this version understands, with its id.
pub fn read_records(store: &Path) -> Vec<(String, Record)> {
    let Ok(entries) = std::fs::read_dir(store.join("updates")) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        if !is_id(id) {
            continue;
        }
        match Record::read(&path) {
            Ok(Some(record)) => records.push((id.to_owned(), record)),
            Ok(None) => {}
            Err(e) => warn!("Ignoring the record '{}': {}", path.display(), e),
        }
    }
    records
}

/// The lock file of an app. Whoever downloads, applies or removes an update of the app holds it.
pub fn app_lock_path(store: &Path, app_id: &str) -> PathBuf {
    store.join("apps").join(app_id).join("lock")
}

/// Takes the lock of an app with a single try.
pub fn try_lock_app(store: &Path, app_id: &str) -> std::io::Result<LockFile> {
    let path = app_lock_path(store, app_id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    LockFile::try_acquire_lock_once(path)
}

/// Takes the lock of an app, trying again for about two seconds while it is held.
pub fn lock_app(store: &Path, app_id: &str) -> std::io::Result<LockFile> {
    misc::retry_io(|| try_lock_app(store, app_id))
}

/// The root of an install in the form that records hold and compare: without a trailing separator, and on Linux and
/// macOS with links resolved, so an app started through a link is the same install.
pub fn resolve_root(root: &Path) -> PathBuf {
    #[cfg(unix)]
    if let Ok(resolved) = root.canonicalize() {
        return resolved;
    }
    root.components().collect()
}

/// Whether the root of a record is `root`, which must be resolved (see [`resolve_root`]).
pub fn same_root(recorded: &str, root: &Path) -> bool {
    let root = root.to_string_lossy();
    if cfg!(target_os = "linux") {
        recorded == root
    } else {
        recorded.to_lowercase() == root.to_lowercase()
    }
}

/// The app itself below its root: the `current` directory on Windows, elsewhere the root, which is the bundle or the
/// AppImage file.
pub fn app_path(root: &Path) -> PathBuf {
    if cfg!(windows) {
        root.join("current")
    } else {
        root.to_path_buf()
    }
}

/// The file of an app (see [`app_path`]) that is there when the app is complete: its manifest, on Linux the AppImage
/// file itself.
pub fn manifest_path(app: &Path) -> PathBuf {
    if cfg!(windows) {
        app.join("sq.version")
    } else if cfg!(target_os = "macos") {
        app.join("Contents/MacOS/sq.version")
    } else {
        app.to_path_buf()
    }
}

/// Identifies the installed app at `root` by the size and the time of its manifest file: `<size>:<seconds since 1970>`,
/// or an empty string when there is no complete app.
pub fn base_stamp(root: &Path) -> String {
    let Ok(meta) = std::fs::metadata(manifest_path(&app_path(root))) else {
        return String::new();
    };
    let modified = meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    format!("{}:{}", meta.len(), modified.map_or(0, |since| since.as_secs()))
}

/// The update that is ready to be applied to the app at `root`, with its id.
pub fn find_pending(store: &Path, root: &Path) -> Option<(String, Record)> {
    let root = resolve_root(root);
    let stamp = base_stamp(&root);
    read_records(store)
        .into_iter()
        .find(|(_, record)| record.State == RecordState::Ready && same_root(&record.Root, &root) && record.BaseStamp == stamp)
}

/// Whether a record with the asset `recorded` is an update to `asset`: the checksum of the package is the same, the
/// SHA256 or, in a feed that has none, the SHA1. An asset without a checksum matches none.
pub fn is_same_asset(recorded: &VelopackAsset, asset: &VelopackAsset) -> bool {
    if asset.SHA256.is_empty() {
        !asset.SHA1.is_empty() && recorded.SHA1.eq_ignore_ascii_case(&asset.SHA1)
    } else {
        recorded.SHA256.eq_ignore_ascii_case(&asset.SHA256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    const GOLDEN_ID: &str = "0123456789abcdef0123456789abcdef";

    fn fixture_store() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/store-v1")
    }

    /// A complete app in the layout of this OS. Returns its resolved root.
    fn install(folder: &Path, name: &str) -> PathBuf {
        let root = resolve_root(folder).join(name);
        let manifest = manifest_path(&app_path(&root));
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(manifest, "manifest").unwrap();
        root
    }

    fn record(root: &Path, state: RecordState) -> Record {
        Record {
            Format: RECORD_FORMAT,
            AppId: "StoreTestApp".to_owned(),
            Root: root.to_string_lossy().into_owned(),
            State: state,
            BaseStamp: base_stamp(root),
            FilesSHA256: String::new(),
            Asset: VelopackAsset::default(),
        }
    }

    #[test]
    fn golden_record_is_read_and_written_byte_for_byte() {
        let golden = record_path(&fixture_store(), GOLDEN_ID);
        let record = Record::read(&golden).unwrap().unwrap();
        assert_eq!(record.Format, 1);
        assert_eq!(record.AppId, "StoreTestApp");
        assert_eq!(record.Root, r"C:\Users\velopack\AppData\Local\StoreTestApp");
        assert_eq!(record.State, RecordState::Ready);
        assert_eq!(record.BaseStamp, "412:1766966400");
        assert_eq!(record.FilesSHA256, "9F86D081884C7D659A2FEAA0C55AD015A3BF4F1B2B0B822CD15D6C15B0F00A08");
        assert_eq!(record.Asset.PackageId, "StoreTestApp");
        assert_eq!(record.Asset.Version, "1.2.3");
        assert_eq!(record.Asset.Type, "Full");
        assert_eq!(record.Asset.FileName, "StoreTestApp-1.2.3-full.nupkg");
        assert_eq!(record.Asset.SHA1, "A94A8FE5CCB19BA61C4C0873D391E987982FBBD3");
        assert_eq!(record.Asset.SHA256, "2CF24DBA5FB0A30E26E83B2AC5B9E29E1B161E5C1FA7425E73043362938B9824");
        assert_eq!(record.Asset.Size, 1048576);
        assert_eq!(record.Asset.NotesMarkdown, "A \"quoted\" note");
        assert_eq!(record.Asset.NotesHtml, "<p>A &quot;quoted&quot; note</p>");
        assert_eq!(record.Asset.ChunkIndexOffset, 1040000);
        assert_eq!(record.Asset.ChunkIndexLength, 8000);
        assert_eq!(
            record.Asset.ChunkIndexSHA256,
            "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
        );

        let tmp = tempfile::tempdir().unwrap();
        let written = record_path(tmp.path(), GOLDEN_ID);
        record.write(&written).unwrap();
        // a Windows checkout may have converted the line ends of the fixture
        assert_eq!(
            fs::read_to_string(written).unwrap(),
            fs::read_to_string(golden).unwrap().replace("\r\n", "\n")
        );
        assert_eq!(fs::read_dir(tmp.path().join("updates")).unwrap().count(), 1, "no temporary file is left");
    }

    #[test]
    fn a_record_of_another_format_is_not_read() {
        let later = record_path(&fixture_store(), "fedcba9876543210fedcba9876543210");
        assert!(Record::read(&later).unwrap().is_none());
        let ids: Vec<String> = read_records(&fixture_store()).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [GOLDEN_ID]);
    }

    #[test]
    fn records_that_are_not_valid_are_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App");
        let store = tmp.path().join("store");
        let valid = record(&root, RecordState::Ready);
        valid.write(&record_path(&store, GOLDEN_ID)).unwrap();

        // an app id that would lead out of the folder of the app
        for (id, app_id) in [("1", ".."), ("2", "a/b"), ("3", ""), ("6", "a\\b"), ("7", "C:a")] {
            let path = record_path(&store, &id.repeat(32));
            let invalid = Record {
                AppId: app_id.to_owned(),
                ..valid.clone()
            };
            fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
            assert!(Record::read(&path).is_err(), "{app_id}");
        }
        fs::write(record_path(&store, &"4".repeat(32)), "not json").unwrap();
        fs::write(record_path(&store, &"5".repeat(32)), r#"{"Format":1,"State":"Unknown"}"#).unwrap();
        // names that are not an id
        for name in [
            "0123456789ABCDEF0123456789ABCDEF.json",
            "0123.json",
            "0123456789abcdef0123456789abcdef.json.tmp",
        ] {
            fs::write(store.join("updates").join(name), serde_json::to_vec(&valid).unwrap()).unwrap();
        }

        let ids: Vec<String> = read_records(&store).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [GOLDEN_ID]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_old_packages_place_counts_only_when_it_is_the_own_of_the_user() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("velopack");
        fs::create_dir_all(shared.join("App")).unwrap();
        let uid = fs::metadata(&shared).unwrap().uid();
        assert_eq!(own_folder_in(&shared, "App", uid), Some(shared.join("App")));
        assert_eq!(own_folder_in(&shared, "Other", uid), None);
        // another account made the folder, or the folder above it
        assert_eq!(own_folder_in(&shared, "App", uid + 1), None);
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("App")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, shared.join("Linked")).unwrap();
        assert_eq!(own_folder_in(&shared, "Linked", uid), None);
        std::os::unix::fs::symlink(&elsewhere, tmp.path().join("link")).unwrap();
        assert_eq!(own_folder_in(&tmp.path().join("link"), "App", uid), None);
    }

    #[test]
    fn ids_are_32_lowercase_hex_characters() {
        assert!(is_id(&new_id()));
        assert_ne!(new_id(), new_id());
        assert!(is_id(GOLDEN_ID));
        for text in [
            "",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcdeg",
        ] {
            assert!(!is_id(text), "{text}");
        }
    }

    #[test]
    fn base_stamp_is_the_size_and_the_whole_seconds_of_the_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App");
        let manifest = manifest_path(&app_path(&root));
        fs::write(&manifest, "12345").unwrap();
        let file = fs::File::options().write(true).open(&manifest).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_millis(1_766_966_400_999)).unwrap();
        drop(file);
        assert_eq!(base_stamp(&root), "5:1766966400");

        fs::remove_file(&manifest).unwrap();
        assert_eq!(base_stamp(&root), "", "an app without its manifest is not complete");
    }

    /// vpk puts the manifest of a bundle into `Resources` and a link to it into `MacOS`.
    #[cfg(target_os = "macos")]
    #[test]
    fn base_stamp_follows_the_manifest_link_of_a_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App.app");
        let link = manifest_path(&app_path(&root));
        let target = root.join("Contents/Resources/sq.version");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "1234567").unwrap();
        let file = fs::File::options().write(true).open(&target).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_766_966_400)).unwrap();
        drop(file);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("../Resources/sq.version", &link).unwrap();
        assert_eq!(base_stamp(&root), "7:1766966400");
    }

    #[test]
    fn pending_is_a_ready_record_of_this_root_for_the_installed_app() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App");
        let other_root = install(tmp.path(), "Other");
        let store = tmp.path().join("store");
        assert!(find_pending(&store, &root).is_none());

        record(&root, RecordState::Downloading)
            .write(&record_path(&store, &"1".repeat(32)))
            .unwrap();
        record(&root, RecordState::Garbage).write(&record_path(&store, &"2".repeat(32))).unwrap();
        record(&other_root, RecordState::Ready)
            .write(&record_path(&store, &"3".repeat(32)))
            .unwrap();
        let stale = Record {
            BaseStamp: "1:1".to_owned(),
            ..record(&root, RecordState::Ready)
        };
        stale.write(&record_path(&store, &"4".repeat(32))).unwrap();
        assert!(find_pending(&store, &root).is_none());

        record(&root, RecordState::Ready).write(&record_path(&store, &"5".repeat(32))).unwrap();
        assert_eq!(find_pending(&store, &root).unwrap().0, "5".repeat(32));
        assert_eq!(find_pending(&store, &other_root).unwrap().0, "3".repeat(32));

        // the app changed after the update was prepared
        fs::write(manifest_path(&app_path(&root)), "another version").unwrap();
        assert!(find_pending(&store, &root).is_none());
    }

    #[test]
    fn roots_compare_as_the_file_system_does() {
        let root = Path::new("/Applications/My App.app");
        assert!(same_root("/Applications/My App.app", root));
        assert!(!same_root("/Applications/My App.app2", root));
        assert_eq!(same_root("/applications/my app.APP", root), !cfg!(target_os = "linux"));
    }

    #[test]
    fn resolved_root_has_no_trailing_separator() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App");
        let with_separator = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
        assert_eq!(resolve_root(Path::new(&with_separator)).as_os_str(), root.as_os_str());
        let missing = root.with_file_name("Missing");
        assert_eq!(resolve_root(&missing), missing);
    }

    #[cfg(unix)]
    #[test]
    fn resolved_root_is_the_target_of_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let root = install(tmp.path(), "App");
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(resolve_root(&link), root);
    }

    #[cfg(unix)]
    #[test]
    fn a_store_of_another_user_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        check_owner(tmp.path()).unwrap();
        check_owner(&tmp.path().join("missing")).unwrap();
        let foreign = if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::chown(tmp.path(), Some(12345), None).unwrap();
            tmp.path()
        } else {
            Path::new("/")
        };
        let error = check_owner(foreign).unwrap_err().to_string();
        assert!(error.contains("belongs to another user"), "{error}");
    }

    #[test]
    fn an_asset_is_the_same_when_its_checksum_is() {
        let asset = |sha1: &str, sha256: &str| VelopackAsset {
            SHA1: sha1.to_owned(),
            SHA256: sha256.to_owned(),
            ..Default::default()
        };
        assert!(is_same_asset(&asset("", "AB"), &asset("", "ab")));
        assert!(is_same_asset(&asset("CD", "AB"), &asset("cd", "")));
        assert!(!is_same_asset(&asset("CD", "AB"), &asset("CD", "EF")));
        assert!(!is_same_asset(&asset("", "AB"), &asset("", "")), "an asset without a checksum");
    }

    #[test]
    fn the_lock_of_an_app_is_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let held = try_lock_app(tmp.path(), "App").unwrap();
        assert!(try_lock_app(tmp.path(), "App").is_err());
        assert!(try_lock_app(tmp.path(), "OtherApp").is_ok());
        drop(held);
        assert!(try_lock_app(tmp.path(), "App").is_ok());
        assert_eq!(app_lock_path(tmp.path(), "App"), tmp.path().join("apps").join("App").join("lock"));
    }

    #[cfg(windows)]
    #[test]
    fn default_store_is_in_local_app_data() {
        let local_app_data = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        assert_eq!(default_store_dir().unwrap(), local_app_data.join("velopack"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_store_is_in_application_support() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(default_store_dir().unwrap(), home.join("Library/Application Support/velopack"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_store_is_in_the_xdg_state_dir() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        for (value, expected) in [
            ("/custom/state", PathBuf::from("/custom/state/velopack")),
            ("", home.join(".local/state/velopack")),
            ("relative", home.join(".local/state/velopack")),
        ] {
            std::env::set_var("XDG_STATE_HOME", value);
            assert_eq!(default_store_dir().unwrap(), expected);
        }
        std::env::remove_var("XDG_STATE_HOME");
        assert_eq!(default_store_dir().unwrap(), home.join(".local/state/velopack"));
    }
}
