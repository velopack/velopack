# Chunk index fixtures

Contract files of the chunk index, the last entry of a package. vpk writes it (`src/vpk/Velopack.Packaging/Chunking`) and the
update binary reads it (`src/bins/src/delta`, tested by `src/bins/tests/delta_index.rs`), so a change here is a format change.

The files except the packed `ChunkTestApp-*` packages and `releases.win.json` are not generated any more. All content comes from
SplitMix64 streams, and hashes are real SHA-256 values of it.

## Index files (`index_*.bin`)

Every `.bin` file is a complete index: the content of `package/velopack/chunks.idx`.

- `index_invalid_*.bin` must be **rejected** by the rules of a Windows package. The end of the name says what is wrong.
- `index_unicode_fold.bin` has pairs of names that are equal under Unicode case folding but not under the ASCII-only comparison of
  the rules: `ſ.txt`/`s.txt` (U+017F), `K.txt`/`k.txt` (U+212A Kelvin sign), `İ.txt`/`i.txt` (U+0130). It is accepted.

## `cdc_vectors.json`

How FastCDC-gear-v1 cuts: the seed and frozen values of the gear table, the parameters and masks, and the vectors. Data is the
SplitMix64 stream of `seed`, each output written as 8 little-endian bytes, truncated to `size`. `lengths_sha256_u32le` is the
SHA-256 of the chunk lengths serialised as `u32` LE. `vector2` is `vector1` with `insert_length` bytes of the `insert_seed` stream
inserted at `insert_offset`. The frozen values were verified against a reference implementation.

## Packed packages

`ChunkTestApp-1.0.0-win-full.nupkg`, `ChunkTestApp-1.1.0-win-full.nupkg`, `releases.win.json`,
`ChunkTestApp-1.0.0-osx-full.nupkg` and `ChunkTestApp-1.0.0-linux-full.nupkg` are produced by the vpk chunk-aligned
writer (`ChunkIndexBuilder` + `ChunkedZipWriter`). Their generator is
`test/Velopack.Packaging.Tests/Chunking/DeltaV2PackageFixtures.cs`:

- Windows: a synthetic tree whose 1.1.0 has a modified large file (1 KiB inserted), a renamed file, a deleted file and an
  added file, plus a stub and a `Squirrel.exe` placeholder (no empty directories, no symlinks);
- macOS: a small bundle with a symlinked `sq.version` and a framework with a directory link and a link through it;
- Linux: one file, the AppImage placeholder.

Compressed bytes depend on the runtime's zlib. Regenerate on macOS or Linux (the macOS tree has symlinks), and commit only
the files whose content really changed:

```
dotnet test --project test/Velopack.Packaging.Tests -- --filter-method "*RegenerateChunkTestAppFixtures*" -explicit only
```

`ChunkTestAppFixturesMatchGenerator` and `UnixFixturesMatchGenerator` (always run) check the runtime-independent parts:
the list of files and chunks, the entries and their order, and for Windows every entry's content and the feed's pointer and checksums.
`src/bins/tests/delta_index.rs` decodes each package through its index with the update binary's reader, and
`src/bins/tests/stage.rs` builds the 1.0.0 package of the OS it runs on with the `stage` command.
