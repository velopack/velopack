#![allow(missing_docs)]

use std::io::Cursor;
use std::{
    cell::RefCell,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

use semver::Version;
use xml::reader::XmlEvent;
use xml::EventReader;
use zip::ZipArchive;

use crate::names::{self, PathRules};
use crate::{misc, Error};

#[cfg(target_os = "macos")]
use std::os::unix::fs::PermissionsExt;

pub trait ReadSeek: Read + Seek {}

impl<T: Read + Seek> ReadSeek for T {}

#[derive(Clone)]
pub struct BundleZip<'a> {
    zip: Rc<RefCell<ZipArchive<Box<dyn ReadSeek + 'a>>>>,
    manifest: Option<Manifest>,
}

pub fn load_bundle_from_file<'a, P: AsRef<Path>>(file_name: P) -> Result<BundleZip<'a>, Error> {
    let file_name = file_name.as_ref();
    debug!("Loading bundle from file '{:?}'...", file_name);
    let file = misc::retry_io(|| File::open(file_name))?;
    let cursor: Box<dyn ReadSeek> = Box::new(file);
    let zip = ZipArchive::new(cursor)?;
    Ok(BundleZip {
        zip: Rc::new(RefCell::new(zip)),
        manifest: None,
    })
}

pub fn load_bundle_from_memory<'a>(zip_range: &'a [u8]) -> Result<BundleZip<'a>, Error> {
    info!("Loading bundle from embedded zip...");
    let cursor: Box<dyn ReadSeek> = Box::new(Cursor::new(zip_range));
    let zip = ZipArchive::new(cursor)?;
    Ok(BundleZip {
        zip: Rc::new(RefCell::new(zip)),
        manifest: None,
    })
}

