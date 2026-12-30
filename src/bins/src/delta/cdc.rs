//! FastCDC-gear-v1 content-defined chunking. It must cut a file exactly where vpk does
//! (`src/vpk/Velopack.Packaging/Chunking/FastCdc.cs`), or installed files share no chunks with a package.

use std::io::{self, Read};

/// The chunking parameters a chunk index was built with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CdcParams {
    pub min: usize,
    pub avg: usize,
    pub max: usize,
}

static GEAR: [u64; 256] = gear_table();

/// SplitMix64 outputs, seeded with "VELOPACK" in ASCII.
const fn gear_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut state = 0x56454C4F5041434Bu64;
    let mut i = 0;
    while i < 256 {
        state = state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        table[i] = z ^ (z >> 31);
        i += 1;
    }
    table
}

/// The length of the first chunk of `data`, which holds the rest of the file or at least `max` bytes of it.
fn next_cut(data: &[u8], params: &CdcParams) -> usize {
    if data.len() <= params.min {
        return data.len();
    }
    // a cut is two bits less likely than average before `avg` bytes and two bits more likely after
    let bits = params.avg.ilog2();
    let strict = !0u64 << (64 - (bits + 2));
    let relaxed = !0u64 << (64 - (bits - 2));
    let end = data.len().min(params.max);
    let mut hash = 0u64;
    for (i, &byte) in data[..end].iter().enumerate().skip(params.min) {
        hash = (hash << 1).wrapping_add(GEAR[byte as usize]);
        let mask = if i < params.avg {
            strict
        } else {
            relaxed
        };
        if hash & mask == 0 {
            return i + 1;
        }
    }
    end
}

/// Cuts everything `reader` returns into chunks and passes them to `on_chunk` in order.
pub fn split(mut reader: impl Read, params: &CdcParams, mut on_chunk: impl FnMut(&[u8])) -> io::Result<()> {
    let capacity = params.max * 2;
    let mut buffer = Vec::with_capacity(capacity);
    let mut start = 0;
    let mut eof = false;
    loop {
        if !eof && buffer.len() - start < params.max {
            buffer.drain(..start);
            start = 0;
            let wanted = capacity - buffer.len();
            eof = reader.by_ref().take(wanted as u64).read_to_end(&mut buffer)? < wanted;
        }
        if start == buffer.len() {
            return Ok(());
        }
        let cut = next_cut(&buffer[start..], params);
        on_chunk(&buffer[start..start + cut]);
        start += cut;
    }
}
