use std::path::PathBuf;

/// The test-only chunk index writer, shared with the lib-rust tests.
#[allow(dead_code, unused_imports)]
#[path = "../../../lib-rust/tests/common/index_writer.rs"]
pub mod index_writer;

/// Packs test apps with a chunk index.
#[allow(dead_code)]
pub mod package;

pub fn find_fixtures() -> PathBuf {
    let mut path = std::env::current_exe().unwrap();
    while !path.join("Velopack.slnx").exists() {
        path.pop();
    }
    path.push("test");
    path.push("fixtures");
    path
}

/// A complete installed app in the layout of this OS: a root directory with `current` on Windows, a bundle on macOS,
/// an AppImage file on Linux. Returns its resolved root.
#[allow(dead_code)]
pub fn install_app(folder: &std::path::Path, app_id: &str) -> PathBuf {
    let name = if cfg!(target_os = "macos") {
        format!("{app_id}.app")
    } else if cfg!(target_os = "linux") {
        format!("{app_id}.AppImage")
    } else {
        app_id.to_owned()
    };
    std::fs::create_dir_all(folder).unwrap();
    let root = velopack::store::resolve_root(folder).join(name);
    let manifest = velopack::store::manifest_path(&velopack::store::app_path(&root));
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    std::fs::write(&manifest, manifest_of(app_id, "1.0.0")).unwrap();
    if cfg!(windows) {
        std::fs::write(root.join("Update.exe"), "the updater").unwrap();
    }
    root
}

/// The manifest file of an app.
#[allow(dead_code)]
pub fn manifest_of(app_id: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd">
  <metadata>
    <id>{app_id}</id>
    <title>{app_id}</title>
    <description>{app_id}</description>
    <authors>test</authors>
    <version>{version}</version>
    <mainExe>app.exe</mainExe>
  </metadata>
</package>"#
    )
}
