mod common;

use common::package::{IndexWriter, Rng};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use velopack::names::PathRules;
use velopack_bins::delta::cdc::{split, CdcParams};
use velopack_bins::delta::index::{ChunkIndex, Disposition, MAX_INDEX_LEN};
use velopack_bins::delta::inflate::decode_chunk;
use PathRules::{Unix, Windows};

fn fixtures() -> PathBuf {
    common::find_fixtures().join("chunk-index")
}

fn chunk_lengths(data: impl Read, params: &CdcParams) -> Vec<usize> {
    let mut lengths = Vec::new();
    split(data, params, |chunk| lengths.push(chunk.len())).unwrap();
    lengths
}

fn random_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut bytes: Vec<u8> = (0..len.div_ceil(8)).flat_map(|_| rng.next().to_le_bytes()).collect();
    bytes.truncate(len);
    bytes
}

/// Returns at most 1000 bytes per read.
struct SmallReads<'a>(&'a [u8]);

impl Read for SmallReads<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let len = buf.len().min(1000);
        self.0.read(&mut buf[..len])
    }
}

#[test]
fn cdc_matches_the_vectors_of_vpk() {
    let doc: Value = serde_json::from_slice(&fs::read(fixtures().join("cdc_vectors.json")).unwrap()).unwrap();
    let number = |v: &Value| v.as_u64().unwrap() as usize;
    let params = CdcParams {
        min: number(&doc["params"]["min"]),
        avg: number(&doc["params"]["avg"]),
        max: number(&doc["params"]["max"]),
    };
    let vectors = doc["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 3);
    for v in vectors {
        let size = number(&v["size"]);
        let data = if v["base"].is_string() {
            assert_eq!(v["base"], vectors[0]["name"]);
            let insert_len = number(&v["insert_length"]);
            let mut data = random_bytes(vectors[0]["seed"].as_u64().unwrap(), size - insert_len);
            let at = number(&v["insert_offset"]);
            data.splice(at..at, random_bytes(v["insert_seed"].as_u64().unwrap(), insert_len));
            data
        } else if let Some(seed) = v["seed"].as_u64() {
            random_bytes(seed, size)
        } else {
            vec![0; size]
        };
        let expected: Vec<usize> = v["lengths"].as_array().unwrap().iter().map(number).collect();
        assert_eq!(chunk_lengths(&data[..], &params), expected, "{}", v["name"]);
        assert_eq!(chunk_lengths(SmallReads(&data), &params), expected, "{} in small reads", v["name"]);
    }
}

#[test]
fn packed_fixtures_decode_through_their_index() {
    for (os, rules) in [("win", Windows), ("osx", Unix), ("linux", Unix)] {
        let package = fs::read(fixtures().join(format!("ChunkTestApp-1.0.0-{}-full.nupkg", os))).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&package)).unwrap();
        let mut entry = |name: &str| {
            let mut data = Vec::new();
            zip.by_name(name)
                .unwrap_or_else(|e| panic!("{}: {}", name, e))
                .read_to_end(&mut data)
                .unwrap();
            data
        };
        let index = ChunkIndex::parse(&entry("package/velopack/chunks.idx"), package.len() as u64, rules).unwrap();
        for file in &index.files {
            let name = format!("lib/app/{}", file.path);
            if let Some(target) = &file.symlink_target {
                assert_eq!(target.as_bytes(), entry(&format!("{}.__symlink", name)), "{}", name);
                continue;
            }
            let content = entry(&name);
            let mut decoded = Vec::new();
            for chunk in &index.chunks[file.chunks.clone()] {
                let start = chunk.packed_offset as usize;
                decoded.extend(decode_chunk(&package[start..start + chunk.packed_length as usize], chunk).unwrap());
            }
            assert!(decoded == content, "{}", name);
            assert_eq!(Sha256::digest(&content)[..], file.sha256, "{}", name);

            let lengths: Vec<usize> = index.chunks[file.chunks.clone()].iter().map(|c| c.length as usize).collect();
            assert_eq!(
                chunk_lengths(&content[..], &index.cdc),
                lengths,
                "{} is cut differently here than by vpk",
                name
            );
        }

        let find = |path: &str| index.files.iter().find(|f| f.path == path).unwrap();
        match os {
            "win" => {
                assert_eq!(find("Squirrel.exe").disposition, Disposition::Updater);
                assert_eq!(find("ChunkTestApp_ExecutionStub.exe").disposition, Disposition::Stub);
            }
            "osx" => {
                assert_eq!(
                    find("Contents/MacOS/sq.version").symlink_target.as_deref(),
                    Some("../Resources/sq.version")
                );
                assert_eq!(
                    find("Contents/Frameworks/Foo.framework/Versions/Current").symlink_target.as_deref(),
                    Some("A/")
                );
            }
            _ => assert_eq!(index.files.len(), 1),
        }
    }
}

