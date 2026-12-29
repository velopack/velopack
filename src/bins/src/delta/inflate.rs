use super::index::IndexChunk;
use flate2::{Decompress, FlushDecompress, Status};
use sha2::{Digest, Sha256};

/// An empty final stored block: it ends the deflate stream of a chunk, which vpk only sync-flushed.
const TERMINATOR: [u8; 5] = [0x01, 0x00, 0x00, 0xFF, 0xFF];

/// Returns the content of a chunk given the package bytes of its range, or None unless that is exactly what the index
/// describes.
pub fn decode_chunk(packed: &[u8], chunk: &IndexChunk) -> Option<Vec<u8>> {
    let plain = if chunk.deflated {
        let input = [packed, &TERMINATOR].concat();
        let mut plain = Vec::with_capacity(chunk.length as usize);
        match Decompress::new(false).decompress_vec(&input, &mut plain, FlushDecompress::Finish) {
            Ok(Status::StreamEnd) => plain,
            _ => return None,
        }
    } else {
        packed.to_vec()
    };
    (plain.len() == chunk.length as usize && Sha256::digest(&plain)[..] == chunk.sha256).then_some(plain)
}
