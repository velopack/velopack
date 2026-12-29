use crate::lockfile::LockFile;
use crate::{misc, Error, VelopackAsset};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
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
        if !matches!(Path::new(&record.AppId).components().collect::<Vec<_>>()[..], [Component::Normal(_)]) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