#[test]
fn decode_chunk_rejects_other_bytes() {
    let package = fs::read(fixtures().join("ChunkTestApp-1.0.0-win-full.nupkg")).unwrap();
    let mut index = Vec::new();
    zip::ZipArchive::new(std::io::Cursor::new(&package))
        .unwrap()
        .by_name("package/velopack/chunks.idx")
        .unwrap()
        .read_to_end(&mut index)
        .unwrap();
    let index = ChunkIndex::parse(&index, package.len() as u64, Windows).unwrap();
    for deflated in [true, false] {
        let chunk = index.chunks.iter().find(|c| c.deflated == deflated).unwrap();
        let start = chunk.packed_offset as usize;
        let packed = &package[start..start + chunk.packed_length as usize];
        assert!(decode_chunk(packed, chunk).is_some());
        assert!(decode_chunk(&packed[..packed.len() - 1], chunk).is_none());
        assert!(decode_chunk(&[], chunk).is_none());
        for at in [0, packed.len() / 2] {
            let mut damaged = packed.to_vec();
            damaged[at] ^= 0x55;
            assert!(decode_chunk(&damaged, chunk).is_none());
        }
        let mut other = chunk.clone();
        other.length -= 1;
        assert!(decode_chunk(packed, &other).is_none());
        let mut other = chunk.clone();
        other.sha256[0] ^= 1;
        assert!(decode_chunk(packed, &other).is_none());
    }
}

#[test]
fn invalid_fixtures_are_rejected() {
    let mut count = 0;
    for entry in fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("index_invalid_") {
            assert!(
                ChunkIndex::parse(&fs::read(&path).unwrap(), u64::MAX, Windows).is_err(),
                "{} was accepted",
                name
            );
            count += 1;
        }
    }
    assert!(count > 40);

    // differs only under Unicode case folding
    let index = fs::read(fixtures().join("index_unicode_fold.bin")).unwrap();
    assert_eq!(ChunkIndex::parse(&index, u64::MAX, Unix).unwrap().files.len(), 6);
}

const PACKAGE_LEN: u64 = 1 << 30;

struct TestFile {
    path: String,
    disposition: u8,
    content: Vec<u8>,
    link_target: Option<String>,
}

fn file_with(path: &str, disposition: u8, content: Vec<u8>) -> TestFile {
    TestFile {
        path: path.to_owned(),
        disposition,
        content,
        link_target: None,
    }
}

fn file(path: &str) -> TestFile {
    file_with(path, 0, path.as_bytes().to_vec())
}

fn updater() -> TestFile {
    file_with("Squirrel.exe", 1, b"updater".to_vec())
}

fn link(path: &str, target: &str) -> TestFile {
    TestFile {
        link_target: Some(target.to_owned()),
        ..file(path)
    }
}

/// The index of a package with `files`, which are cut every 64 KiB. The lengths of deflated chunks are made up.
fn build_index(mut files: Vec<TestFile>, deflated: bool) -> Vec<u8> {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut index = IndexWriter::default();
    let mut offset = 1000;
    for file in &files {
        if let Some(target) = &file.link_target {
            index.add_link(&file.path, target);
            continue;
        }
        let packed_len = |len: usize| {
            if deflated {
                len * 3 / 4 + 1
            } else {
                len
            }
        };
        let chunks: Vec<(&[u8], u32)> = file.content.chunks(64 * 1024).map(|c| (c, packed_len(c.len()) as u32)).collect();
        index.add_file(&file.path, file.disposition, &file.content, &chunks, deflated, offset);
        offset += 1000 + chunks.iter().map(|(_, length)| *length as u64).sum::<u64>();
    }
    index.finish(&CdcParams {
        min: 16 * 1024,
        avg: 64 * 1024,
        max: 256 * 1024,
    })
}

fn index_of(files: Vec<TestFile>) -> Vec<u8> {
    build_index(files, true)
}

/// The index of a Windows package with `file` in it.
fn windows_index(file: TestFile) -> Vec<u8> {
    index_of(vec![updater(), file])
}

/// The error of an index that has to be rejected.
fn reject(index: &[u8], rules: PathRules) -> String {
    format!("{:#}", ChunkIndex::parse(index, PACKAGE_LEN, rules).unwrap_err())
}

