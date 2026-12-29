//! Builds the new version of an app in its prepared directory: from the files of the installed app and the ranges of
//! the package that the library downloaded, or from the whole package. A file is written in `part` and moved into the
//! tree once its content is right, so whatever is in the tree after a kill is complete.

use super::cdc;
use super::index::{ChunkIndex, Disposition, IndexChunk, IndexFile, PathRules, MAX_INDEX_LEN, STUB_SUFFIX};
use super::inflate::decode_chunk;
use super::ranges::{self, Ranges};
use crate::prepared::files::{self, Entry, Kind};
use crate::shared::failpoint;
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use velopack::bundle::{self, BundleZip};
use velopack::misc::{calculate_sha1_sha256, retry_io, to_hex};
use velopack::{store, VelopackAsset};

/// The whole package in a prepared directory.
pub const PACKAGE_NAME: &str = "package.nupkg";
/// Where the .NET library keeps it until it is complete.
const PARTIAL_PACKAGE_NAME: &str = "package.nupkg.partial";
const PART: &str = "part";

/// Needed ranges that are closer than this become one request.
const MERGE_GAP: u64 = 32 * 1024;
/// A request does not grow beyond this by taking in another range.
const MAX_REQUEST: u64 = 1024 * 1024;

/// The package, or what the feed says of it, cannot be used. Nothing can be made of what the directory holds.
#[derive(thiserror::Error, Debug)]
#[error("{0}")]
pub struct Invalid(pub String);

/// What a run tells its caller. The `stage` command prints each as a line.
pub enum Report<'a> {
    /// The prepared directory of the update.
    Area(&'a Path),
    /// How much of the tree is built, in percent.
    Progress(i16),
    /// A range of the package that has to be appended to `ranges.bin`: offset and length.
    Need(u64, u64),
    /// The whole package has to be downloaded to `package.nupkg`.
    NeedPackage,
}

/// Builds the tree in `dir` from the whole package. Returns what is in the tree, or `None` when the package has to be
/// downloaded first.
pub fn from_package(dir: &Path, asset: &VelopackAsset, report: &dyn Fn(Report)) -> Result<Option<Vec<Entry>>> {
    let package = dir.join(PACKAGE_NAME);
    let length = fs::metadata(&package).map_or(0, |meta| meta.len());
    if length < asset.Size || length == 0 {
        report(Report::NeedPackage);
        return Ok(None);
    }
    let (sha1, sha256) = calculate_sha1_sha256(&package)?;
    let (expected, actual) = if asset.SHA256.is_empty() {
        (&asset.SHA1, sha1)
    } else {
        (&asset.SHA256, sha256)
    };
    if length != asset.Size || !actual.eq_ignore_ascii_case(expected) {
        return Err(Invalid(format!(
            "The package has {length} bytes and the checksum {actual}, which is not what the feed says."
        ))
        .into());
    }

    let bundle = bundle::load_bundle_from_file(&package).map_err(package_error)?;
    from_bundle(dir, &bundle, &|percent| report(Report::Progress(percent))).map(Some)
}

/// Builds the tree in `dir` from the whole package `bundle`. Returns what is in the tree.
pub fn from_bundle(dir: &Path, bundle: &BundleZip, progress: &dyn Fn(i16)) -> Result<Vec<Entry>> {
    // nothing of an earlier run is taken over
    let part = dir.join(PART);
    for path in files::LISTED.map(|name| dir.join(name)).iter().chain([&part]) {
        delete(path)?;
    }
    extract(bundle, &part, progress)?;
    for name in files::LISTED {
        if part.join(name).exists() {
            // on Windows the rename fails while another process reads a file that was just written
            retry_io(|| fs::rename(part.join(name), dir.join(name)))?;
        }
    }
    files::list(dir)
}

/// Extracts the parts of the tree from a package into `to`.
fn extract(bundle: &BundleZip, to: &Path, progress: &dyn Fn(i16)) -> Result<()> {
    for name in bundle.get_file_names().map_err(package_error)? {
        // older packages have backslashes, and the name of a folder ends with a separator
        let name = name.replace('\\', "/");
        files::check_relative_path(name.strip_suffix('/').unwrap_or(&name)).map_err(|e| Invalid(e.to_string()))?;
    }
    let current = to.join("current");
    #[cfg(target_os = "linux")]
    {
        bundle
            .extract_zip_predicate_to_path_with_progress(|name| name.ends_with(".AppImage"), &current, progress)
            .map_err(package_error)?;
        set_mode(&File::open(&current)?)?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        fs::create_dir_all(&current)?;
        bundle.extract_lib_contents_to_path(&current, progress).map_err(package_error)?;
    }
    #[cfg(windows)]
    {
        let updater = to.join("updater").join("Update.exe");
        bundle
            .extract_zip_predicate_to_path(|name| name.ends_with("Squirrel.exe"), updater)
            .map_err(package_error)?;
        bundle.extract_stubs_to_dir(to.join("stubs")).map_err(package_error)?;
    }
    Ok(())
}

