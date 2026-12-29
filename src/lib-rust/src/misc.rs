use crate::Error;
use rand::distr::{Alphanumeric, SampleString};
use sha2::Digest;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

pub fn retry_io<F, T, E>(op: F) -> Result<T, E>
where
    F: Fn() -> Result<T, E>,
    E: std::fmt::Debug,
{
    match op() {
        Ok(val) => return Ok(val),
        Err(e) => warn!("Retrying operation in 333ms... (error was: {:?})", e),
    }
    thread::sleep(Duration::from_millis(333));

    match op() {
        Ok(val) => return Ok(val),
        Err(e) => warn!("Retrying operation in 666ms... (error was: {:?})", e),
    }
    thread::sleep(Duration::from_millis(666));

    match op() {
        Ok(val) => return Ok(val),
        Err(e) => warn!("Retrying operation in 1000ms... (error was: {:?})", e),
    }
    thread::sleep(Duration::from_millis(1000));

    op()
}

pub fn random_string(len: usize) -> String {
    Alphanumeric.sample_string(&mut rand::rng(), len)
}

/// The bytes as uppercase hex.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        use std::fmt::Write;
        write!(s, "{:02X}", b).unwrap();
        s
    })
}

pub fn calculate_sha1_sha256<P: AsRef<Path>>(file: P) -> Result<(String, String), Error> {
    let file = File::open(file)?;
    let mut reader = BufReader::new(file);

    let mut sha256 = sha2::Sha256::new();
    let mut sha1 = sha1::Sha1::new();

    let mut buffer = [0u8; 64 * 1024];
    loop {
        let bytes_read = reader.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }

        sha256.update(&buffer[..bytes_read]);
        sha1.update(&buffer[..bytes_read]);
    }

    let sha256_hash = to_hex(&sha256.finalize());
    let sha1_hash = to_hex(&sha1.finalize());

    Ok((sha1_hash, sha256_hash))
}

/// Replaces the file at `path` with `contents` so that a crash leaves either the old or the new file: the contents are
/// written to a sibling with a unique name, flushed to disk and renamed over `path`.
pub fn replace_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut sibling = path.as_os_str().to_owned();
    sibling.push(format!(".{}", uuid::Uuid::new_v4().simple()));
    let written = File::options()
        .write(true)
        .create_new(true)
        .open(&sibling)
        .and_then(|mut file| {
            file.write_all(contents)?;
            file.sync_all()
        })
        // on Windows the rename fails while another process reads the file
        .and_then(|()| retry_io(|| std::fs::rename(&sibling, path)));
    if written.is_err() {
        let _ = std::fs::remove_file(&sibling);
    }
    written
}

#[cfg(target_os = "windows")]
pub fn is_directory_writable<P1: AsRef<Path>>(path: P1) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let path = path.as_ref();
    let path = path.join(".velopack_dir_test");
    let result = std::fs::File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .custom_flags(0x04000000) // FILE_FLAG_DELETE_ON_CLOSE
        .open(&path);

    if let Err(e) = result {
        warn!("Failed to open directory for writing {:?}: {}", path, e);
        return false;
    }

    result.is_ok()
}

/// Check if a path is a subdirectory of a parent directory
pub fn is_sub_path<P1: AsRef<Path>, P2: AsRef<Path>>(path: P1, parent: P2) -> bool {
    let path = path.as_ref().to_string_lossy().to_lowercase();
    let parent = parent.as_ref().to_string_lossy().to_lowercase();

    // Normalize separator
    #[cfg(windows)]
    let separator = "\\";
    #[cfg(not(windows))]
    let separator = "/";

    let parent = parent.trim_end_matches('\\').trim_end_matches('/').to_owned() + separator;

    if path.is_empty() || parent.is_empty() {
        return false;
    }

    if path.len() < parent.len() {
        return false;
    }

    path.starts_with(&parent)
}

