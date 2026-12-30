//! The download of the ranges that the `stage` command asks for: four requests at a time through the range method of
//! the source, every range one record of `ranges.bin`, retries that start again whenever a request completes, and an
//! end that tells a source without ranges from a download that failed. No test waits for real.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use velopack::sources::{Manifest, UpdateSource};
use velopack::staging::fetch::{fetch_ranges, Fetched};
use velopack::{Error, VelopackAsset, VelopackAssetFeed};

/// What a scripted source does with a request.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Bytes,
    Fail,
    NotSupported,
    /// One byte less than asked for.
    Short,
}

/// A source whose range method follows a script: for the range at an offset, the answers of its first requests. Any
/// further request, and any range without a script, gets the bytes.
#[derive(Default)]
struct ScriptedSource {
    package: Vec<u8>,
    script: Mutex<HashMap<u64, Vec<Answer>>>,
    /// The offset of every request, in the order they came.
    requests: Mutex<Vec<u64>>,
    requested: Condvar,
    /// How many requests have to be running before any of them is answered.
    together: usize,
    /// A request for the range at one of these offsets is answered only after so many requests for the range at 0.
    after_requests_of_first: HashMap<u64, usize>,
}

impl ScriptedSource {
    fn new(script: &[(u64, &[Answer])]) -> ScriptedSource {
        ScriptedSource {
            package: (0..1_000_000u32).map(|i| (i % 251) as u8).collect(),
            script: Mutex::new(script.iter().map(|(offset, answers)| (*offset, answers.to_vec())).collect()),
            ..Default::default()
        }
    }

    fn requests_of(&self, offset: u64) -> usize {
        self.requests.lock().unwrap().iter().filter(|request| **request == offset).count()
    }

    /// Waits until `is_time` says so of the requests that came.
    fn wait_for(&self, is_time: impl Fn(&[u64]) -> bool) {
        let requests = self.requests.lock().unwrap();
        let waited = self
            .requested
            .wait_timeout_while(requests, Duration::from_secs(10), |requests| !is_time(requests));
        assert!(!waited.unwrap().1.timed_out(), "the requests that a request waited for never came");
    }
}

impl UpdateSource for ScriptedSource {
    fn get_release_feed(&self, _channel: &str, _app: &Manifest, _staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        unreachable!()
    }

    fn download_release_entry(&self, _asset: &VelopackAsset, _local_file: &Path, _progress_sender: Option<Sender<i16>>) -> Result<(), Error> {
        unreachable!()
    }

    fn download_release_entry_range(&self, _asset: &VelopackAsset, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        self.requests.lock().unwrap().push(offset);
        self.requested.notify_all();
        self.wait_for(|requests| requests.len() >= self.together);
        if let Some(count) = self.after_requests_of_first.get(&offset) {
            self.wait_for(|requests| requests.iter().filter(|request| **request == 0).count() >= *count);
        }
        let mut script = self.script.lock().unwrap();
        let answers = script.entry(offset).or_default();
        let answer = if answers.is_empty() {
            Answer::Bytes
        } else {
            answers.remove(0)
        };
        let bytes = &self.package[offset as usize..][..length];
        match answer {
            Answer::Bytes => Ok(bytes.to_vec()),
            Answer::Fail => Err(Error::Other("scripted failure".to_string())),
            Answer::NotSupported => Err(Error::NotSupported("scripted".to_string())),
            Answer::Short => Ok(bytes[1..].to_vec()),
        }
    }
}

/// A download into a new file. Returns how it ended, how many ranges arrived, the waits before retries and the
/// records of the file.
fn fetch(source: &ScriptedSource, needs: &[(u64, u32)]) -> (Fetched, usize, Vec<Duration>, Vec<(u64, Vec<u8>)>) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ranges.bin");
    let waits = Mutex::new(Vec::new());
    let sleep = |wait| waits.lock().unwrap().push(wait);
    let (fetched, arrived) = fetch_ranges(source, &VelopackAsset::default(), needs, &file, &sleep, &|_| {}).unwrap();
    (fetched, arrived, waits.into_inner().unwrap(), records(&file))
}

