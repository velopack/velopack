use std::path::PathBuf;

/// The test-only chunk index writer, shared with the lib-rust tests.
#[allow(dead_code, unused_imports)]
#[path = "../../../lib-rust/tests/common/index_writer.rs"]
pub mod index_writer;

/// Packs test apps with a chunk index.
#[allow(dead_code)]
pub mod package;

/// Installs a test app and prepares an update for it.
#[allow(dead_code)]
pub mod update;

#[allow(dead_code)]
pub fn find_fixtures() -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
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
    let root = package::root_of(folder, app_id);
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

/// Puts the update binary where the app at `root` has its updater, so that it finds the manifest of the app.
/// It may be a link to the built binary, so a test does not write to it.
#[allow(dead_code)]
pub fn install_updater(tmp: &std::path::Path, root: &std::path::Path, app_id: &str) -> PathBuf {
    let updater = if cfg!(windows) {
        root.join("Update.exe")
    } else if cfg!(target_os = "macos") {
        root.join("Contents/MacOS/UpdateMac")
    } else {
        // the updater of an AppImage runs from where the image is mounted
        let mounted = tmp.join("mount/usr/bin");
        std::fs::create_dir_all(&mounted).unwrap();
        std::fs::write(mounted.join("sq.version"), manifest_of(app_id, "1.0.0")).unwrap();
        mounted.join("UpdateNix")
    };
    // linked where that goes: a copy cannot be run while a process that another test just started still has it open
    let binary = env!("CARGO_BIN_EXE_update");
    let _ = std::fs::remove_file(&updater);
    std::fs::hard_link(binary, &updater)
        .or_else(|_| std::fs::copy(binary, &updater).map(|_| ()))
        .unwrap();
    updater
}