/// What went wrong while a package was read: unless the disk failed, the package is what is wrong. Damaged data is an
/// IO error too, but not one of the system.
pub fn package_error(error: velopack::Error) -> anyhow::Error {
    match error {
        velopack::Error::Io(e) if e.raw_os_error().is_some() => e.into(),
        other => Invalid(other.to_string()).into(),
    }
}

/// A package does not say which files are executable, so all are.
#[cfg(unix)]
fn set_mode(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o755))
}

fn delete(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Deletes what a tree was built from, and what is left of a download.
pub fn clean_up(dir: &Path) {
    for name in [ranges::FILE_NAME, PACKAGE_NAME, PARTIAL_PACKAGE_NAME, PART] {
        if let Err(e) = delete(&dir.join(name)) {
            warn!("Failed to delete '{}' in {:?}: {}", name, dir, e);
        }
    }
}

/// Builds the tree in `dir` from the files of the app installed at `root` and the downloaded ranges of the package.
/// Returns what is in the tree, or `None` when more ranges have to be downloaded first.
pub fn from_ranges(dir: &Path, root: &Path, asset: &VelopackAsset, report: &dyn Fn(Report)) -> Result<Option<Vec<Entry>>> {
    let ranges = Ranges::open(dir)?;
    let Some(index) = read_index(&ranges, asset)? else {
        report(Report::Need(asset.ChunkIndexOffset, asset.ChunkIndexLength));
        return Ok(None);
    };

    let is_missing = |file: &&IndexFile| file.symlink_target.is_none() && !dir.join(tree_path(file)).exists();
    let missing: Vec<&IndexFile> = index.files.iter().filter(is_missing).collect();
    let total: u64 = index.files.iter().map(|file| file.length).sum();
    let to_write: u64 = missing.iter().map(|file| file.length).sum();
    if free_space(dir).is_some_and(|free| free < to_write) {
        let message = format!("The update needs {to_write} more bytes on the disk of {dir:?}.");
        return Err(io::Error::other(message).into());
    }

    let mut builder = Builder::new(dir, root, &index, &ranges, &missing);
    let mut needed = Vec::new();
    let mut written = total - to_write;
    for file in missing {
        let chunks = &index.chunks[file.chunks.clone()];
        let mut absent: Vec<&IndexChunk> = chunks.iter().filter(|chunk| !builder.has(chunk)).collect();
        if absent.is_empty() {
            absent.extend(builder.build(file)?);
        }
        if absent.is_empty() {
            written += file.length;
            report(Report::Progress((written * 100 / total.max(1)) as i16));
        }
        needed.extend(absent.iter().map(|chunk| builder.range_of(chunk)));
    }
    if !needed.is_empty() {
        for (offset, length) in merge(needed) {
            report(Report::Need(offset, length));
        }
        return Ok(None);
    }

    let mut entries = Vec::new();
    for file in &index.files {
        let path = tree_path(file);
        let kind = match &file.symlink_target {
            Some(target) => {
                // the target of a link to a folder ends with a separator in the index
                let target = target.trim_end_matches('/');
                #[cfg(unix)]
                link(&dir.join(&path), target)?;
                Kind::Link { target: target.to_owned() }
            }
            None => Kind::File {
                sha256: file.sha256,
                length: file.length,
            },
        };
        entries.push(Entry { path, kind });
    }
    // as a tree that was extracted is listed
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(Some(entries))
}

/// Reads the chunk index that `asset` points at from the downloaded ranges. `None`: it is not downloaded yet.
fn read_index(ranges: &Ranges, asset: &VelopackAsset) -> Result<Option<ChunkIndex>> {
    let (offset, length) = (asset.ChunkIndexOffset, asset.ChunkIndexLength);
    let is_in_package = offset.checked_add(length).is_some_and(|end| end <= asset.Size);
    if length == 0 || length > MAX_INDEX_LEN || !is_in_package {
        return Err(Invalid("The feed does not say where the chunk index of the package is.".to_owned()).into());
    }
    let Some(bytes) = ranges.copies(offset, length).next().transpose()? else {
        return Ok(None);
    };
    if !to_hex(&Sha256::digest(&bytes)).eq_ignore_ascii_case(&asset.ChunkIndexSHA256) {
        return Err(Invalid("The chunk index of the package is not the one of the feed.".to_owned()).into());
    }
    let index = ChunkIndex::parse(&bytes, asset.Size, PathRules::NATIVE).map_err(|e| Invalid(format!("The chunk index cannot be used: {e:#}")))?;
    // the tree of an AppImage is one file
    if cfg!(target_os = "linux") && !matches!(&index.files[..], [file] if file.symlink_target.is_none()) {
        return Err(Invalid("The chunk index does not list exactly one file, the AppImage.".to_owned()).into());
    }
    Ok(Some(index))
}

/// Where a file of the package is in a prepared directory, relative to it.
fn tree_path(file: &IndexFile) -> String {
    if cfg!(target_os = "linux") {
        return "current".to_owned();
    }
    match file.disposition {
        Disposition::AppFile => format!("current/{}", file.path),
        Disposition::Updater => "updater/Update.exe".to_owned(),
        Disposition::Stub => format!("stubs/{}", stub_name(file)),
    }
}

/// Where the app installed at `root` has a file of the package.
fn installed_path(root: &Path, file: &IndexFile) -> PathBuf {
    if cfg!(target_os = "linux") {
        return root.to_path_buf();
    }
    match file.disposition {
        Disposition::AppFile => store::app_path(root).join(&file.path),
        Disposition::Updater => root.join("Update.exe"),
        Disposition::Stub => root.join(stub_name(file)),
    }
}

/// The name that a stub is installed with.
fn stub_name(file: &IndexFile) -> String {
    file.path.replace(STUB_SUFFIX, ".exe")
}

#[cfg(unix)]
fn link(path: &Path, target: &str) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    std::os::unix::fs::symlink(target, path)
}