/// The records of a `ranges.bin` file: the offset in the package and the bytes.
fn records(file: &Path) -> Vec<(u64, Vec<u8>)> {
    let bytes = std::fs::read(file).unwrap();
    let mut records = Vec::new();
    let mut rest = &bytes[..];
    while !rest.is_empty() {
        assert_eq!(&rest[..4], b"VRNG");
        let offset = u64::from_le_bytes(rest[4..12].try_into().unwrap());
        let length = u32::from_le_bytes(rest[12..16].try_into().unwrap()) as usize;
        records.push((offset, rest[16..16 + length].to_vec()));
        rest = &rest[16 + length..];
    }
    records.sort();
    records
}

fn assert_holds(source: &ScriptedSource, records: &[(u64, Vec<u8>)], needs: &[(u64, u32)]) {
    let expected: Vec<(u64, Vec<u8>)> = needs
        .iter()
        .map(|(offset, length)| (*offset, source.package[*offset as usize..][..*length as usize].to_vec()))
        .collect();
    assert!(records == expected, "the file does not hold exactly the ranges that were asked for");
}

const FAILS_FOR_GOOD: &[Answer] = &[Answer::Fail; 100];

#[test]
fn every_range_is_one_request_and_one_record_and_four_requests_run_together() {
    let mut source = ScriptedSource::new(&[]);
    source.together = 4;
    // the last one is larger than what is asked for in one request otherwise: one index or chunk can be
    let needs: Vec<(u64, u32)> = (0..11).map(|i| (i * 10_000, 100 + i as u32)).chain([(200_000, 700_000)]).collect();

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ranges.bin");
    let progress = Mutex::new(Vec::new());
    let report = |bytes| progress.lock().unwrap().push(bytes);
    let (fetched, arrived) = fetch_ranges(&source, &VelopackAsset::default(), &needs, &file, &|_| panic!("no retry"), &report).unwrap();

    assert!(matches!(fetched, Fetched::All), "{fetched:?}");
    assert_eq!(arrived, 12);
    assert_holds(&source, &records(&file), &needs);
    let mut requests = source.requests.into_inner().unwrap();
    requests.sort();
    assert_eq!(requests, needs.iter().map(|(offset, _)| *offset).collect::<Vec<_>>());
    let mut progress = progress.into_inner().unwrap();
    progress.sort();
    assert_eq!(progress.len(), 12);
    assert_eq!(progress.last(), Some(&needs.iter().map(|(_, length)| *length as u64).sum()));
}

#[test]
fn a_download_goes_on_behind_the_records_of_an_earlier_one() {
    let source = ScriptedSource::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ranges.bin");
    for needs in [[(0, 10)], [(500, 20)]] {
        fetch_ranges(&source, &VelopackAsset::default(), &needs, &file, &|_| {}, &|_| {}).unwrap();
    }
    assert_holds(&source, &records(&file), &[(0, 10), (500, 20)]);
}

#[test]
fn a_source_that_says_not_supported_ends_the_download_at_once() {
    for answer in [Answer::NotSupported, Answer::Short] {
        let source = ScriptedSource::new(&[(0, &[answer])]);
        let (fetched, arrived, waits, records) = fetch(&source, &[(0, 100)]);
        assert!(matches!(fetched, Fetched::NotSupported(_)), "{answer:?}: {fetched:?}");
        assert_eq!((arrived, waits.len(), records.len()), (0, 0, 0), "{answer:?}");
        assert_eq!(source.requests_of(0), 1, "{answer:?}");
    }
}

#[test]
fn a_range_that_always_fails_is_given_up_after_eight_retries() {
    let source = ScriptedSource::new(&[(0, FAILS_FOR_GOOD)]);
    let (fetched, arrived, waits, records) = fetch(&source, &[(0, 100)]);
    assert!(matches!(fetched, Fetched::GaveUp(Error::Other(_))), "{fetched:?}");
    assert_eq!((arrived, records.len()), (0, 0));
    assert_eq!(source.requests_of(0), 9);

    // between half and all of 2, 4, 8, 16 and then 30 seconds
    let longest = [2, 4, 8, 16, 30, 30, 30, 30].map(Duration::from_secs);
    assert_eq!(waits.len(), longest.len());
    for (wait, longest) in waits.iter().zip(longest) {
        assert!(*wait >= longest / 2 && *wait <= longest, "{wait:?} for {longest:?}");
    }
}