#[allow(dead_code)]
impl BundleZip<'_> {
    pub fn calculate_size(&self) -> (u64, u64) {
        let mut total_uncompressed_size = 0u64;
        let mut total_compressed_size = 0u64;
        let mut archive = self.zip.borrow_mut();

        for i in 0..archive.len() {
            if let Ok(file) = archive.by_index(i) {
                total_uncompressed_size += file.size();
                total_compressed_size += file.compressed_size();
            }
        }

        (total_compressed_size, total_uncompressed_size)
    }

    pub fn get_splash_bytes(&self) -> Option<Vec<u8>> {
        let splash_idx = self.find_zip_file(|name| name.contains("splashimage"));
        if splash_idx.is_none() {
            warn!("Could not find splash image in bundle.");
            return None;
        }

        let mut archive = self.zip.borrow_mut();
        let mut sf = match archive.by_index(splash_idx.unwrap()) {
            Ok(f) => f,
            Err(_) => {
                warn!("Could not find splash image in bundle.");
                return None;
            }
        };

        let mut bytes = Vec::new();
        if sf.read_to_end(&mut bytes).is_err() {
            warn!("Could not find splash image in bundle.");
            return None;
        }

        if bytes.is_empty() {
            warn!("Could not find splash image in bundle.");
            return None;
        }

        Some(bytes)
    }

    pub fn find_zip_file<F>(&self, predicate: F) -> Option<usize>
    where
        F: Fn(&str) -> bool,
    {
        let mut archive = self.zip.borrow_mut();
        for i in 0..archive.len() {
            if let Ok(file) = archive.by_index(i) {
                if file.name().is_ok_and(|name| predicate(&name)) {
                    return Some(i);
                }
            }
        }
        None
    }

    pub fn extract_zip_idx_to_path<T: AsRef<Path>>(&self, index: usize, path: T) -> Result<(), Error> {
        self.extract_zip_idx_to_path_with_progress(index, path, |_| {})
    }

    pub fn extract_zip_idx_to_path_with_progress<T: AsRef<Path>, P: Fn(i16)>(&self, index: usize, path: T, progress: P) -> Result<(), Error> {
        let path = path.as_ref();
        debug!("Extracting zip file to path: {:?}", path);
        let p = PathBuf::from(path);
        let parent = p.parent().unwrap();

        if !parent.exists() {
            debug!("Creating parent directory: {:?}", parent);
            misc::retry_io(|| fs::create_dir_all(parent))?;
        }

        let mut archive = self.zip.borrow_mut();
        let mut file = archive.by_index(index)?;
        let total_size = file.size();
        let mut outfile = misc::retry_io(|| File::create(path))?;
        let mut buffer = [0; 64000]; // Use a 64KB buffer; good balance for large/small files.
        let mut bytes_written: u64 = 0;

        debug!("Writing file to disk with 64k buffer: {:?}", path);
        loop {
            let len = file.read(&mut buffer)?;
            if len == 0 {
                break; // End of file
            }
            outfile.write_all(&buffer[..len])?;
            bytes_written += len as u64;
            if total_size > 0 {
                progress(((bytes_written as f64 / total_size as f64) * 100.0) as i16);
            }
        }

        Ok(())
    }

    pub fn extract_zip_predicate_to_path<F, T: AsRef<Path>>(&self, predicate: F, path: T) -> Result<usize, Error>
    where
        F: Fn(&str) -> bool,
    {
        self.extract_zip_predicate_to_path_with_progress(predicate, path, |_| {})
    }

    pub fn extract_zip_predicate_to_path_with_progress<F, T: AsRef<Path>, P: Fn(i16)>(
        &self,
        predicate: F,
        path: T,
        progress: P,
    ) -> Result<usize, Error>
    where
        F: Fn(&str) -> bool,
    {
        let idx = self.find_zip_file(predicate);
        if idx.is_none() {
            return Err(Error::InvalidPackage("(zip bundle predicate not found)".to_owned()));
        }
        let idx = idx.unwrap();
        self.extract_zip_idx_to_path_with_progress(idx, path, progress)?;
        Ok(idx)
    }

    pub fn read_manifest(&mut self) -> Result<Manifest, Error> {
        if let Some(manifest) = &self.manifest {
            return Ok(manifest.clone());
        }

        let nuspec_idx = self
            .find_zip_file(|name| name.ends_with(".nuspec"))
            .ok_or(Error::InvalidPackage("No .nuspec manifest found".into()))?;

        let mut contents = String::new();
        let mut archive = self.zip.borrow_mut();
        archive.by_index(nuspec_idx)?.read_to_string(&mut contents)?;
        let app = read_manifest_from_string(&contents)?;

        self.manifest = Some(app.clone());
        Ok(app)
    }

    pub fn len(&self) -> usize {
        let archive = self.zip.borrow();
        archive.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get_file_names(&self) -> Result<Vec<String>, Error> {
        let mut files: Vec<String> = Vec::new();
        let mut archive = self.zip.borrow_mut();
        for i in 0..archive.len() {
            let file = archive.by_index(i)?;
            files.push(file.name()?.into_owned());
        }
        Ok(files)
    }

    /// Extracts all `_ExecutionStub.exe` files from the archive to the given directory,
    /// renaming them by stripping the `_ExecutionStub` suffix (e.g. `Blah_ExecutionStub.exe` -> `Blah.exe`).
    pub fn extract_stubs_to_dir<P: AsRef<Path>>(&self, dir: P) -> Result<(), Error> {
        let dir = dir.as_ref();
        let mut archive = self.zip.borrow_mut();
        let stub_suffix = "_ExecutionStub.exe";
        for i in 0..archive.len() {
            let name = match archive.by_index(i).and_then(|f| f.name().map(|n| n.into_owned())) {
                Ok(n) => n,
                Err(_) => continue,
            };
            let file_name = match name.rsplit(&['/', '\\']).next() {
                Some(n) if n.ends_with(stub_suffix) => n.to_string(),
                _ => continue,
            };
            let dest_name = file_name.replace(stub_suffix, ".exe");
            names::check_path(&dest_name, PathRules::NATIVE).map_err(Error::InvalidPackage)?;
            let dest_path = dir.join(&dest_name);
            drop(archive);
            info!("Extracting stub '{}' to '{:?}'", file_name, dest_path);
            self.extract_zip_idx_to_path(i, &dest_path)?;
            archive = self.zip.borrow_mut();
        }
        Ok(())
    }

    /// Extracts the files and links of the app, which a package has in a folder below `lib`, to `current_path`. A
    /// package has one such folder; of several, the first counts.
    #[cfg(not(target_os = "linux"))]
    pub fn extract_lib_contents_to_path<P: AsRef<Path>, F: Fn(i16)>(&self, current_path: P, progress: F) -> Result<(), Error> {
        let current_path = current_path.as_ref();
        let files = self.get_file_names()?;
        let num_files = files.len();

        info!("Extracting {} app files to '{:?}'...", num_files, current_path);
        let updater_idx = self.find_zip_file(|name| name.ends_with("Squirrel.exe"));

        // for legacy support, we still extract the nuspec file to the current dir.
        // in newer versions, the nuspec is in the current dir in the package itself.
        #[cfg(target_os = "windows")]
        {
            let nuspec_path = current_path.join("sq.version");
            // Only a missing .nuspec is an invalid package. Any other failure here
            // is a write error on disk (a locked or denied `sq.version`, typically a
            // filesystem filter / antivirus rule), which must surface as itself so
            // the user is not told their package is broken.
            self.extract_zip_predicate_to_path(|name| name.ends_with(".nuspec"), &nuspec_path)
                .map_err(|e| match e {
                    Error::InvalidPackage(_) => Error::InvalidPackage("No .nuspec manifest found".into()),
                    other => other,
                })?;
        }

        // we extract the symlinks after, because the target must exist.
        let mut symlinks: Vec<(usize, String)> = Vec::new();
        let mut lib_folder = None;

        for (i, key) in files.iter().enumerate() {
            let path = match split_lib_name(key) {
                Some((folder, path)) if *lib_folder.get_or_insert(folder) == folder => path,
                _ => "",
            };
            if Some(i) == updater_idx || path.is_empty() || path.ends_with(['/', '\\']) {
                debug!("    {} Skipped '{}'", i, key);
                continue;
            }
            // on windows, both separators are one
            #[cfg(target_os = "windows")]
            let path = &path.replace('\\', "/");

            if let Some(link) = path.strip_suffix(".__symlink") {
                symlinks.push((i, link.to_owned()));
                continue;
            }

            if path.ends_with("_ExecutionStub.exe") {
                debug!("    {} Skipped Stub (obsolete) '{}'", i, key);
                continue;
            }

            names::check_path(path, PathRules::NATIVE).map_err(Error::InvalidPackage)?;
            let file_path_on_disk = current_path.join(path.replace('/', std::path::MAIN_SEPARATOR_STR));

            debug!("    {} Extracting '{}' to '{:?}'", i, key, file_path_on_disk);
            self.extract_zip_idx_to_path(i, &file_path_on_disk)?;

            // on macos, we need to chmod +x the executable files
            // for now, we just chmod 755 every file we extract. this is not great, ideally we
            // will preserve the mode as it was when packaging. This will come in a future release.
            #[cfg(target_os = "macos")]
            {
                if let Err(e) = std::fs::set_permissions(&file_path_on_disk, std::fs::Permissions::from_mode(0o755)) {
                    warn!("Failed to set mode 755 on '{:?}': {:?}", file_path_on_disk, e);
                }
            }

            progress(((i as f32 / num_files as f32) * 100.0) as i16);
        }

        for (i, link) in symlinks {
            let mut target = String::new();
            self.zip.borrow_mut().by_index(i)?.read_to_string(&mut target)?;
            info!("    {} Creating symlink '{}' -> '{}'", i, link, target);
            // the target of a link to a folder ends with a separator
            names::create_link(current_path, &link, target.trim_end_matches('/'))?;
        }

        Ok(())
    }
}

