//! Reader of the chunk index, the last entry of a package. It lists the files of the app, the chunks they are made
//! of, and where in the package each chunk lies. Every rule is checked here, so the paths and ranges of a parsed index
//! can be used as they are. A package whose index breaks a rule can still be installed from a whole download.

use super::cdc::CdcParams;
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashSet;
use std::ops::Range;

/// The largest index vpk writes.
pub const MAX_INDEX_LEN: u64 = 64 * 1024 * 1024;

const FORMAT_VERSION: u16 = 1;
const HASH_SHA256: u8 = 1;
const CDC_FASTCDC_GEAR_V1: u8 = 1;
const CDC_MIN_LIMIT: usize = 4 * 1024;
const CDC_MAX_LIMIT: usize = 4 * 1024 * 1024;
const METHOD_STORED: u8 = 0;
const METHOD_DEFLATE: u8 = 8;
/// Length of the empty final block after the last chunk of a deflated file.
const DEFLATE_END_LEN: u64 = 2;

const MAX_PATH_LEN: usize = 1024;
const MAX_SEGMENT_LEN: usize = 255;
const UPDATER_PATH: &str = "Squirrel.exe";
/// What the name of a stub ends with in a package. It is installed as `<name>.exe`.
pub const STUB_SUFFIX: &str = "_ExecutionStub.exe";
const RESERVED_NAMES: [&str; 24] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3",
    "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The rules for the paths of an index, which are those of the OS its package targets.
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

/// Where a file is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    /// In the app: `current` on Windows, the bundle on macOS, the AppImage on Linux.
    AppFile,
    /// Windows: `Update.exe`, called `Squirrel.exe` in the package.
    Updater,
    /// Windows: a launcher next to `Update.exe`, called `<name>_ExecutionStub.exe` in the package.
    Stub,
}

/// A file or symlink of the package.
#[derive(Clone, Debug)]
pub struct IndexFile {
    /// Relative path with `/` separators.
    pub path: String,
    pub disposition: Disposition,
    pub length: u64,
    pub sha256: [u8; 32],
    /// The file's chunks, as indexes into [`ChunkIndex::chunks`]. Empty for an empty file and a symlink.
    pub chunks: Range<usize>,
    /// The target of a symlink; None for a file.
    pub symlink_target: Option<String>,
}

/// A piece of a file, and the range of the package it can be decoded from.
#[derive(Clone, Debug)]
pub struct IndexChunk {
    pub length: u32,
    pub sha256: [u8; 32],
    pub packed_offset: u64,
    pub packed_length: u32,
    pub deflated: bool,
}

#[derive(Debug)]
pub struct ChunkIndex {
    pub cdc: CdcParams,
    /// In ascending order of path.
    pub files: Vec<IndexFile>,
    pub chunks: Vec<IndexChunk>,
}

/// Reads little-endian values from the front of a slice.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        ensure!(self.0.len() >= len, "the index is truncated");
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.bytes(N)?.try_into()?)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
}