/// Turns a verbatim path into its ordinary form, `\\?\C:\dir` into `C:\dir` and `\\?\UNC\server\share\dir` into
/// `\\server\share\dir`, so it compares equal to the paths Windows reports elsewhere (e.g. process image paths) and
/// works with tools that do not understand verbatim paths. Only when the ordinary form means the same thing: shorter
/// than MAX_PATH, and no component Win32 would reinterpret (`.`, `..`, trailing dots or spaces, device names like
/// `CON`). Any other path, and any path on other platforms, is returned unchanged.
pub fn simplify_verbatim_path<P: AsRef<Path>>(path: P) -> std::path::PathBuf {
    let path = path.as_ref();
    #[cfg(windows)]
    if let Some(simple) = try_simplify_verbatim_path(path) {
        return simple;
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn try_simplify_verbatim_path(path: &Path) -> Option<std::path::PathBuf> {
    use std::path::{Component, Prefix};
    const MAX_PATH: usize = 260;

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    let root = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => format!("{}:", drive as char),
        Prefix::VerbatimUNC(server, share) => {
            let (server, share) = (server.to_str()?, share.to_str()?);
            if !is_plain_win32_name(server) || !is_plain_win32_name(share) {
                return None;
            }
            format!(r"\\{}\{}", server, share)
        }
        _ => return None,
    };
    if components.next() != Some(Component::RootDir) {
        return None;
    }
    let mut simple = root + "\\";
    let mut first = true;
    for component in components {
        let Component::Normal(name) = component else { return None };
        let name = name.to_str()?;
        if !is_plain_win32_name(name) {
            return None;
        }
        if !first {
            simple.push('\\');
        }
        simple.push_str(name);
        first = false;
    }
    if simple.encode_utf16().count() >= MAX_PATH {
        return None;
    }
    Some(simple.into())
}

/// A path component that Win32 path parsing would keep exactly as it is.
#[cfg(windows)]
fn is_plain_win32_name(name: &str) -> bool {
    const RESERVED: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    if name.is_empty() || name == "." || name == ".." || name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(is_invalid_filename_char) {
        return false;
    }
    // Device names are reserved with any extension too (CON.txt), and COM / LPT with a digit or superscript ¹²³.
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    let is_numbered_device = ["COM", "LPT"].iter().any(|device| {
        let mut suffix = stem.strip_prefix(device).unwrap_or("").chars();
        matches!((suffix.next(), suffix.next()), (Some(c), None) if c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
    });
    !RESERVED.contains(&stem.as_str()) && !is_numbered_device
}

/// Reduces an asset's FileName from a release feed to a name that is safe to store directly in the packages
/// directory. Only the last path segment is kept, so `1.2.0/App-1.2.0-full.nupkg`,
/// `https://cdn.example.com/App-1.2.0-full.nupkg` and `../../App-1.2.0-full.nupkg` all become
/// `App-1.2.0-full.nupkg`, and characters the OS does not allow in file names are replaced with `_`.
/// This mirrors `PathUtil.GetSafeFilename` in the C# library (`Path.GetFileName` followed by
/// `Path.GetInvalidFileNameChars` replacement) so that both libraries pick the same local file for an asset.
pub fn get_safe_filename(file_name: &str) -> String {
    let name = file_name.rsplit(is_path_separator).next().unwrap_or("");
    name.chars()
        .map(|c| {
            if is_invalid_filename_char(c) {
                '_'
            } else {
                c
            }
        })
        .collect()
}

#[cfg(windows)]
fn is_path_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

#[cfg(not(windows))]
fn is_path_separator(c: char) -> bool {
    c == '/'
}

// Same set as .NET's Path.GetInvalidFileNameChars() on each platform.
#[cfg(windows)]
fn is_invalid_filename_char(c: char) -> bool {
    matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/') || (c as u32) < 32
}

#[cfg(not(windows))]
fn is_invalid_filename_char(c: char) -> bool {
    matches!(c, '\0' | '/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_to_hex() {
        assert_eq!(to_hex(&[]), "");
        assert_eq!(to_hex(&[0x00]), "00");
        assert_eq!(to_hex(&[0xff]), "FF");
        assert_eq!(to_hex(&[0xde, 0xad, 0xbe, 0xef]), "DEADBEEF");
    }

    #[test]
    fn test_calculate_sha1_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        let mut f = File::create(&path).unwrap();
        f.write_all(b"hello world").unwrap();
        drop(f);

        let (sha1, sha256) = calculate_sha1_sha256(&path).unwrap();

        // known hashes for "hello world"
        assert_eq!(sha1, "2AAE6C35C94FCFB415DBE95F408B9CE91EE846ED");
        assert_eq!(sha256, "B94D27B9934D3E08A52E52D7DA7DABFAC484EFE37A5380EE9088F7ACE2EFCDE9");

        // verify they are uppercase hex (consistent with C# BitConverter.ToString)
        assert!(sha1.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
        assert!(sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }

    #[test]
    fn test_replace_file_leaves_only_the_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.json");
        replace_file(&path, b"first").unwrap();
        replace_file(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let missing_dir = dir.path().join("missing").join("file.json");
        assert!(replace_file(&missing_dir, b"x").is_err());
    }

    #[test]
    fn test_get_safe_filename_keeps_plain_names() {
        assert_eq!(get_safe_filename("App-1.0.0-full.nupkg"), "App-1.0.0-full.nupkg");
        assert_eq!(get_safe_filename(""), "");
    }

    #[test]
    fn test_get_safe_filename_keeps_only_the_last_path_segment() {
        // feed entries may point into a sub-folder or at an absolute URL (velopack/velopack#596)
        assert_eq!(get_safe_filename("1.20.0/App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
        assert_eq!(
            get_safe_filename("https://cdn.example.com/releases/App-1.20.0-full.nupkg"),
            "App-1.20.0-full.nupkg"
        );
        // and must never be able to escape the packages directory
        assert_eq!(get_safe_filename("../../App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
        assert_eq!(get_safe_filename("/etc/App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
    }

    #[cfg(windows)]
    #[test]
    fn test_get_safe_filename_windows() {
        assert_eq!(get_safe_filename("..\\..\\App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
        assert_eq!(get_safe_filename("C:\\Windows\\App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
        assert_eq!(get_safe_filename("releases\\1.20.0/App-1.20.0-full.nupkg"), "App-1.20.0-full.nupkg");
        assert_eq!(get_safe_filename("App:1.0?.nupkg"), "App_1.0_.nupkg");
        assert_eq!(get_safe_filename("<>|\"*\t"), "______");
    }

    #[cfg(windows)]
    #[test]
    fn test_simplify_verbatim_path() {
        let simplify = |p: &str| simplify_verbatim_path(p).to_string_lossy().into_owned();
        assert_eq!(simplify(r"\\?\C:\Users\me\AppData\Local\MyApp"), r"C:\Users\me\AppData\Local\MyApp");
        assert_eq!(simplify(r"\\?\c:\MyApp\Update.exe"), r"C:\MyApp\Update.exe"); // std reports the drive uppercase
        assert_eq!(simplify(r"\\?\C:\"), r"C:\");
        assert_eq!(simplify(r"\\?\UNC\server\share\MyApp"), r"\\server\share\MyApp");
        assert_eq!(simplify(r"\\?\C:\日本語\émoji 🚀"), r"C:\日本語\émoji 🚀");
        // already ordinary paths, and relative paths, are left alone
        assert_eq!(simplify(r"C:\MyApp"), r"C:\MyApp");
        assert_eq!(simplify(r"\\server\share\MyApp"), r"\\server\share\MyApp");
        assert_eq!(simplify(r"MyApp\current"), r"MyApp\current");
    }

    #[cfg(windows)]
    #[test]
    fn test_simplify_verbatim_path_keeps_paths_win32_would_reinterpret() {
        let unchanged = |p: &str| assert_eq!(simplify_verbatim_path(p).to_string_lossy(), p);
        unchanged(r"\\?\C:\MyApp\trailing.");
        unchanged(r"\\?\C:\MyApp\trailing ");
        unchanged(r"\\?\C:\MyApp\..\Other");
        unchanged(r"\\?\C:\MyApp\.\current");
        unchanged(r"\\?\C:\MyApp\CON");
        unchanged(r"\\?\C:\MyApp\nul.txt");
        unchanged(r"\\?\C:\MyApp\com1");
        unchanged(r"\\?\C:\MyApp\LPT9.log");
        unchanged(r"\\?\C:\MyApp\COM¹");
        unchanged(r"\\?\C:\MyApp\lpt³.txt");
        unchanged(r"\\?\C:\MyApp\CONIN$");
        unchanged(r"\\?\C:\MyApp\conout$.log");
        unchanged(r"\\?\C:\MyApp\a/b");
        unchanged(r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\MyApp");
        unchanged(r"\\?\GLOBALROOT\Device\HarddiskVolume1\MyApp");
        unchanged(r"\\?\C:");
        let long = format!(r"\\?\C:\{}", "a".repeat(260));
        unchanged(&long);
        // these look like device names but are not
        assert_eq!(simplify_verbatim_path(r"\\?\C:\CONSOLE\COM10").to_string_lossy(), r"C:\CONSOLE\COM10");
        assert_eq!(simplify_verbatim_path(r"\\?\C:\CONIN\COM¹0\LPT").to_string_lossy(), r"C:\CONIN\COM¹0\LPT");
    }

    #[cfg(not(windows))]
    #[test]
    fn test_simplify_verbatim_path_is_a_no_op() {
        assert_eq!(simplify_verbatim_path(r"\\?\C:\MyApp"), Path::new(r"\\?\C:\MyApp"));
        assert_eq!(simplify_verbatim_path("/opt/MyApp"), Path::new("/opt/MyApp"));
    }

    #[cfg(not(windows))]
    #[test]
    fn test_get_safe_filename_unix() {
        // like .NET on unix, a backslash is an ordinary file name character, so this is one (odd) file name
        assert_eq!(get_safe_filename("..\\..\\App-1.20.0-full.nupkg"), "..\\..\\App-1.20.0-full.nupkg");
        assert_eq!(get_safe_filename("App:1.0?\0.nupkg"), "App:1.0?_.nupkg");
    }
}