/// The bytes that this user can still write on the disk of `path`, if that can be told.
fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(path.as_ptr(), &mut stat) } == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use ::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let path = velopack::wide_strings::string_to_wide(path);
        let mut free = 0u64;
        unsafe { GetDiskFreeSpaceExW(path.as_pcwstr(), Some(&mut free), None, None) }
            .ok()
            .map(|_| free)
    }
}

/// Sorts the needed ranges of the package and joins those that are close to each other into one request.
fn merge(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    ranges.dedup();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (offset, length) in ranges {
        if let Some((start, joined)) = merged.last_mut() {
            let end = (offset + length).max(*start + *joined);
            if offset - *start < *joined + MERGE_GAP && end - *start <= MAX_REQUEST {
                *joined = end - *start;
                continue;
            }
        }
        merged.push((offset, length));
    }
    merged
}

/// A chunk in a file of the installed app.
struct Installed {
    file: usize,
    offset: u64,
}

/// Writes the files of a tree from the chunks that the installed app and the downloaded ranges have.
struct Builder<'a> {
    dir: &'a Path,
    index: &'a ChunkIndex,
    ranges: &'a Ranges,
    /// The first chunk of the index with each content that is needed. Files often share chunks, and one copy is enough.
    first: HashMap<[u8; 32], &'a IndexChunk>,
    /// The files of the installed app that were chunked.
    files: Vec<PathBuf>,
    /// Where the installed app has the needed chunks.
    installed: HashMap<[u8; 32], Installed>,
    /// The file of the installed app that was read last.
    open: Option<(usize, File)>,
}