/// The folder below `lib` that the zip entry `name` is in, and its path in that folder. Older packages have
/// backslashes.
#[cfg(not(target_os = "linux"))]
fn split_lib_name(name: &str) -> Option<(&str, &str)> {
    let below_lib = name.strip_prefix("lib/").or_else(|| name.strip_prefix("lib\\"))?;
    below_lib.split_once(['/', '\\']).filter(|(folder, _)| !folder.is_empty())
}

#[derive(Debug, Clone)]
#[allow(missing_docs)]
pub struct Manifest {
    pub id: String,
    pub version: Version,
    pub title: String,
    pub authors: String,
    pub description: String,
    pub machine_architecture: String,
    pub runtime_dependencies: String,
    pub main_exe: String,
    pub os: String,
    pub os_min_version: String,
    pub channel: String,
    pub shortcut_locations: String,
    pub shortcut_aumid: String,
    pub release_notes: String,
    pub release_notes_html: String,
    pub splash_progress_color: String,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            id: String::new(),
            version: Version::new(0, 0, 0),
            title: String::new(),
            authors: String::new(),
            description: String::new(),
            machine_architecture: String::new(),
            runtime_dependencies: String::new(),
            main_exe: String::new(),
            os: String::new(),
            os_min_version: String::new(),
            channel: String::new(),
            shortcut_locations: String::new(),
            shortcut_aumid: String::new(),
            release_notes: String::new(),
            release_notes_html: String::new(),
            splash_progress_color: String::new(),
        }
    }
}

