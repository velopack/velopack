//! Packs an app the way vpk does: a zip whose files are deflated chunk by chunk or stored, with the chunk index as
//! its last entry. Everything is laid out for the OS that the tests run on.

use super::manifest_of;
use flate2::{Compress, Compression, Crc, FlushCompress};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use velopack::misc::to_hex;
use velopack::VelopackAsset;
use velopack_bins::delta::cdc::{split, CdcParams};

/// Small chunks, so that small files have many.
pub const CDC: CdcParams = CdcParams {
    min: 4 * 1024,
    avg: 8 * 1024,
    max: 16 * 1024,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    File(Vec<u8>),
    /// A link with its target as the package has it: with `/` at the end if it is a folder.
    Link(String),
}

/// The files and links of an app by their paths in the package.
pub type Tree = BTreeMap<String, Item>;

pub struct Package {
    pub bytes: Vec<u8>,
    pub asset: VelopackAsset,
}

/// Deterministic random numbers (SplitMix64).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    /// Bytes that deflate well in one case of two.
    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        let mask = if self.below(2) == 0 {
            0xFF
        } else {
            0x07
        };
        (0..len).map(|_| self.next() as u8 & mask).collect()
    }
}

/// The name of the app at a root in the layout of this OS.
fn app_name(app_id: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{app_id}.app")
    } else if cfg!(target_os = "linux") {
        format!("{app_id}.AppImage")
    } else {
        app_id.to_owned()
    }
}

/// The root of the app with the given id that is, or will be, installed in `folder`.
pub fn root_of(folder: &Path, app_id: &str) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    velopack::store::resolve_root(folder).join(app_name(app_id))
}

/// A random app of the given version as its package has it: the files that every app has on this OS, and `files`
/// more.
pub fn random_tree(rng: &mut Rng, app_id: &str, version: &str, files: usize) -> Tree {
    let mut tree = Tree::new();
    if cfg!(target_os = "linux") {
        // an AppImage: one file that holds everything
        let parts: Vec<Vec<u8>> = (0..files + 1).map(|_| random_content(rng)).collect();
        tree.insert(app_name(app_id), Item::File(parts.concat()));
        return tree;
    }
    let manifest = Item::File(manifest_of(app_id, version).into_bytes());
    let folder = if cfg!(target_os = "macos") {
        tree.insert("Contents/MacOS/sq.version".to_owned(), Item::Link("../Resources/sq.version".to_owned()));
        tree.insert("Contents/Resources/sq.version".to_owned(), manifest);
        tree.insert("Contents/MacOS/UpdateMac".to_owned(), Item::File(rng.bytes(30_000)));
        tree.insert(format!("Contents/MacOS/{app_id}"), Item::File(random_content(rng)));
        tree.insert(
            "Contents/Frameworks/Lib.framework/Versions/A/Lib".to_owned(),
            Item::File(random_content(rng)),
        );
        tree.insert(
            "Contents/Frameworks/Lib.framework/Versions/Current".to_owned(),
            Item::Link("A/".to_owned()),
        );
        tree.insert(
            "Contents/Frameworks/Lib.framework/Lib".to_owned(),
            Item::Link("Versions/Current/Lib".to_owned()),
        );
        "Contents/Resources/"
    } else {
        tree.insert("sq.version".to_owned(), manifest);
        tree.insert("Squirrel.exe".to_owned(), Item::File(rng.bytes(30_000)));
        tree.insert(format!("{app_id}_ExecutionStub.exe"), Item::File(rng.bytes(9_000)));
        tree.insert(format!("{app_id}.exe"), Item::File(random_content(rng)));
        ""
    };
    for number in 0..files {
        let sub = ["", "data/", "data/deep er/"][rng.below(3)];
        tree.insert(format!("{folder}{sub}file {number}.bin"), Item::File(random_content(rng)));
    }
    tree.insert(format!("{folder}empty.txt"), Item::File(Vec::new()));
    tree
}

fn random_content(rng: &mut Rng) -> Vec<u8> {
    let len = [300, 5_000, 20_000, 70_000][rng.below(4)] + rng.below(10_000);
    rng.bytes(len)
}