#[test]
fn windows_path_rules() {
    for path in ["a", "a/b.txt", "con1", "a.con", "Übersicht/ü.txt", &"ü".repeat(255)] {
        ChunkIndex::parse(&windows_index(file(path)), PACKAGE_LEN, Windows).unwrap();
    }
    for (path, error) in [
        ("", "empty, '.' or '..' segment"),
        ("/a", "empty, '.' or '..' segment"),
        ("a/", "empty, '.' or '..' segment"),
        ("a//b", "empty, '.' or '..' segment"),
        ("../a", "empty, '.' or '..' segment"),
        ("a/./b", "empty, '.' or '..' segment"),
        ("a\\b", "illegal character"),
        ("C:/a", "illegal character"),
        ("a\u{1}", "illegal character"),
        ("a?", "illegal character"),
        ("a/b.", "ends with"),
        ("a /b", "ends with"),
        ("a/COM1.txt", "reserved"),
        ("nul", "reserved"),
        (&"a".repeat(256), "too long"),
        (&"ab/".repeat(400), "too long"),
        ("squirrel.exe", "only by case"),
        ("Squirrel.exe/a", "a file and a directory"),
        ("squirrel.exe/a", "a file and a directory"),
        ("a/Squirrel.exe", "taken for the updater"),
        ("a/b_ExecutionStub.exe", "taken for a stub"),
        ("b_ExecutionStub.exe", "wrong disposition"),
        // a stub is installed without the suffix
        ("CON_ExecutionStub.exe", "reserved"),
    ] {
        let message = reject(&windows_index(file(path)), Windows);
        assert!(message.contains(error), "{}: {}", path, message);
    }
    assert!(reject(&index_of(vec![file("a")]), Windows).contains("updater"));
    assert!(reject(&windows_index(link("a", "b")), Windows).contains("symlink"));
    assert!(reject(&windows_index(file_with("a", 1, Vec::new())), Windows).contains("wrong disposition"));
}

#[test]
fn unix_path_rules() {
    // names that only NTFS or a Windows package forbids
    let paths = [
        "CON",
        "Foo",
        "a:b|c?",
        "a\\b",
        "ends with ",
        "foo",
        "x/Squirrel.exe",
        "x_ExecutionStub.exe",
        "tab\tand return\r",
        &"ü".repeat(127),
    ];
    let index = ChunkIndex::parse(&index_of(paths.iter().map(|p| file(p)).collect()), PACKAGE_LEN, Unix).unwrap();
    assert!(index.files.iter().all(|f| f.disposition == Disposition::AppFile));

    for (path, error) in [
        ("/a", "empty, '.' or '..' segment"),
        ("a//b", "empty, '.' or '..' segment"),
        ("a/../../b", "empty, '.' or '..' segment"),
        ("a\0b", "NUL"),
        // the list of a prepared tree has a line for each file
        ("line\nbreak", "line break"),
        (&"ü".repeat(128), "too long"),
        (&"ab/".repeat(400), "too long"),
    ] {
        let message = reject(&index_of(vec![file(path)]), Unix);
        assert!(message.contains(error), "{}: {}", path, message);
    }
    assert!(reject(&index_of(vec![file("a"), file("a/b")]), Unix).contains("a file and a directory"));
    assert!(reject(&index_of(vec![updater()]), Unix).contains("wrong disposition"));
}

#[test]
fn symlink_targets_stay_inside_the_package() {
    for target in ["b", "../b", "./b/c", "b/"] {
        let index = ChunkIndex::parse(&index_of(vec![link("a/link", target)]), PACKAGE_LEN, Unix).unwrap();
        assert_eq!(index.files[0].symlink_target.as_deref(), Some(target));
    }
    for (target, error) in [
        ("/etc", "absolute"),
        ("b//c", "absolute or has an empty segment"),
        ("../../b", "outside the package"),
        ("b/../../../c", "outside the package"),
        // the name before `..` can be a link, and then the text does not say where the target is
        ("./b/../c", "'..' after a name"),
        ("b/..", "'..' after a name"),
        ("", "absolute or has an empty segment"),
        ("a\0", "NUL"),
        ("a\nb", "line break"),
        ("a\tb", "tab"),
        (&"a".repeat(256), "too long"),
        (&"ab/".repeat(400), "too long"),
    ] {
        let message = reject(&index_of(vec![link("a/link", target)]), Unix);
        assert!(message.contains(error), "{}: {}", target, message);
    }
    // nothing can be written through a link
    assert!(reject(&index_of(vec![link("a", "b"), file("a/c")]), Unix).contains("a file and a directory"));
}