impl<'a> Builder<'a> {
    /// Chunks the files of the app installed at `root` that the package also has, as the package was chunked, and
    /// notes where the chunks of the `missing` files are.
    fn new(dir: &'a Path, root: &Path, index: &'a ChunkIndex, ranges: &'a Ranges, missing: &[&'a IndexFile]) -> Self {
        let mut first = HashMap::new();
        for chunk in missing.iter().flat_map(|file| &index.chunks[file.chunks.clone()]) {
            first.entry(chunk.sha256).or_insert(chunk);
        }
        let mut files = Vec::new();
        let mut installed = HashMap::new();
        // nothing is chunked when nothing is needed
        let reusable = index.files.iter().filter(|file| file.symlink_target.is_none() && !first.is_empty());
        for path in reusable.map(|file| installed_path(root, file)) {
            let mut offset = 0;
            let chunked = File::open(&path).and_then(|opened| {
                cdc::split(opened, &index.cdc, |chunk| {
                    let hash: [u8; 32] = Sha256::digest(chunk).into();
                    if first.contains_key(&hash) {
                        installed.entry(hash).or_insert(Installed { file: files.len(), offset });
                    }
                    offset += chunk.len() as u64;
                })
            });
            // a file that is not there, or that the running app has locked, is simply not used
            if let Err(e) = chunked {
                debug!("{:?} is not used for the update: {}", path, e);
            }
            files.push(path);
        }
        Builder {
            dir,
            index,
            ranges,
            first,
            files,
            installed,
            open: None,
        }
    }

    /// The range of the package that the content of `chunk` is downloaded from.
    fn range_of(&self, chunk: &IndexChunk) -> (u64, u64) {
        let first = self.first[&chunk.sha256];
        (first.packed_offset, first.packed_length as u64)
    }

    /// Whether the content of `chunk` is in the installed app or downloaded, as far as can be told without reading it.
    fn has(&self, chunk: &IndexChunk) -> bool {
        let (offset, length) = self.range_of(chunk);
        self.installed.contains_key(&chunk.sha256) || self.ranges.has(offset, length)
    }

    /// The content of `chunk`, or `None` when no copy of it is right: an installed file can change after it was
    /// chunked, and a downloaded range can be damaged.
    fn read(&mut self, chunk: &IndexChunk) -> Result<Option<Vec<u8>>> {
        if let Some(bytes) = self.read_installed(chunk) {
            return Ok(Some(bytes));
        }
        let first = self.first[&chunk.sha256];
        for packed in self.ranges.copies(first.packed_offset, first.packed_length as u64) {
            if let Some(bytes) = decode_chunk(&packed?, first) {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    fn read_installed(&mut self, chunk: &IndexChunk) -> Option<Vec<u8>> {
        let place = self.installed.get(&chunk.sha256)?;
        if !matches!(&self.open, Some((file, _)) if *file == place.file) {
            self.open = Some((place.file, File::open(&self.files[place.file]).ok()?));
        }
        let (_, file) = self.open.as_mut()?;
        let mut bytes = vec![0u8; chunk.length as usize];
        file.seek(SeekFrom::Start(place.offset)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        (Sha256::digest(&bytes)[..] == chunk.sha256).then_some(bytes)
    }

    /// Writes `file` from its chunks and moves it into the tree. Returns the chunks that stopped it: those whose
    /// content turned out not to be there.
    fn build(&mut self, file: &'a IndexFile) -> Result<Vec<&'a IndexChunk>> {
        let part = self.dir.join(PART);
        fs::create_dir_all(&part)?;
        let part = part.join("file");
        let mut written = File::create(&part)?;
        let mut hasher = Sha256::new();
        let index = self.index;
        let mut absent = Vec::new();
        for chunk in &index.chunks[file.chunks.clone()] {
            match self.read(chunk)? {
                Some(bytes) if absent.is_empty() => {
                    written.write_all(&bytes)?;
                    hasher.update(&bytes);
                }
                Some(_) => {}
                None => absent.push(chunk),
            }
        }
        if !absent.is_empty() {
            return Ok(absent);
        }
        if hasher.finalize()[..] != file.sha256 {
            return Err(Invalid(format!("The chunks of '{}' are not its content.", file.path)).into());
        }
        #[cfg(unix)]
        set_mode(&written)?;
        written.sync_all()?;
        drop(written);

        let target = self.dir.join(tree_path(file));
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        retry_io(|| fs::rename(&part, &target))?;
        failpoint::hit("file-staged");
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needed_ranges_that_are_close_become_one_request() {
        const KB: u64 = 1024;
        // in any order, and one range more than once
        let ranges = vec![(500 * KB, 10 * KB), (0, 10 * KB), (41 * KB, KB), (500 * KB, 10 * KB), (10 * KB, 5 * KB)];
        assert_eq!(merge(ranges), [(0, 42 * KB), (500 * KB, 10 * KB)]);
        // exactly the gap is too far
        assert_eq!(merge(vec![(0, KB), (33 * KB, KB)]), [(0, KB), (33 * KB, KB)]);
        assert_eq!(merge(vec![(0, KB), (33 * KB - 1, KB)]), [(0, 34 * KB - 1)]);
        // a request stays within its limit, but one range can be larger
        assert_eq!(merge(vec![(0, 1000 * KB), (1000 * KB, 24 * KB)]), [(0, 1024 * KB)]);
        assert_eq!(merge(vec![(0, 1000 * KB), (1000 * KB, 25 * KB)]), [(0, 1000 * KB), (1000 * KB, 25 * KB)]);
        assert_eq!(
            merge(vec![(0, 3000 * KB), (3000 * KB, KB), (0, 3000 * KB)]),
            [(0, 3000 * KB), (3000 * KB, KB)]
        );
        assert!(merge(Vec::new()).is_empty());
    }
}