/// The next version of an app: some files are as they were, some are changed in a few places, renamed, gone or new.
pub fn next_version(rng: &mut Rng, app_id: &str, version: &str, tree: &Tree) -> Tree {
    let fresh = random_tree(rng, app_id, version, 2);
    if cfg!(target_os = "linux") {
        let name = app_name(app_id);
        let (Item::File(old), Item::File(new)) = (&tree[&name], &fresh[&name]) else {
            unreachable!()
        };
        return Tree::from([(name, Item::File([edit(rng, old.clone()), new.clone()].concat()))]);
    }
    let mut next = Tree::new();
    for (path, item) in tree {
        let is_extra = path.contains("file ");
        match (item, rng.below(6)) {
            (Item::File(content), 0) => next.insert(path.clone(), Item::File(edit(rng, content.clone()))),
            (item, 1) => next.insert(path.replace("file ", "renamed "), item.clone()),
            (_, 2) if is_extra => None,
            (item, _) => next.insert(path.clone(), item.clone()),
        };
    }
    // the manifest of the version, and what is new in it
    next.extend(
        fresh
            .into_iter()
            .filter(|(path, _)| path.contains("file ") || path.ends_with("sq.version")),
    );
    next
}

/// Changes a few places of `content`: bytes are inserted, removed or overwritten.
fn edit(rng: &mut Rng, mut content: Vec<u8>) -> Vec<u8> {
    for _ in 0..3 {
        let at = rng.below(content.len() + 1);
        let len = rng.below(200).min(content.len() - at);
        match rng.below(3) {
            0 => drop(content.splice(at..at, rng.bytes(len))),
            1 => drop(content.drain(at..at + len)),
            _ => content[at..at + len].copy_from_slice(&rng.bytes(len)),
        }
    }
    content
}

/// Where the file of a package with the given path is: in a prepared directory, relative to it, or in the installed
/// app, relative to the folder of its root.
pub fn place(app_id: &str, path: &str, prepared: bool) -> String {
    let (app, updater, stubs) = if prepared {
        ("current".to_owned(), "updater/".to_owned(), "stubs/".to_owned())
    } else if cfg!(windows) {
        (format!("{app_id}/current"), format!("{app_id}/"), format!("{app_id}/"))
    } else {
        (app_name(app_id), String::new(), String::new())
    };
    if cfg!(target_os = "linux") {
        app
    } else if cfg!(target_os = "macos") {
        format!("{app}/{path}")
    } else if path == "Squirrel.exe" {
        format!("{updater}Update.exe")
    } else if let Some(name) = path.strip_suffix("_ExecutionStub.exe") {
        format!("{stubs}{name}.exe")
    } else {
        format!("{app}/{path}")
    }
}

/// The tree by the places of its files (see [`place`]), with links as they are on disk.
pub fn placed(app_id: &str, tree: &Tree, prepared: bool) -> Tree {
    let on_disk = |item: &Item| match item {
        Item::Link(target) => Item::Link(target.trim_end_matches('/').to_owned()),
        file => file.clone(),
    };
    tree.iter().map(|(path, item)| (place(app_id, path, prepared), on_disk(item))).collect()
}

/// Writes the files and links of `tree` below `folder`.
pub fn write_tree(folder: &Path, tree: &Tree) {
    for (path, item) in tree {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match item {
            Item::File(content) => fs::write(path, content).unwrap(),
            #[cfg(unix)]
            Item::Link(target) => std::os::unix::fs::symlink(target, path).unwrap(),
            #[cfg(windows)]
            Item::Link(_) => unreachable!("a Windows app has no links"),
        }
    }
}

/// Reads the files and links that are in `names` of `folder`, by their paths relative to it.
pub fn read_tree(folder: &Path, names: &[&str]) -> Tree {
    let mut tree = Tree::new();
    for name in names {
        for entry in walkdir::WalkDir::new(folder.join(name)).into_iter().flatten() {
            let relative: Vec<_> = entry
                .path()
                .strip_prefix(folder)
                .unwrap()
                .iter()
                .map(|part| part.to_string_lossy())
                .collect();
            if entry.file_type().is_symlink() {
                let target = fs::read_link(entry.path()).unwrap();
                tree.insert(relative.join("/"), Item::Link(target.to_string_lossy().into_owned()));
            } else if entry.file_type().is_file() {
                tree.insert(relative.join("/"), Item::File(fs::read(entry.path()).unwrap()));
            }
        }
    }
    tree
}

/// Installs the app with the given `tree` in `folder` and returns its root.
pub fn install(folder: &Path, app_id: &str, tree: &Tree) -> PathBuf {
    let root = root_of(folder, app_id);
    write_tree(root.parent().unwrap(), &placed(app_id, tree, false));
    root
}

fn put(to: &mut Vec<u8>, values: &[&[u8]]) {
    values.iter().for_each(|value| to.extend_from_slice(value));
}

