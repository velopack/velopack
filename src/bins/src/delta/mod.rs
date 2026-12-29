//! Chunk-based updates: a package is described by a chunk index, and an update only downloads the
//! chunks that no installed file contains.

pub mod cdc;
pub mod index;
pub mod inflate;
pub mod ranges;
pub mod stage;