impl ChunkIndex {
    /// Parses the index of a package that is `package_len` bytes long.
    pub fn parse(data: &[u8], package_len: u64, rules: PathRules) -> Result<ChunkIndex> {
        ensure!(data.len() as u64 <= MAX_INDEX_LEN, "the index is larger than {} bytes", MAX_INDEX_LEN);
        let mut r = Reader(data);

        ensure!(r.bytes(4)? == b"VPKA", "not a chunk index");
        let version = r.u16()?;
        ensure!(version == FORMAT_VERSION, "unknown format version {}", version);
        ensure!(r.u8()? == HASH_SHA256, "unknown hash algorithm");
        ensure!(r.u8()? == CDC_FASTCDC_GEAR_V1, "unknown chunking algorithm");
        r.u32()?; // reserved
        let cdc = CdcParams {
            min: r.u32()? as usize,
            avg: r.u32()? as usize,
            max: r.u32()? as usize,
        };
        ensure!(
            CDC_MIN_LIMIT <= cdc.min && cdc.min < cdc.avg && cdc.avg < cdc.max && cdc.max <= CDC_MAX_LIMIT,
            "unusable chunking parameters {:?}",
            cdc
        );
        let file_count = r.u32()? as usize;
        let chunk_count = r.u32()? as usize;
        let strings_len = r.u32()? as usize;
        r.bytes(12)?; // reserved

        let strings = r.bytes(strings_len)?;
        let string = |offset: u32, len: u16| -> Result<String> {
            let bytes = strings
                .get(offset as usize..)
                .and_then(|s| s.get(..len as usize))
                .context("a string is outside the index")?;
            Ok(std::str::from_utf8(bytes)?.to_string())
        };

        let mut files: Vec<IndexFile> = Vec::new();
        let mut next_chunk = 0;
        for _ in 0..file_count {
            let path = string(r.u32()?, r.u16()?)?;
            let disposition = match r.u8()? {
                0 => Disposition::AppFile,
                1 => Disposition::Updater,
                2 => Disposition::Stub,
                other => bail!("'{}' has unknown disposition {}", path, other),
            };
            let kind = r.u8()?;
            let length = r.u64()?;
            let first_chunk = r.u32()? as usize;
            let own_chunks = r.u32()? as usize;
            let target = string(r.u32()?, r.u16()?)?;
            r.u16()?; // mode, unused
            let symlink_target = match kind {
                0 if target.is_empty() => None,
                1 if own_chunks == 0 && length == target.len() as u64 => Some(target),
                _ => bail!("'{}' has unknown kind {} or does not match it", path, kind),
            };
            ensure!(own_chunks <= chunk_count - next_chunk, "the chunks of '{}' are outside the index", path);
            let expected_first = if own_chunks == 0 {
                0
            } else {
                next_chunk
            };
            ensure!(first_chunk == expected_first, "the chunks of '{}' are not in file order", path);
            let chunks = next_chunk..next_chunk + own_chunks;
            next_chunk = chunks.end;
            files.push(IndexFile {
                path,
                disposition,
                length,
                sha256: r.array()?,
                chunks,
                symlink_target,
            });
        }
        ensure!(next_chunk == chunk_count, "the files have {} chunks, not {}", next_chunk, chunk_count);

        let mut chunks: Vec<IndexChunk> = Vec::new();
        for i in 0..chunk_count {
            let length = r.u32()?;
            ensure!(length > 0 && length as usize <= cdc.max, "chunk {} has length {}", i, length);
            chunks.push(IndexChunk {
                length,
                sha256: r.array()?,
                packed_offset: 0,
                packed_length: 0,
                deflated: false,
            });
        }

        ensure!(r.bytes(4)? == b"VPKB", "the transport map is missing");
        ensure!(r.u16()? == FORMAT_VERSION, "unknown transport map version");
        r.u16()?; // reserved
        ensure!(
            r.u32()? as usize == file_count && r.u32()? as usize == chunk_count,
            "the transport map does not match the content map"
        );
        let mut entries = Vec::new();
        for _ in 0..file_count {
            let method = r.u8()?;
            r.bytes(7)?; // reserved
            entries.push((method, r.u64()?, r.u64()?));
        }
        for chunk in &mut chunks {
            chunk.packed_offset = r.u64()?;
            chunk.packed_length = r.u32()?;
        }
        ensure!(r.0.is_empty(), "the index has trailing bytes");

        for (file, (method, data_offset, packed_size)) in files.iter().zip(entries) {
            set_transport(file, &mut chunks[file.chunks.clone()], method, data_offset, packed_size, package_len)
                .with_context(|| format!("invalid package ranges for '{}'", file.path))?;
        }
        check_files(&files, rules)?;
        Ok(ChunkIndex { cdc, files, chunks })
    }
}

/// Checks that `chunks` are the whole content of `file` and cover its zip entry without a gap.
fn set_transport(file: &IndexFile, chunks: &mut [IndexChunk], method: u8, data_offset: u64, packed_size: u64, package_len: u64) -> Result<()> {
    if file.symlink_target.is_none() {
        let length: u64 = chunks.iter().map(|c| c.length as u64).sum();
        ensure!(length == file.length, "the chunks have {} bytes, not {}", length, file.length);
    }
    if chunks.is_empty() {
        ensure!(method == 0 && data_offset == 0 && packed_size == 0, "ranges of an entry without data");
        return Ok(());
    }

    ensure!(
        method == METHOD_STORED || method == METHOD_DEFLATE,
        "unknown compression method {}",
        method
    );
    let end = data_offset
        .checked_add(packed_size)
        .filter(|end| *end <= package_len)
        .context("outside the package")?;
    let mut next = data_offset;
    for chunk in chunks {
        chunk.deflated = method == METHOD_DEFLATE;
        ensure!(chunk.packed_offset == next && chunk.packed_length > 0, "the chunks are not contiguous");
        ensure!(
            chunk.deflated || chunk.packed_length == chunk.length,
            "a stored chunk has another length in the package"
        );
        next = next.checked_add(chunk.packed_length as u64).context("outside the package")?;
    }
    let tail = if method == METHOD_DEFLATE {
        DEFLATE_END_LEN
    } else {
        0
    };
    ensure!(next.checked_add(tail) == Some(end), "the chunks do not cover the entry");
    Ok(())
}

