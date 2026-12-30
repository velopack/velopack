//! The rules for the names and links that a package, its chunk index or a feed gives: what is made of them stays
//! inside the directory it is made in. A function that only checks returns what is wrong as text.

use crate::Error;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf, MAIN_SEPARATOR_STR};

/// The rules for the paths of a package, which are those of the OS it targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRules {
    Windows,
    Unix,
}

impl PathRules {
    /// The rules of the OS this binary runs on.
    pub const NATIVE: PathRules = if cfg!(windows) {
        PathRules::Windows
    } else {
        PathRules::Unix
    };
}

// The names that vpk refuses when it packs for Windows. `misc::is_plain_win32_name` is another rule with a list of its
// own, for a path that loses its verbatim prefix: a change to one is not a change to the other.
const RESERVED_NAMES: [&str; 24] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3",
    "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Whether `name` is the name of one file or directory, so that what it is joined to contains the result. Both
/// separators count on every OS, and only dots and spaces are no name. This is the rule for the id of an app, which
/// directories are named after.
pub fn is_plain_name(name: &str) -> bool {
    !name.trim_matches(['.', ' ']).is_empty() && !name.contains(['/', '\\', ':'])
}

/// Fails unless `path` (with `/` separators) is, joined to a directory, a file below it that gets exactly the names
/// that are written.
pub fn check_path(path: &str, rules: PathRules) -> Result<(), String> {
    path.split('/').try_for_each(|segment| match segment {
        "" | "." | ".." => Err(format!("the path '{path}' has an empty, '.' or '..' segment")),
        name => check_name(name, rules),
    })
}

fn check_name(name: &str, rules: PathRules) -> Result<(), String> {
    if rules == PathRules::Unix {
        // the list of a prepared tree has a line for each file
        if name.contains(['\0', '\n']) {
            return Err(format!("the name '{}' contains NUL or a line break", name.escape_default()));
        }
        return Ok(());
    }

    let illegal = |c: char| c.is_ascii_control() || r#"\:*?"<>|"#.contains(c);
    if name.contains(illegal) {
        return Err(format!("the name '{}' contains an illegal character", name.escape_default()));
    }
    // Windows drops them, and opens a device for a reserved name
    if name.ends_with(['.', ' ']) {
        return Err(format!("the name '{name}' ends with '.' or space"));
    }
    let stem = name.split('.').next().unwrap_or_default();
    if RESERVED_NAMES.iter().any(|reserved| reserved.eq_ignore_ascii_case(stem)) {
        return Err(format!("the name '{name}' is reserved"));
    }
    Ok(())
}

/// Fails unless `target`, as the target of the link at `link` (a path in a tree, with `/` separators), is as text a
/// place in that tree: relative, and with `..` only before its first name and not more often than the link has
/// folders above it. A `..` after a name is refused, because that name can be a link itself, and then the text does
/// not say where the target is.
pub fn check_link_target(link: &str, target: &str, rules: PathRules) -> Result<(), String> {
    // how far up the target may still go; nowhere after a name
    let mut depth = link.matches('/').count();
    for segment in target.split('/') {
        match segment {
            "" => return Err(format!("the target '{target}' of '{link}' is absolute or has an empty segment")),
            "." => {}
            ".." if depth > 0 => depth -= 1,
            ".." => {
                return Err(format!(
                    "the target '{target}' of '{link}' is outside the package or has '..' after a name"
                ))
            }
            name => {
                check_name(name, rules)?;
                depth = 0;
            }
        }
    }
    // the list of a prepared tree separates its fields with a tab
    if target.contains('\t') {
        return Err(format!("the target of '{link}' contains a tab"));
    }
    Ok(())
}