/// A chunk as vpk deflates it: a stream of its own that is flushed and not ended.
fn deflate(chunk: &[u8]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(chunk.len() + chunk.len() / 8 + 64);
    let mut compress = Compress::new(Compression::fast(), false);
    compress.compress_vec(chunk, &mut packed, FlushCompress::Sync).unwrap();
    assert_eq!(compress.total_in(), chunk.len() as u64);
    packed
}

/// Writes a zip whose entries hold exactly the given bytes.
#[derive(Default)]
pub struct Zip {
    bytes: Vec<u8>,
    directory: Vec<u8>,
    entries: u16,
}

impl Zip {
    /// Adds an entry and returns the offset of its data.
    pub fn add(&mut self, name: &str, method: u16, data: &[u8], content: &[u8]) -> u64 {
        let mut crc = Crc::new();
        crc.update(content);
        let header_offset = self.bytes.len() as u32;
        let fields = [
            &20u16.to_le_bytes()[..],
            &0x0800u16.to_le_bytes(),
            &method.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0x21u16.to_le_bytes(),
            &crc.sum().to_le_bytes(),
            &(data.len() as u32).to_le_bytes(),
            &(content.len() as u32).to_le_bytes(),
            &(name.len() as u16).to_le_bytes(),
            &0u16.to_le_bytes(),
        ]
        .concat();
        put(&mut self.bytes, &[b"PK\x03\x04", &fields, name.as_bytes()]);
        let data_offset = self.bytes.len() as u64;
        put(&mut self.bytes, &[data]);
        put(
            &mut self.directory,
            &[
                b"PK\x01\x02",
                &20u16.to_le_bytes(),
                &fields,
                &[0u8; 10],
                &header_offset.to_le_bytes(),
                name.as_bytes(),
            ],
        );
        self.entries += 1;
        data_offset
    }

    pub fn finish(mut self) -> Vec<u8> {
        let (offset, length) = (self.bytes.len() as u32, self.directory.len() as u32);
        let count = self.entries.to_le_bytes();
        let end = [&[0u8; 4][..], &count, &count, &length.to_le_bytes(), &offset.to_le_bytes(), &[0u8; 2]].concat();
        put(&mut self.bytes, &[&self.directory, b"PK\x05\x06", &end]);
        self.bytes
    }
}

/// Writes a chunk index as vpk does. It checks nothing, so a test can also write one that has to be rejected.
#[derive(Default)]
pub struct IndexWriter {
    strings: Vec<u8>,
    files: Vec<u8>,
    chunks: Vec<u8>,
    entries: Vec<u8>,
    ranges: Vec<u8>,
    file_count: u32,
    chunk_count: u32,
}

impl IndexWriter {
    /// Adds a file whose chunks, given with their packed lengths, lie from `offset` in the package.
    pub fn add_file(&mut self, path: &str, disposition: u8, content: &[u8], chunks: &[(&[u8], u32)], deflated: bool, offset: u64) {
        let mut next = offset;
        for (chunk, packed_length) in chunks {
            put(&mut self.chunks, &[&(chunk.len() as u32).to_le_bytes(), &Sha256::digest(chunk)]);
            put(&mut self.ranges, &[&next.to_le_bytes(), &packed_length.to_le_bytes()]);
            next += *packed_length as u64;
        }
        if chunks.is_empty() {
            put(&mut self.entries, &[&[0u8; 24]]);
        } else {
            // a deflated entry ends with an empty block
            let (method, end) = if deflated {
                (8u64, next + 2)
            } else {
                (0, next)
            };
            put(
                &mut self.entries,
                &[&method.to_le_bytes(), &offset.to_le_bytes(), &(end - offset).to_le_bytes()],
            );
        }
        self.add(path, "", [disposition, 0], content, chunks.len() as u32);
    }

    pub fn add_link(&mut self, path: &str, target: &str) {
        put(&mut self.entries, &[&[0u8; 24]]);
        self.add(path, target, [0, 1], target.as_bytes(), 0);
    }

    fn add(&mut self, path: &str, target: &str, disposition_and_kind: [u8; 2], content: &[u8], chunk_count: u32) {
        let first_chunk = if chunk_count == 0 {
            0
        } else {
            self.chunk_count
        };
        let path_offset = self.strings.len() as u32;
        put(
            &mut self.files,
            &[
                &path_offset.to_le_bytes(),
                &(path.len() as u16).to_le_bytes(),
                &disposition_and_kind,
                &(content.len() as u64).to_le_bytes(),
                &first_chunk.to_le_bytes(),
                &chunk_count.to_le_bytes(),
                &(path_offset + path.len() as u32).to_le_bytes(),
                &(target.len() as u16).to_le_bytes(),
                &[0u8; 2],
                &Sha256::digest(content),
            ],
        );
        put(&mut self.strings, &[path.as_bytes(), target.as_bytes()]);
        self.file_count += 1;
        self.chunk_count += chunk_count;
    }

