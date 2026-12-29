# Store fixtures (record format 1)

Apps ship different Velopack versions and share one store per user, so what these files pin must not change once it
has been released.

- `updates/0123456789abcdef0123456789abcdef.json`: the golden record. The update binary writes exactly these bytes
  (`velopack::store::Record`), and every library reads it.
- `updates/fedcba9876543210fedcba9876543210.json`: a record of a later format. Nobody touches it or its directory.
- `prepared/<os>/.velopack-<id>/old/...`: the previous version of an app inside a prepared directory, as a swap leaves
  it. The directory is never deleted while this is the only complete copy of the app, so the name `old` and the place
  of the manifest file in it are pinned: `old/sq.version` on Windows, `old/Contents/MacOS/sq.version` on macOS.

The tests are `store::tests` in `src/lib-rust/src/store.rs` and `src/bins/tests/sweep.rs`.