/// Parse manifest object from an XML string.
pub fn read_manifest_from_string(xml: &str) -> Result<Manifest, Error> {
    let mut obj: Manifest = Default::default();
    let cursor = Cursor::new(xml);
    let parser = EventReader::new(cursor);
    let mut vec: Vec<String> = Vec::new();
    for e in parser {
        match e {
            Ok(XmlEvent::StartElement { name, .. }) => {
                vec.push(name.local_name);
            }
            Ok(XmlEvent::Characters(text)) | Ok(XmlEvent::CData(text)) => {
                if vec.is_empty() {
                    continue;
                }
                let el_name = vec.last().unwrap();
                if el_name == "id" {
                    obj.id = text;
                } else if el_name == "version" {
                    obj.version = Version::parse(&text)?;
                } else if el_name == "title" {
                    obj.title = text;
                } else if el_name == "authors" {
                    obj.authors = text;
                } else if el_name == "description" {
                    obj.description = text;
                } else if el_name == "machineArchitecture" {
                    obj.machine_architecture = text;
                } else if el_name == "runtimeDependencies" {
                    obj.runtime_dependencies = text;
                } else if el_name == "mainExe" {
                    obj.main_exe = text;
                } else if el_name == "os" {
                    obj.os = text;
                } else if el_name == "osMinVersion" {
                    obj.os_min_version = text;
                } else if el_name == "channel" {
                    obj.channel = text;
                } else if el_name == "shortcutLocations" {
                    obj.shortcut_locations = text;
                } else if el_name == "shortcutAumid" {
                    obj.shortcut_aumid = text;
                } else if el_name == "shortcutAmuid" {
                    // legacy typo / backwards compatibility
                    obj.shortcut_aumid = text;
                } else if el_name == "releaseNotes" {
                    obj.release_notes = text;
                } else if el_name == "releaseNotesHtml" {
                    obj.release_notes_html = text;
                } else if el_name == "splashProgressColor" {
                    obj.splash_progress_color = text;
                }
            }
            Ok(XmlEvent::EndElement { .. }) => {
                vec.pop();
            }
            Err(e) => {
                error!("Error: {e}");
                break;
            }
            // There's more: https://docs.rs/xml-rs/latest/xml/reader/enum.XmlEvent.html
            _ => {}
        }
    }

    if obj.id.is_empty() {
        return Err(Error::InvalidPackage("Missing required manifest property: id".into()));
    }

    // directories are named after the id, and the main executable is a file of the app
    if !names::is_plain_name(&obj.id) {
        return Err(Error::InvalidPackage(format!("The id '{}' is not a plain name", obj.id)));
    }

    if !obj.main_exe.is_empty() && !obj.main_exe.split(['/', '\\']).all(names::is_plain_name) {
        return Err(Error::InvalidPackage(format!(
            "The main executable '{}' is not a file of the app",
            obj.main_exe
        )));
    }

    if obj.version == Version::new(0, 0, 0) {
        return Err(Error::InvalidPackage("Missing required manifest property: version".into()));
    }

    #[cfg(target_os = "windows")]
    if obj.main_exe.is_empty() {
        return Err(Error::InvalidPackage("Missing required manifest property: mainExe".into()));
    }

    if obj.title.is_empty() {
        obj.title = obj.id.clone();
    }

    Ok(obj)
}

