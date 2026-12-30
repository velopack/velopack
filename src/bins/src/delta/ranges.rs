//! `ranges.bin`: the parts of a package that the library downloaded into a prepared directory. It appends one record
//! per completed request: `VRNG`, the offset in the package (u64), the length (u32) and the bytes, little-endian.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub const FILE_NAME: &str = "ranges.bin";
const MAGIC: &[u8] = b"VRNG";
const HEADER_LEN: u64 = 16;

/// A record: `length` bytes from `offset` of the package, which are at `position` of the file.
struct Record {
    offset: u64,
    length: u64,
    position: u64,
}

pub struct Ranges {
    file: File,
    records: Vec<Record>,
}

impl Ranges {
    /// Opens the file of the prepared directory `dir`, which is empty before the first download, and cuts it back to
    /// the end of its last whole record. A killed download leaves a torn record, and nothing may be appended behind one.
    pub fn open(dir: &Path) -> io::Result<Ranges> {
        let mut file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(FILE_NAME))?;
        let file_len = file.metadata()?.len();
        let mut records = Vec::new();
        let mut end = 0;
        while file_len - end >= HEADER_LEN {
            let mut header = [0u8; HEADER_LEN as usize];
            file.seek(SeekFrom::Start(end))?;
            file.read_exact(&mut header)?;
            let offset = u64::from_le_bytes(header[4..12].try_into().unwrap());
            let length = u32::from_le_bytes(header[12..].try_into().unwrap()) as u64;
            if &header[..4] != MAGIC || file_len - end - HEADER_LEN < length {
                break;
            }
            records.push(Record {
                offset,
                length,
                position: end + HEADER_LEN,
            });
            end += HEADER_LEN + length;
        }
        if end < file_len {
            info!("Cutting {} back from {} to {} bytes.", FILE_NAME, file_len, end);
            file.set_len(end)?;
        }
        Ok(Ranges { file, records })
    }

    /// The records that hold all `length` bytes from `offset` of the package.
    fn holding(&self, offset: u64, length: u64) -> impl Iterator<Item = &Record> {
        self.records
            .iter()
            .filter(move |record| record.offset <= offset && record.length.checked_sub(length).is_some_and(|room| offset - record.offset <= room))
    }

    /// Whether `length` bytes from `offset` of the package were downloaded.
    pub fn has(&self, offset: u64, length: u64) -> bool {
        self.holding(offset, length).next().is_some()
    }

    /// Every downloaded copy of `length` bytes from `offset` of the package. A range that arrived damaged is downloaded
    /// again, so there can be several.
    pub fn copies(&self, offset: u64, length: u64) -> impl Iterator<Item = io::Result<Vec<u8>>> + '_ {
        self.holding(offset, length).map(move |record| {
            let mut file = &self.file;
            let mut bytes = vec![0u8; length as usize];
            file.seek(SeekFrom::Start(record.position + offset - record.offset))?;
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn record(offset: u64, bytes: &[u8]) -> Vec<u8> {
        [MAGIC, &offset.to_le_bytes(), &(bytes.len() as u32).to_le_bytes(), bytes].concat()
    }

    fn copies(ranges: &Ranges, offset: u64, length: u64) -> Vec<Vec<u8>> {
        ranges.copies(offset, length).map(|copy| copy.unwrap()).collect()
    }

    #[test]
    fn the_golden_file_is_read() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/store-v1");
        let golden = fs::read(fixtures.join(FILE_NAME)).unwrap();
        assert_eq!(golden, [record(1000, b"hello"), record(0x1_0000_0000, b"big offset")].concat());

        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(FILE_NAME), &golden).unwrap();
        let ranges = Ranges::open(tmp.path()).unwrap();
        assert_eq!(copies(&ranges, 1000, 5), [b"hello"]);
        assert_eq!(copies(&ranges, 0x1_0000_0004, 6), [b"offset"]);
        assert_eq!(fs::read(tmp.path().join(FILE_NAME)).unwrap(), golden, "a whole file is not changed");
    }

    #[test]
    fn a_range_is_found_in_every_record_that_holds_all_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        let file = [record(100, b"0123456789"), record(105, b"56789abcde"), record(100, b"01234X6789")].concat();
        fs::write(tmp.path().join(FILE_NAME), file).unwrap();
        let ranges = Ranges::open(tmp.path()).unwrap();

        assert_eq!(copies(&ranges, 100, 10), [b"0123456789", b"01234X6789"]);
        assert_eq!(copies(&ranges, 105, 5), [b"56789", b"56789", b"X6789"]);
        assert_eq!(copies(&ranges, 110, 5), [b"abcde"]);
        assert_eq!(copies(&ranges, 114, 1), [b"e"]);
        assert!(ranges.has(100, 10) && ranges.has(109, 1) && ranges.has(105, 10));
        // two records that hold a range only together do not count
        for (offset, length) in [(100, 15), (99, 2), (114, 2), (115, 1), (0, 1), (u64::MAX, 1), (100, u64::MAX)] {
            assert!(!ranges.has(offset, length), "{offset} {length}");
            assert_eq!(ranges.copies(offset, length).count(), 0);
        }
    }

    #[test]
    fn a_directory_without_the_file_has_no_ranges() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!Ranges::open(tmp.path()).unwrap().has(0, 1));
    }

    #[test]
    fn a_torn_record_is_cut_off() {
        let whole = [record(0, b"first"), record(50, b"")].concat();
        let torn = record(7, b"second");
        let other_magic = [b"VRNX", &torn[4..]].concat();
        let tails = [&torn[..1], &torn[..15], &torn[..16], &torn[..torn.len() - 1], &other_magic[..]];
        for tail in tails {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join(FILE_NAME);
            fs::write(&path, [&whole, tail].concat()).unwrap();
            let ranges = Ranges::open(tmp.path()).unwrap();
            assert_eq!(copies(&ranges, 1, 3), [b"irs"]);
            assert!(!ranges.has(7, 1));
            assert_eq!(fs::read(&path).unwrap(), whole, "{tail:?}");

            // what the library appends next is read
            fs::write(&path, [&whole[..], &torn].concat()).unwrap();
            assert_eq!(copies(&Ranges::open(tmp.path()).unwrap(), 7, 6), [b"second"]);
        }
    }
}
