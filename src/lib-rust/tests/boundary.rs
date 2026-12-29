//! Where the parts of the library may know each other: only the update manager and the start of the app use the
//! module that downloads and applies updates, the locator only knows paths, and the sources and that module meet in
//! the `UpdateSource` trait alone.

use std::fs;
use std::path::{Path, PathBuf};

/// Every source file of the library with its path relative to `src`, with `/` between the parts.
fn sources() -> Vec<(String, String)> {
    fn walk(folder: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let relative = |path: &PathBuf| path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
    files.iter().map(|path| (relative(path), fs::read_to_string(path).unwrap())).collect()
}

/// Whether `text` uses something of the module `name`.
fn uses(text: &str, name: &str) -> bool {
    text.contains(&format!("{name}::"))
}

#[test]
fn only_the_manager_and_the_app_use_the_staging_module() {
    let mut users: Vec<String> = sources()
        .into_iter()
        // `chunks` has a file of the same name
        .filter(|(path, _)| !path.starts_with("staging/") && !path.starts_with("chunks/"))
        .filter(|(_, text)| uses(text, "staging"))
        .map(|(path, _)| path)
        .collect();
    users.sort();
    assert_eq!(users, ["app.rs", "manager.rs"]);
}

#[test]
fn the_locator_knows_neither_updates_nor_the_manager() {
    let sources = sources();
    let (_, locator) = sources.iter().find(|(path, _)| path == "locator.rs").unwrap();
    for module in ["staging", "manager", "chunks", "sources"] {
        assert!(!uses(locator, module), "locator.rs uses {module}");
    }
}

#[test]
fn the_staging_module_names_no_source_and_no_source_names_it() {
    let source_types = [
        "AutoSource",
        "FileSource",
        "GiteaSource",
        "GithubSource",
        "GitlabSource",
        "HttpSource",
        "NoneSource",
        "RangeClient",
        "VelopackFlowSource",
    ];
    let mut staging_files = 0;
    for (path, text) in sources() {
        if path.starts_with("staging/") {
            staging_files += 1;
            for source_type in source_types {
                assert!(!text.contains(source_type), "{path} names {source_type}");
            }
        } else if path.starts_with("sources/") || path == "download.rs" {
            assert!(!uses(&text, "staging"), "{path} uses the staging module");
        }
    }
    assert!(staging_files >= 4);
}