#[test]
fn cdc_parameters_are_bounded() {
    let with_cdc = |min: u32, avg: u32, max: u32| {
        let mut index = index_of(vec![file("a")]);
        for (at, value) in [(12, min), (16, avg), (20, max)] {
            index[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        index
    };
    const KIB: u32 = 1024;
    for (min, avg, max) in [(4 * KIB, 4 * KIB + 1, 4 * KIB + 2), (KIB * KIB, 2 * KIB * KIB, 4 * KIB * KIB)] {
        let index = ChunkIndex::parse(&with_cdc(min, avg, max), PACKAGE_LEN, Unix).unwrap();
        assert_eq!((index.cdc.min, index.cdc.avg, index.cdc.max), (min as usize, avg as usize, max as usize));
        let data = random_bytes(1, 6 * 1024 * 1024);
        assert_eq!(chunk_lengths(&data[..], &index.cdc).iter().sum::<usize>(), data.len());
    }
    for (min, avg, max) in [
        (4 * KIB - 1, 64 * KIB, 256 * KIB),
        (64 * KIB, 64 * KIB, 256 * KIB),
        (16 * KIB, 64 * KIB, 64 * KIB),
        (16 * KIB, 64 * KIB, 4 * KIB * KIB + 1),
    ] {
        assert!(reject(&with_cdc(min, avg, max), Unix).contains("chunking parameters"));
    }
}

#[test]
fn damaged_structure_is_rejected() {
    // three chunks of 65536, 65536 and 1000 bytes, then one of 10
    let valid = index_of(vec![file_with("a", 0, random_bytes(1, 132_072)), file_with("b", 0, random_bytes(2, 10))]);
    let index = ChunkIndex::parse(&valid, PACKAGE_LEN, Unix).unwrap();
    for len in 0..valid.len() {
        assert!(ChunkIndex::parse(&valid[..len], PACKAGE_LEN, Unix).is_err(), "cut to {} bytes", len);
    }
    assert!(reject(&vec![0; MAX_INDEX_LEN as usize + 1], Unix).contains("larger"));
    assert!(reject(&[&valid[..], &[0]].concat(), Unix).contains("trailing"));

    let files = 48 + 2; // after the header and the two paths
    let chunks = files + 2 * 64;
    let entries = chunks + 4 * 36 + 16;
    let ranges = entries + 2 * 24;
    for (name, at, bytes, error) in [
        ("magic", 0, &b"X"[..], "not a chunk index"),
        ("version", 4, &[2], "unknown format version 2"),
        ("hash algorithm", 6, &[2], "hash algorithm"),
        ("chunking algorithm", 7, &[2], "chunking algorithm"),
        ("file count", 24, &[0xFF; 4], "outside the index"),
        ("chunk count", 28, &[0xFF; 4], "the files have"),
        ("fewer chunks", 28, &[3], "outside the index"),
        ("string length", 32, &[0xFF; 4], "truncated"),
        ("path offset", files, &[0xFF; 4], "a string is outside"),
        ("path encoding", 48, &[0xFF], "utf-8"),
        ("path order", 48, b"c", "ascending"),
        ("same path", 48, b"b", "ascending"),
        ("disposition", files + 6, &[3], "unknown disposition"),
        ("kind", files + 7, &[2], "unknown kind"),
        ("symlink with chunks", files + 7, &[1], "unknown kind"),
        ("file length", files + 8, &[0], "bytes, not"),
        ("first chunk", files + 64 + 16, &[2], "file order"),
        ("chunk count of a file", files + 20, &[2], "file order"),
        ("empty chunk", chunks, &[0; 4], "chunk 0 has length 0"),
        ("chunk over the maximum", chunks, &[1, 0, 4, 0], "chunk 0 has length 262145"),
        ("transport magic", entries - 16, b"X", "transport map is missing"),
        ("transport version", entries - 12, &[2], "transport map version"),
        ("transport file count", entries - 8, &[1], "does not match"),
        ("method", entries, &[9], "compression method 9"),
        ("stored but shorter", entries, &[0], "another length"),
        ("entry offset", entries + 8, &[0], "contiguous"),
        ("entry past the package", entries + 8 + 4, &[1], "outside the package"),
        ("entry size", entries + 16, &[0], "do not cover"),
        ("range offset", ranges + 12, &[0xFF], "contiguous"),
        ("empty range", ranges + 8, &[0; 4], "contiguous"),
    ] {
        let mut index = valid.clone();
        index[at..at + bytes.len()].copy_from_slice(bytes);
        let message = reject(&index, Unix);
        assert!(message.contains(error), "{}: {}", name, message);
    }

    // the last entry of the package ends with the empty block after its chunk
    let end = index.chunks.last().map(|c| c.packed_offset + c.packed_length as u64 + 2).unwrap();
    ChunkIndex::parse(&valid, end, Unix).unwrap();
    assert!(ChunkIndex::parse(&valid, end - 1, Unix).is_err());

    // the chunks of a stored file are the file itself
    let stored = build_index(vec![file("a")], false);
    assert!(!ChunkIndex::parse(&stored, PACKAGE_LEN, Unix).unwrap().chunks[0].deflated);
}
