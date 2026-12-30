//! Downloads the ranges of a package that a run of the `stage` command asked for, with the range method of the update
//! source, into the `ranges.bin` file of the prepared directory.

use crate::sources::UpdateSource;
use crate::{Error, VelopackAsset};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The requests that run at the same time.
const WORKERS: usize = 4;
/// How often a request is made again. The count starts again whenever a request of any worker completes, so only
/// a download that does not get on at all ends.
const MAX_RETRIES: u32 = 8;
const MAX_RETRY_WAIT_SECS: u64 = 30;

/// How a download of ranges ended.
#[derive(Debug)]
pub enum Fetched {
    /// Every range is in the file.
    All,
    /// The source cannot download ranges.
    NotSupported(String),
    /// A request failed too often.
    GaveUp(Error),
}

/// Downloads every range of `needs` (offset and length in the package of `asset`) with one request and appends it to
/// `ranges_file` as one record: `VRNG`, the offset (u64), the length (u32) and the bytes, little-endian. When a request
/// ends the download, the others stop before their next request; ranges that arrived whole are in the file.
/// `progress` gets the number of bytes that arrived so far. Returns how the download ended and how many ranges
/// arrived, or the error of the file.
pub fn fetch_ranges(
    source: &dyn UpdateSource,
    asset: &VelopackAsset,
    needs: &[(u64, u32)],
    ranges_file: &Path,
    sleep: &(dyn Fn(Duration) + Sync),
    progress: &(dyn Fn(u64) + Sync),
) -> Result<(Fetched, usize), Error> {
    let file = Mutex::new(File::options().append(true).create(true).open(ranges_file)?);
    let next = AtomicUsize::new(0);
    let arrived = AtomicUsize::new(0);
    let arrived_bytes = AtomicU64::new(0);
    let ended: Mutex<Option<Result<Fetched, std::io::Error>>> = Mutex::new(None);

    let download = |offset: u64, length: u32| -> Result<(), Result<Fetched, std::io::Error>> {
        let mut failures = 0;
        let mut arrived_before = arrived.load(Ordering::Relaxed);
        let bytes = loop {
            if ended.lock().unwrap().is_some() {
                return Ok(());
            }
            match source.download_release_entry_range(asset, offset, length as usize) {
                Ok(bytes) if bytes.len() == length as usize => break bytes,
                Ok(bytes) => {
                    let reason = format!("The source gave {} bytes for a range of {}.", bytes.len(), length);
                    return Err(Ok(Fetched::NotSupported(reason)));
                }
                Err(Error::NotSupported(reason)) => return Err(Ok(Fetched::NotSupported(reason))),
                Err(e) => {
                    let arrived_now = arrived.load(Ordering::Relaxed);
                    if arrived_now != arrived_before {
                        arrived_before = arrived_now;
                        failures = 0;
                    }
                    if failures == MAX_RETRIES {
                        return Err(Ok(Fetched::GaveUp(e)));
                    }
                    failures += 1;
                    let longest = MAX_RETRY_WAIT_SECS.min(1 << failures) * 1000;
                    let wait = Duration::from_millis(rand::random_range(longest / 2..=longest));
                    warn!(
                        "Failed to download {} bytes at {} of '{}', trying again in {:?}: {}",
                        length, offset, asset.FileName, wait, e
                    );
                    sleep(wait);
                }
            }
        };
        let record = [b"VRNG".as_slice(), &offset.to_le_bytes(), &length.to_le_bytes(), &bytes].concat();
        file.lock().unwrap().write_all(&record).map_err(Err)?;
        arrived.fetch_add(1, Ordering::Relaxed);
        progress(arrived_bytes.fetch_add(length as u64, Ordering::Relaxed) + length as u64);
        Ok(())
    };
    let work = || {
        while let Some(&(offset, length)) = needs.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(end) = download(offset, length) {
                ended.lock().unwrap().get_or_insert(end);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(needs.len()) {
            scope.spawn(work);
        }
    });

    let ended = ended.into_inner().unwrap().unwrap_or(Ok(Fetched::All))?;
    Ok((ended, arrived.into_inner()))
}