#[test]
fn test_read_manifest_with_cdata_release_notes() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd">
<metadata>
<id>TestApp</id>
<title>Test App</title>
<description>Test App</description>
<authors>test</authors>
<version>1.0.0</version>
<channel></channel>
<mainExe>test.exe</mainExe>
<os>win</os>
<rid>win-x64</rid>
<machineArchitecture>x64</machineArchitecture>
<releaseNotes><![CDATA[
Feature A&B: support for <configuration> files
Fixed: paths with '&' and '<' characters
Unicode: café 🎉
]]></releaseNotes>
</metadata>
</package>"#;

    let manifest = read_manifest_from_string(xml).unwrap();
    assert_eq!(manifest.id, "TestApp");
    assert_eq!(manifest.version, Version::parse("1.0.0").unwrap());
    assert_eq!(manifest.machine_architecture, "x64");
    assert!(manifest.release_notes.contains("Feature A&B"));
    assert!(manifest.release_notes.contains("<configuration>"));
    assert!(manifest.release_notes.contains("café 🎉"));
}

#[test]
fn test_read_manifest_plain_and_cdata_mixed() {
    // Verify that plain text elements still work alongside CDATA elements
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd">
<metadata>
<id>MixedApp</id>
<title>Mixed App</title>
<description>Mixed App</description>
<authors>author</authors>
<version>2.0.0</version>
<channel>stable</channel>
<mainExe>app.exe</mainExe>
<os>win</os>
<rid>win-x64</rid>
<osMinVersion>10.0.19043</osMinVersion>
<machineArchitecture>x64</machineArchitecture>
<releaseNotes><![CDATA[
Notes with special chars: & < > " '
]]></releaseNotes>
</metadata>
</package>"#;

    let manifest = read_manifest_from_string(xml).unwrap();
    assert_eq!(manifest.id, "MixedApp");
    assert_eq!(manifest.version, Version::parse("2.0.0").unwrap());
    assert_eq!(manifest.os_min_version, "10.0.19043");
    assert_eq!(manifest.machine_architecture, "x64");
    assert_eq!(manifest.channel, "stable");
    assert!(manifest.release_notes.contains("& < > \" '"));
}

#[test]
fn test_read_manifest_refuses_an_id_or_main_exe_that_is_a_path_elsewhere() {
    let read = |id: &str, main_exe: &str| {
        let xml = format!("<package><metadata><id>{id}</id><version>1.0.0</version><mainExe>{main_exe}</mainExe></metadata></package>");
        read_manifest_from_string(&xml)
    };
    for (id, main_exe) in [("My.App-1", "app.exe"), ("com.example.app", "bin/app.exe"), ("App_2", "bin\\app.exe")] {
        let manifest = read(id, main_exe).unwrap();
        assert_eq!((manifest.id.as_str(), manifest.main_exe.as_str()), (id, main_exe));
    }
    for id in [".", "..", "a/b", "/a", "../../a", "a\\b", "..\\a", "C:a", "C:\\a"] {
        assert!(matches!(read(id, "app.exe"), Err(Error::InvalidPackage(_))), "{id}");
    }
    for main_exe in [
        "../app.exe",
        "/bin/app.exe",
        "a/../../app.exe",
        "..\\app.exe",
        "C:\\app.exe",
        "a//app.exe",
        ".",
    ] {
        assert!(matches!(read("App", main_exe), Err(Error::InvalidPackage(_))), "{main_exe}");
    }
}

#[test]
fn test_a_stub_that_cannot_be_extracted_is_an_error() {
    let content = b"the stub of the app";
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("lib/app/App_ExecutionStub.exe", stored).unwrap();
    zip.write_all(content).unwrap();
    let mut package = zip.finish().unwrap().into_inner();
    let dir = tempfile::tempdir().unwrap();

    load_bundle_from_memory(&package).unwrap().extract_stubs_to_dir(dir.path()).unwrap();
    assert_eq!(fs::read(dir.path().join("App.exe")).unwrap(), content);

    let at = package.windows(content.len()).position(|window| window == content).unwrap();
    package[at] ^= 1;
    assert!(load_bundle_from_memory(&package).unwrap().extract_stubs_to_dir(dir.path()).is_err());
}