#[test]
fn a_range_that_fails_now_and_then_arrives() {
    let failures = [Answer::Fail; 8];
    let source = ScriptedSource::new(&[(0, &failures), (2000, &failures[..3])]);
    let needs = [(0, 100), (1000, 100), (2000, 100)];
    let (fetched, arrived, waits, records) = fetch(&source, &needs);
    assert!(matches!(fetched, Fetched::All), "{fetched:?}");
    assert_eq!((arrived, waits.len()), (3, 11));
    assert_holds(&source, &records, &needs);
}

/// A slow or unreliable connection gets on as long as anything arrives: only failures in a row, with nothing arriving
/// from any request meanwhile, end the download.
#[test]
fn every_range_that_arrives_gives_all_requests_their_retries_back() {
    // the first range fails far more often than a request is tried again, and after every 6 failures another range arrives
    let mut source = ScriptedSource::new(&[(0, &[Answer::Fail; 20])]);
    source.after_requests_of_first = HashMap::from([(1000, 6), (2000, 12), (3000, 18)]);
    let needs = [(0, 100), (1000, 100), (2000, 100), (3000, 100)];

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ranges.bin");
    let arrived = Mutex::new(0);
    let has_arrived = Condvar::new();
    let report = |_| {
        *arrived.lock().unwrap() += 1;
        has_arrived.notify_all();
    };
    // the first range is tried again only when the other range is in the file
    let retries = Mutex::new(0);
    let sleep = |_| {
        let mut retries = retries.lock().unwrap();
        *retries += 1;
        let waited = has_arrived.wait_timeout_while(arrived.lock().unwrap(), Duration::from_secs(10), |arrived| *arrived < *retries / 6);
        assert!(!waited.unwrap().1.timed_out(), "the other range never arrived");
    };
    let (fetched, count) = fetch_ranges(&source, &VelopackAsset::default(), &needs, &file, &sleep, &report).unwrap();

    assert!(matches!(fetched, Fetched::All), "{fetched:?}");
    assert_eq!(count, 4);
    assert_eq!(source.requests_of(0), 21);
    assert_holds(&source, &records(&file), &needs);
}

#[test]
fn a_range_that_fails_for_good_ends_the_download_and_keeps_what_arrived() {
    let source = ScriptedSource::new(&[(1000, FAILS_FOR_GOOD)]);
    let (fetched, arrived, _, records) = fetch(&source, &[(0, 100), (1000, 100)]);
    assert!(matches!(fetched, Fetched::GaveUp(_)), "{fetched:?}");
    assert_eq!(arrived, 1);
    assert_holds(&source, &records, &[(0, 100)]);
}

#[test]
fn the_other_requests_stop_when_one_ends_the_download() {
    let source = ScriptedSource::new(&[(0, &[Answer::NotSupported])]);
    let needs: Vec<(u64, u32)> = (0..5000).map(|i| (i * 100, 100)).collect();
    let (fetched, arrived, _, records) = fetch(&source, &needs);
    assert!(matches!(fetched, Fetched::NotSupported(_)), "{fetched:?}");
    assert!(arrived < needs.len());
    assert_eq!(records.len(), arrived, "what arrived whole is in the file");
    assert_holds(&source, &records, &records.iter().map(|(offset, _)| (*offset, 100)).collect::<Vec<_>>());
}

#[test]
fn a_file_that_cannot_be_written_is_an_error() {
    let source = ScriptedSource::new(&[]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("missing").join("ranges.bin");
    let result = fetch_ranges(&source, &VelopackAsset::default(), &[(0, 100)], &file, &|_| {}, &|_| {});
    assert!(matches!(result, Err(Error::Io(_))), "{result:?}");
    assert_eq!(source.requests_of(0), 0);
}