fn check_files(files: &[IndexFile], rules: PathRules) -> Result<()> {
    ensure!(files.windows(2).all(|w| w[0].path < w[1].path), "the paths are not in ascending order");

    let mut seen = HashSet::new();
    for file in files {
        check_path(&file.path, rules)?;
        // NTFS is not case-sensitive
        let key = if rules == PathRules::Windows {
            file.path.to_ascii_lowercase()
        } else {
            file.path.clone()
        };
        ensure!(seen.insert(key), "'{}' differs from another path only by case", file.path);

        if let Some(target) = &file.symlink_target {
            ensure!(
                rules == PathRules::Unix,
                "'{}' is a symlink, which Windows packages do not have",
                file.path
            );
            check_symlink_target(&file.path, target)?;
        }
        let expected = if rules == PathRules::Windows {
            windows_disposition(&file.path)?
        } else {
            Disposition::AppFile
        };
        ensure!(file.disposition == expected, "'{}' has the wrong disposition", file.path);
    }

    for path in &seen {
        for (i, _) in path.match_indices('/') {
            ensure!(!seen.contains(&path[..i]), "'{}' is a file and a directory", &path[..i]);
        }
    }
    let has_updater = files.iter().any(|f| f.disposition == Disposition::Updater);
    ensure!(has_updater == (rules == PathRules::Windows), "the package does not have its updater");
    Ok(())
}

/// Extracting a whole package recognises the updater and the stubs by these suffixes, so no other file may have one.
fn windows_disposition(path: &str) -> Result<Disposition> {
    if path.ends_with(UPDATER_PATH) {
        ensure!(path == UPDATER_PATH, "'{}' would be taken for the updater", path);
        Ok(Disposition::Updater)
    } else if path.ends_with(STUB_SUFFIX) {
        ensure!(!path.contains('/') && path != STUB_SUFFIX, "'{}' would be taken for a stub", path);
        Ok(Disposition::Stub)
    } else {
        Ok(Disposition::AppFile)
    }
}

fn check_path(path: &str, rules: PathRules) -> Result<()> {
    ensure!(path.len() <= MAX_PATH_LEN, "the path '{}' is too long", path);
    for segment in path.split('/') {
        ensure!(
            !matches!(segment, "" | "." | ".."),
            "the path '{}' has an empty, '.' or '..' segment",
            path
        );
        check_segment(segment, rules)?;
    }
    Ok(())
}

/// A target must be relative and, joined to the directory of the link as text, stay inside the package.
fn check_symlink_target(link: &str, target: &str) -> Result<()> {
    ensure!(target.len() <= MAX_PATH_LEN, "the target of '{}' is too long", link);
    let mut depth = link.matches('/').count();
    // a link to a directory ends in '/'
    for segment in target.strip_suffix('/').unwrap_or(target).split('/') {
        match segment {
            "" => bail!("the target '{}' of '{}' is absolute or has an empty segment", target, link),
            "." => {}
            ".." => {
                depth = depth
                    .checked_sub(1)
                    .with_context(|| format!("the target '{}' of '{}' is outside the package", target, link))?
            }
            _ => {
                check_segment(segment, PathRules::Unix)?;
                depth += 1;
            }
        }
    }
    Ok(())
}

fn check_segment(segment: &str, rules: PathRules) -> Result<()> {
    if rules == PathRules::Unix {
        ensure!(!segment.contains('\0'), "the name '{}' contains NUL", segment);
        ensure!(segment.len() <= MAX_SEGMENT_LEN, "the name '{}' is too long", segment);
        return Ok(());
    }

    let illegal = |c: char| c.is_ascii_control() || r#"\:*?"<>|"#.contains(c);
    ensure!(!segment.contains(illegal), "the name '{}' contains an illegal character", segment);
    ensure!(!segment.ends_with(['.', ' ']), "the name '{}' ends with '.' or space", segment);
    // UTF-16 code units, the unit NTFS limits a name to
    ensure!(segment.encode_utf16().count() <= MAX_SEGMENT_LEN, "the name '{}' is too long", segment);
    let stem = segment.split('.').next().unwrap_or_default();
    ensure!(
        !RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem)),
        "the name '{}' is reserved",
        segment
    );
    Ok(())
}