    pub fn finish(self, cdc: &CdcParams) -> Vec<u8> {
        let counts = [self.file_count.to_le_bytes(), self.chunk_count.to_le_bytes()].concat();
        let cdc = [cdc.min, cdc.avg, cdc.max].map(|value| (value as u32).to_le_bytes()).concat();
        let mut index = Vec::new();
        put(
            &mut index,
            &[
                b"VPKA",
                &[1, 0, 1, 1],
                &[0u8; 4],
                &cdc,
                &counts,
                &(self.strings.len() as u32).to_le_bytes(),
                &[0u8; 12],
                &self.strings,
                &self.files,
                &self.chunks,
            ],
        );
        put(&mut index, &[b"VPKB", &[1, 0, 0, 0], &counts, &self.entries, &self.ranges]);
        index
    }
}

/// Packs `tree` as the given version of an app. Returns the package and what the feed says of it.
pub fn pack(app_id: &str, version: &str, tree: &Tree) -> Package {
    pack_with(app_id, version, tree, |_| {})
}

/// Packs `tree`, with a chunk index that `change` got to edit before it was written. A package whose index was
/// emptied has none, like one of an older vpk.
pub fn pack_with(app_id: &str, version: &str, tree: &Tree, change: impl FnOnce(&mut Vec<u8>)) -> Package {
    let mut zip = Zip::default();
    let manifest = manifest_of(app_id, version);
    zip.add(&format!("{app_id}.nuspec"), 0, manifest.as_bytes(), manifest.as_bytes());

    let mut index = IndexWriter::default();
    for (path, item) in tree {
        let name = format!("lib/app/{path}");
        let content = match item {
            Item::File(content) => content,
            Item::Link(target) => {
                zip.add(&format!("{name}.__symlink"), 0, target.as_bytes(), target.as_bytes());
                index.add_link(path, target);
                continue;
            }
        };
        let disposition = match path.as_str() {
            _ if !cfg!(windows) => 0,
            "Squirrel.exe" => 1,
            path if path.ends_with("_ExecutionStub.exe") => 2,
            _ => 0,
        };
        let mut pieces: Vec<&[u8]> = Vec::new();
        let mut rest = &content[..];
        split(&content[..], &CDC, |chunk| {
            let (piece, tail) = rest.split_at(chunk.len());
            pieces.push(piece);
            rest = tail;
        })
        .unwrap();
        let mut data: Vec<Vec<u8>> = pieces.iter().map(|piece| deflate(piece)).collect();
        let is_smaller = data.iter().map(Vec::len).sum::<usize>() + 2 < content.len();
        if !is_smaller {
            data = pieces.iter().map(|piece| piece.to_vec()).collect();
        }
        let chunks: Vec<(&[u8], u32)> = pieces.iter().zip(&data).map(|(piece, packed)| (*piece, packed.len() as u32)).collect();
        if is_smaller {
            data.push(vec![3, 0]);
        }
        let offset = zip.add(&name, if is_smaller { 8 } else { 0 }, &data.concat(), content);
        index.add_file(path, disposition, content, &chunks, is_smaller, offset);
    }
    let mut index = index.finish(&CDC);
    change(&mut index);

    let index_offset = if index.is_empty() {
        0
    } else {
        zip.add("package/velopack/chunks.idx", 0, &index, &index)
    };
    let bytes = zip.finish();
    let asset = VelopackAsset {
        ChunkIndexOffset: index_offset,
        ChunkIndexLength: index.len() as u64,
        ChunkIndexSHA256: if index.is_empty() {
            String::new()
        } else {
            to_hex(&Sha256::digest(&index))
        },
        ..asset_of(app_id, version, &bytes)
    };
    Package { bytes, asset }
}

/// What the feed says of a package that has no chunk index.
pub fn asset_of(app_id: &str, version: &str, package: &[u8]) -> VelopackAsset {
    VelopackAsset {
        PackageId: app_id.to_owned(),
        Version: version.to_owned(),
        Type: "Full".to_owned(),
        FileName: format!("{app_id}-{version}-full.nupkg"),
        SHA256: to_hex(&Sha256::digest(package)),
        Size: package.len() as u64,
        ..Default::default()
    }
}
