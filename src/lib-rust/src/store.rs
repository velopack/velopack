use crate::Error;
use std::path::PathBuf;

/// The default store: the per-user directory where Velopack keeps the small state of every app of this user.
pub fn default_store_dir() -> Result<PathBuf, Error> {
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
