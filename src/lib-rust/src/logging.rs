use crate::locator::VelopackLocator;
use crate::Error;
use std::path::PathBuf;

#[cfg(feature = "file-logging")]
use simplelog::*;
#[cfg(feature = "file-logging")]
use time::format_description::{modifier, Component, FormatItem};

static LOGGING_FILE_NAME: &str = "velopack.log";

/// A placeholder that can be passed to `default_logfile_path` when no locator
/// is available (e.g. during setup before any app is installed).
pub struct NoLocator;

impl TryFrom<NoLocator> for VelopackLocator {
    type Error = Error;
    fn try_from(_: NoLocator) -> Result<Self, Self::Error> {
        Err(Error::NotInstalled("No locator available".to_owned()))
    }
}

#[cfg(target_os = "linux")]
fn default_file_linux<L: TryInto<VelopackLocator>>(locator: L) -> PathBuf {
    let file_name = match locator.try_into() {
        Ok(locator) => format!("velopack_{}.log", locator.get_manifest_id()),
        Err(_) => LOGGING_FILE_NAME.to_string(),
    };
    // the per-user directory of Velopack, as on Windows
    if let Ok(dir) = crate::store::default_store_dir() {
        return dir.join(file_name);
    }
    std::env::temp_dir().join(file_name)
}

#[cfg(target_os = "macos")]
fn default_file_macos<L: TryInto<VelopackLocator>>(locator: L) -> PathBuf {
    let file_name = match locator.try_into() {
        Ok(locator) => format!("velopack_{}.log", locator.get_manifest_id()),
        Err(_) => LOGGING_FILE_NAME.to_string(),
    };

    #[allow(deprecated)]
    let user_home = std::env::home_dir();

    if let Some(home) = user_home {
        let mut lib_logs = home.clone();
        lib_logs.push("Library");
        lib_logs.push("Logs");

        if lib_logs.exists() {
            lib_logs.push(file_name);
            return lib_logs;
        }
    }

    std::env::temp_dir().join(file_name)
}

#[cfg(target_os = "windows")]
fn default_file_windows<L: TryInto<VelopackLocator>>(locator: L) -> PathBuf {
    use crate::known_path::get_local_app_data;

    let file_name = match locator.try_into() {
        Ok(locator) => format!("velopack_{}.log", locator.get_manifest_id()),
        Err(_) => LOGGING_FILE_NAME.to_string(),
    };

    if let Ok(appdata) = get_local_app_data() {
        let log_dir = appdata.join("velopack");
        let _ = std::fs::create_dir_all(&log_dir);
        return log_dir.join(file_name);
    }

    std::env::temp_dir().join(file_name)
}

/// Default log location for Velopack on the current OS.
pub fn default_logfile_path<L: TryInto<VelopackLocator>>(locator: L) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        default_file_windows(locator)
    }
    #[cfg(target_os = "linux")]
    {
        default_file_linux(locator)
    }
    #[cfg(target_os = "macos")]
    {
        default_file_macos(locator)
    }
}

/// Initialize logging for the current process. This will log optionally to a file and/or the console.
/// It can only be called once per process, and should be called early in the process lifecycle.
/// Future calls to this function will fail.
#[cfg(feature = "file-logging")]
pub fn init_logging(process_name: &str, file: Option<&PathBuf>, console: bool, verbose: bool, custom_log_cb: Option<Box<dyn SharedLogger>>) {
    let mut loggers: Vec<Box<dyn SharedLogger>> = Vec::new();
    if let Some(cb) = custom_log_cb {
        loggers.push(cb);
    }

    let color_choice = ColorChoice::Never;
    if console {
        let console_level = if verbose {
            LevelFilter::Debug
        } else {
            LevelFilter::Info
        };
        loggers.push(TermLogger::new(console_level, get_config(None), TerminalMode::Mixed, color_choice));
    }

    if let Some(f) = file {
        let file_level = if verbose {
            LevelFilter::Trace
        } else {
            LevelFilter::Info
        };
        let writer = super::file_rotate::FileRotate::new(
            f.clone(),
            1024 * 1024, // 1MB max log file size
        );
        loggers.push(WriteLogger::new(file_level, get_config(Some(process_name)), writer));
    }

    if let Ok(()) = CombinedLogger::init(loggers) {
        log_panics::init();
    }
}

/// Initialize a Trace / Console logger for the current process.
#[cfg(feature = "file-logging")]
pub fn trace_logger() {
    TermLogger::init(LevelFilter::Trace, get_config(None), TerminalMode::Mixed, ColorChoice::Never).unwrap();
}

#[cfg(feature = "file-logging")]
fn get_config(process_name: Option<&str>) -> Config {
    let mut c = ConfigBuilder::default();
    let mut prefix = "".to_owned();
    if let Some(pn) = process_name {
        prefix = format!("[{}:{}] ", pn, std::process::id());
    }

    let prefix_heaped = Box::leak(prefix.into_boxed_str());

    let time_format: &'static [FormatItem<'static>] = Box::leak(Box::new([
        FormatItem::StringLiteral(prefix_heaped),
        FormatItem::StringLiteral("["),
        FormatItem::Component(Component::Hour24(modifier::Hour24::default())),
        FormatItem::StringLiteral(":"),
        FormatItem::Component(Component::Minute(modifier::Minute::default())),
        FormatItem::StringLiteral(":"),
        FormatItem::Component(Component::Second(modifier::Second::default())),
        FormatItem::StringLiteral("]"),
    ]));

    c.set_time_format_custom(time_format);
    let _ = c.set_time_offset_to_local(); // might fail if local tz can't be determined
    c.build()
}