/// Creates the folders that `path` (with `/` separators) lies in below `tree`, and returns the whole path. Each of
/// them must be a real directory: what is written through a link lands where the link leads. The caller has checked
/// `path` (`check_path`).
pub fn create_parents(tree: &Path, path: &str) -> Result<PathBuf, Error> {
    let mut folder = tree.to_path_buf();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    for segment in folders.split('/').filter(|segment| !segment.is_empty()) {
        folder.push(segment);
        match fs::symlink_metadata(&folder) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(Error::InvalidPackage(format!("'{path}' is below something that is not a directory"))),
            Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir(&folder)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(folder.join(name))
}

/// Creates the link at `path` (with `/` separators) in `tree`, which leads to `target`. This is the one place where
/// a link of a package is made: the link and everything it leads to stay inside the tree, and the target is not
/// looked at before that is known. A link that is there already with the same target is left as it is.
pub fn create_link(tree: &Path, path: &str, target: &str) -> Result<(), Error> {
    check_path(path, PathRules::NATIVE).map_err(Error::InvalidPackage)?;
    check_link_target(path, target, PathRules::NATIVE).map_err(Error::InvalidPackage)?;
    let link = create_parents(tree, path)?;
    let target = PathBuf::from(target.replace('/', MAIN_SEPARATOR_STR));
    if fs::symlink_metadata(&link).is_ok() {
        // a run that was interrupted made it, or the package has something else with this name
        return match fs::read_link(&link) {
            Ok(existing) if existing == target => Ok(()),
            _ => Err(Error::InvalidPackage(format!("the link '{path}' is in the place of something else"))),
        };
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link)?;
    #[cfg(windows)]
    {
        // Windows has to be told what the link leads to
        let resolved = link.parent().unwrap_or(tree).join(&target);
        if resolved.is_dir() {
            std::os::windows::fs::symlink_dir(&target, &link)?;
        } else if resolved.is_file() {
            std::os::windows::fs::symlink_file(&target, &link)?;
        } else {
            return Err(Error::InvalidPackage(format!(
                "the target '{}' of '{path}' is not in the package",
                target.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PathRules::{Unix, Windows};
    use super::*;

    #[test]
    fn the_id_of_an_app_is_one_plain_name() {
        for name in ["App", "My.App-1", "com.example.app", "Ünï_cødé"] {
            assert!(is_plain_name(name), "{name}");
        }
        for name in ["", ".", "..", "...", ".. ", "a/b", "/a", "../a", "a\\b", "..\\a", "C:a", "C:\\a", "a:b"] {
            assert!(!is_plain_name(name), "{name}");
        }
    }

    #[test]
    fn paths_stay_inside_the_directory() {
        for rules in [Unix, Windows] {
            for path in ["current", "current/app.exe", "current/a b/c.d", "current/..hidden", "current/a..b"] {
                check_path(path, rules).unwrap();
            }
            for path in [
                "",
                "/",
                "/etc/passwd",
                "current//app.exe",
                "current/",
                "..",
                "../x",
                "current/../../x",
                "current/./x",
                ".",
                "a\0",
            ] {
                assert!(check_path(path, rules).is_err(), "{path}");
            }
        }
        // names that Windows would not keep as they are written, or that are no names there
        for path in [
            "C:/Windows/x",
            "C:x",
            "current\\..\\..\\x",
            "\\\\server\\share\\x",
            "current/a.txt:stream",
            "current/NUL",
            "current/com1.txt",
            "current/a.",
            "current/a /b",
            "a?",
            // a tab is part of a name, and macOS has names that end with a carriage return
            "a\tb",
            "Icon\r",
        ] {
            assert!(check_path(path, Windows).is_err(), "{path}");
            check_path(path, Unix).unwrap();
        }
        assert!(check_path("line\nbreak", Unix).is_err());
    }

    #[test]
    fn link_targets_stay_inside_the_tree() {
        for (link, target) in [
            ("link", "b"),
            ("a/link", "../b"),
            ("a/link", "./b"),
            ("a/b/link", "../../c/d"),
            ("a/b/link", "./.././../c"),
            ("a/link", ".."),
            ("link", "."),
        ] {
            check_link_target(link, target, Unix).unwrap();
        }
        for (link, target) in [
            ("link", ""),
            ("link", "/etc"),
            ("link", "b//c"),
            ("link", "b/"),
            ("link", ".."),
            ("a/link", "../../b"),
            // the name before `..` can be a link that leads elsewhere
            ("a/link", "b/../c"),
            ("a/link", "b/.."),
            ("a/b/link", "../c/../../d"),
            ("link", "a\0"),
            ("link", "a\nb"),
            ("link", "a\tb"),
        ] {
            assert!(check_link_target(link, target, Unix).is_err(), "{link} -> {target}");
        }
        for target in ["C:/x", "C:x", "\\\\server\\share", "..\\x", "nul"] {
            assert!(check_link_target("link", target, Windows).is_err(), "{target}");
        }
        assert!(check_link_target("link", "//server/share", Windows).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn folders_are_not_created_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let (tree, outside) = (tmp.path().join("tree"), tmp.path().join("outside"));
        fs::create_dir_all(tree.join("real")).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        fs::write(tree.join("file"), "").unwrap();

        assert_eq!(create_parents(&tree, "real/new/deep/x").unwrap(), tree.join("real/new/deep/x"));
        assert!(tree.join("real/new/deep").is_dir());
        assert_eq!(create_parents(&tree, "x").unwrap(), tree.join("x"));
        for path in ["link/x", "link/new/x", "real/../link/x", "file/x"] {
            let error = create_parents(&tree, path).unwrap_err();
            assert!(matches!(error, Error::InvalidPackage(_)), "{path}: {error}");
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_and_what_it_leads_to_stay_inside_the_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let (tree, outside) = (tmp.path().join("tree"), tmp.path().join("outside"));
        fs::create_dir_all(tree.join("a/b")).unwrap();
        fs::create_dir(&outside).unwrap();
        let outside_text = outside.to_str().unwrap();

        create_link(&tree, "a/b/up", "../../c").unwrap();
        create_link(&tree, "new/folder/link", "../../a").unwrap();
        assert_eq!(fs::read_link(tree.join("a/b/up")).unwrap(), Path::new("../../c"));
        assert!(tree.join("new/folder/link/b").is_dir());
        // a run that goes on finds the link that the last one made
        create_link(&tree, "a/b/up", "../../c").unwrap();

        let refused = [
            ("out", outside_text),
            ("a/out", "../../outside"),
            ("a/chain", "b/up/../../.."),
            // through a link: its parent would not be where the text says
            ("new/folder/link/b/inner", "x"),
            ("a/b/up", "elsewhere"),
            ("a/b", "c"),
            ("../outside/link", "x"),
            ("a/..", "b"),
        ];
        for (path, target) in refused {
            let error = create_link(&tree, path, target).unwrap_err();
            assert!(matches!(error, Error::InvalidPackage(_)), "{path} -> {target}: {error}");
        }
        assert!(fs::symlink_metadata(tree.join("a/b/inner")).is_err() && fs::symlink_metadata(tree.join("out")).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}
