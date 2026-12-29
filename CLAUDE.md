# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

**Keep this CLAUDE.md file up to date.** When the user tells you something about the project (conventions, patterns, warnings), eagerly add it here. If you make changes that conflict with what's documented here, update this file to match. The user will use git to revert if they disagree.

## Project Overview

Velopack is an installation and auto-update framework for cross-platform desktop applications. It has a C#/.NET frontend (library + CLI tool called `vpk`) and a Rust backend (update binaries for Windows/macOS/Linux). The library supports C#, C++, Node.js, Python, and Rust clients.

## CRITICAL: Do Not `cd` to the Repo Root

**The working directory is ALREADY the repo root.** Never write `cd /c/Source/velopack &&` or any variation — you are already there. Just run commands directly (e.g. `cargo build`, `dotnet test test/Velopack.Tests`). You may `cd` into a subdirectory if a specific task genuinely requires it, but never `cd` to the repo root itself.

## Build Commands

```bash
# .NET (main solution)
dotnet build                          # Build all .NET projects (Debug)
dotnet build -c Release               # Build all .NET projects (Release)

# Rust
cargo build                           # Build all Rust workspace members (Debug)
cargo build --release                  # Build all Rust workspace members (Release)
cargo bw                              # Alias for `cargo build --features windows` — required on Windows
                                      # to also build stub.exe/setup.exe (needed by packaging tests)
```

## Test Commands

```bash
# Run all .NET tests
dotnet test

# Run a specific test project (must use --project)
dotnet test --project test/Velopack.Tests
dotnet test --project test/Velopack.CommandLine.Tests
# Velopack.Packaging.Tests runs in well under a minute since TestApp publishes are
# cached per process and collections parallelize; running the whole project is fine.
# Targeted subsets: tests use xunit v3 on Microsoft.Testing.Platform, so filters go
# after `--` and use --filter-class / --filter-method with * wildcards
# (NOT the old VSTest --filter "FullyQualifiedName~..." syntax):
dotnet test --project test/Velopack.Packaging.Tests -- --filter-class "*MsiTests"

# Run a single test by name
dotnet test --project test/Velopack.Tests -- --filter-method "*TestMethodName*"

# C# coverage
dotnet test --project test/Velopack.Tests --coverage --coverage-output-format cobertura --coverage-output $PWD/test/coverage/out.xml

# Rust tests
cargo test
```

**Run tests locally in Debug (the default), never `-c Release`.** In Debug, `HelperFile` and
`PathHelper.GetRustBuildOutputDir()` resolve unsuffixed rust binaries from `target/debug`, so a plain
`cargo build` (add `--features windows` on Windows) is all the setup needed. Release-mode tests
expect CI's arch-suffixed vendored binaries (`update_x64.exe` etc.) — do not fake those locally by
copying files into `target/release`.

## Repository Structure

```
src/
├── lib-csharp/          # Core C# library (Velopack NuGet package)
│   ├── Sources/         # Update sources (Velopack Flow, GitHub, GitLab, Gitea, HTTP, file)
│   ├── Locators/        # Platform-specific app locators (Windows, Linux, OSX)
│   ├── NuGet/           # Package handling (ZipPackage, PackageManifest)
│   └── UpdateManager.cs, VelopackApp.cs  # Primary public API
├── lib-rust/            # Core Rust library
├── bins/                # Rust update binaries (update.exe, UpdateNix, UpdateMac)
├── lib-cpp/             # C++ bindings via cbindgen
├── lib-nodejs/          # Node.js FFI bindings (neon)
├── lib-python/          # Python bindings via PyO3
├── vpk/                 # CLI tool entry point
│   ├── Velopack.Core/           # Core CLI abstractions
│   ├── Velopack.Packaging/      # Base packaging logic
│   ├── Velopack.Packaging.Windows/  # MSI, setup.exe (Handlebars templates)
│   ├── Velopack.Packaging.Unix/     # AppImage, tarball
│   ├── Velopack.Deployment/     # Upload to GitHub, S3, Azure, etc.
│   ├── Velopack.Flow/           # Application flow/orchestration
│   └── Velopack.Vpk/           # CLI entry using System.CommandLine
├── code-generator/      # Cross-language type generator
└── wix-dll/             # WiX MSI integration
test/
├── Velopack.Tests/              # Core library unit tests
├── Velopack.Packaging.Tests/    # Packaging/CLI tests
├── Velopack.CommandLine.Tests/  # CLI command parsing tests
├── Velopack.Deployment.Tests/   # vpk destination + cross-language update-source tests (docker stack)
├── TestApp/                     # Test application used by integration tests
├── fixtures/                    # Test fixture files
├── PathHelper.cs                # Shared test utilities (linked into all test projects)
└── GlobalUsings.cs              # Shared usings (linked into all test projects)
samples/                         # Example apps (C#, C++, Node.js, Python, Rust)
```

## Architecture

**Core libraries**: `lib-csharp` and `lib-rust` are the two core libraries and must be kept in sync. Other language bindings (Node.js, Python, C++) are built on top of `lib-rust`. The libraries invoke the update binaries (`src/bins/` — e.g. `update.exe`) to perform actual install/update operations.

**Backwards compatibility**: Changes to the CLI/binaries must be backwards compatible, because older library versions shipped with apps in the field may call newer executables.

### Updates by ranges of a package (chunk index)

Every OS packs a chunk index, and every library updates with it on every OS, from any version to any version, through the `stage`
command (see "Store, records and prepared directories"). The old delta format (`-delta.nupkg`, zstd `.zsdiff`) is gone. What is left
of it is for apps with a library before v2: the `patch` command (`commands/patch.rs`), and that feeds with `Delta` assets are read
(ignored by the libraries, kept by vpk merges).

**Format** (byte-exact, little-endian, SHA-256 everywhere). vpk writes it with `Velopack.Packaging/Chunking/ChunkIndex.cs`; the one reader
is `src/bins/src/delta/` (with a port of vpk's FastCDC). It follows the path rules of the package's OS (`PathRules`) and is tested by
`src/bins/tests/delta_index.rs`. The rules for names and link targets are in `src/lib-rust/src/names.rs`, for the index, a whole
package and `files.txt` alike; `names::create_link` is the one place that makes a link of a package:
- Section A (content map: paths, dispositions AppFile/Updater/Stub, FastCDC chunk lengths + hashes) and Section B (transport
  map: zip method, entry data offset, the byte range of every chunk in the nupkg) are the trailer `package/velopack/chunks.idx`,
  the **last, stored** zip entry. vpk writes no `sq.chunks` any more: `stage` chunks the installed files itself.
- The feed carries `ChunkIndexOffset/ChunkIndexLength/ChunkIndexSHA256` on Full assets (`VelopackAsset` in both libs;
  filled by `FromZipPackageNoChecksum` via `Util/ZipCentralDirectory.cs`). Rust treats JSON `null` as absent (`macros.rs`).
- What a reader has to accept and reject is in `test/fixtures/delta-v2/` (see its README) and in the table tests of `delta_index.rs`, which build
  their indexes with the `IndexWriter` of `src/bins/tests/common/package.rs`.

**Gotchas**
- `update.exe` uses clap `ignore_errors(true)`: unknown args are silently dropped, so the commands validate their own arguments.
- Run the lib-rust tests with `cargo test -p velopack --features public-utils`.
- An upload by an **older** vpk re-serialises the whole channel feed and drops every pointer; clients take full
  downloads until two releases by a new vpk have shipped. Do not mix vpk versions on one channel.
- Packed fixture regeneration is described under Packaging Flow.
- Tests that must prove that only ranges of a package were downloaded zero the Full assets' SHA1/SHA256 in the feed
  (`ReleaseFeedHelper.CorruptFullAssetChecksums` in TestCommon), so a download of the whole package cannot pass.

### Store, records and prepared directories

There is no packages directory. Every library updates through the commands of the update binary that are described here, on every OS: see
"Rust library" below, which the C, C++, Node and Python bindings are built on, and "The C# library". The `apply` command of old
libraries and Setup go through a prepared directory too.

- **Store** (`src/lib-rust/src/store.rs`): Windows `%LocalAppData%\velopack`, macOS `~/Library/Application Support/velopack`, Linux
  `${XDG_STATE_HOME:-~/.local/state}/velopack`, or `--storeDir`. It holds `updates/<id>.json` (records), `areas/` (prepared directories
  whose home may not be written), `apps/<AppId>/lock` (the one lock per app), `tmp/` (scratch) and `sweep.stamp`. On Linux/macOS the
  update binary refuses a store that another user owns (`check_owner`: `sudo` that keeps `$HOME`).
- **Record** (`store::Record`, format 1): `Format`, `AppId`, `Root`, `State` (`Downloading`, `Ready`, `Garbage`), `BaseStamp`,
  `FilesSHA256`, `Asset`. Only the update binary writes records (`misc::replace_file`); libraries read them. Apps with different Velopack
  versions share one store, so the format is a contract pinned by `test/fixtures/store-v1/`: a record with another `Format` and its
  directory are left alone by everybody. `Root` is `store::resolve_root` (links resolved on Linux/macOS, compared ignoring case on
  Windows/macOS). `BaseStamp` is `<size>:<mtime in whole seconds>` of the app's manifest file (Windows `current\sq.version`, macOS
  `Contents/MacOS/sq.version`, Linux the AppImage file); an app is **complete** when that file exists, and a `Ready` record is
  **pending** (`store::find_pending`) while its `BaseStamp` is the stamp of the installed app.
- **Prepared directory** (`src/bins/src/prepared/`): `.velopack-<32 hex id>` at **home** (Windows inside the root, macOS/Linux in the
  folder that contains it) or, only when creating it there is denied and the process is not elevated, in `{store}/areas`. The record is
  written before the directory is created (`dir::create`) and deleted after the directory is gone (`dir::remove`), so no kill leaves a
  directory without a record. `files.rs` is the `files.txt` list of a prepared tree (paths in `current`, `updater`, `stubs` only):
  write, verify, copy by list. Only the Windows elevated apply copies, so `copy` takes files and refuses links; its caller says
  how a file to copy is opened. `dir::locate` takes the directory in `areas` first, but when there is one at home too, only while
  the one in `areas` holds `current`.
- **Deleting** goes through `dir::remove_dir` alone. It takes only an entry named exactly `.velopack-<32 hex>` that is a real directory
  (never a link or junction; on Linux also a plain file), and an elevated process deletes with plain `std::fs::remove_dir_all`. The
  guard: a directory that holds `old/` with its manifest while the app is not complete puts `old` back (`recover::restore`, on Windows
  under `Root\.velopack_swap_lock`) and deletes nothing; otherwise the manifest in `old` is deleted first. `old` is put back only
  from home: a directory with such an `old` in `areas`, or without a record beside the app on macOS, is left alone. Only "not found"
  means gone: a root or directory that cannot be looked at keeps its record.
- **`sweep --storeDir S [--rootDir R]`** (`commands/sweep.rs`, `prepared/sweep.rs`) never waits for a lock, and what fails is only
  logged. With a root it recovers the app and deletes what older versions left (the packages directory at its default places, on
  Linux only when `/var/tmp/velopack` and the folder of the app in it are this user's own (`store::old_packages_place`), legacy
  folders, `Update.exe.old`, and `*.nupkg`/`VelopackTemp` in the store), never a folder that is or holds the store in use
  (compared as canonical paths, so any spelling or link of a custom `PackagesDir` at `{Root}\packages` is recognised). Then,
  per record and under the app lock (held: skipped): `Garbage` goes; `Downloading` goes when untouched for 30 days; `Ready` goes when
  `BaseStamp` differs; a root that is gone while its folder exists makes any record garbage; with the folder gone too (disk not
  connected) the record is kept. Directories without a record go after 30 days, in `areas` and at the home of the own root only. An
  elevated process handles only the records of its own root (including their `areas` directory) and no directory without a record in
  `areas`. `sweep.stamp` gets the current time set explicitly at the end. `sweep --elevatedChild --rootDir R` only recovers inside `R`
  and opens no store.
- **`stage --rootDir R --storeDir S --parentPid P [--whole]`** (`commands/stage.rs`, `delta/stage.rs`) builds the update to the feed
  asset that it reads as JSON from stdin, in a prepared directory. The library holds the app lock, runs the command in rounds and only
  downloads; `stage` takes no lock, ends when its parent is gone (a Linux kernel before 5.3 cannot wait for a process that is not a
  child: there the run only warns and goes on), and starts every run from what is on disk, so a run after a kill is like any other.
  Only stdout lines that start with `VPK:` count: `VPK:STAGE 1` (always the first, whatever is wrong: an updater
  without it has no `stage`), `VPK:AREA <dir>`, `VPK:PROGRESS <0-100>`, `VPK:NEED <offset> <length>`, `VPK:NEED-PACKAGE`,
  `VPK:ERROR <text>` (for every failure, wrong arguments included). Exit code 0: ready; 3: download what was asked for and run
  again; 2: the package or what the feed says of it cannot be used (`delta::stage::Invalid`; the directory is deleted, and the
  library goes on with `--whole`); 4: a disk operation failed; 1: anything else. The lines, the exit codes and `ranges.bin` are a
  contract like the record: library and updater versions differ.
  - **Find or create**: the record of this root for the same asset (SHA256, else SHA1; an asset with neither is refused). `Ready` and
    pending: exit 0. `Downloading`: continued, and the record is written again, so its time is that of the last run. An elevated
    process discards one whose directory is in `areas` instead. Without one, the other `Downloading` records of the root are
    discarded and a new record and directory are made; its `AppId` is the id in the installed manifest, the one whose lock the
    library holds. A `Ready` update stays until another one is `Ready` (#1167).
  - **By ranges** (the default): for each `VPK:NEED` line the library appends one record to `<dir>/ranges.bin`: `VRNG`, offset (u64),
    length (u32), bytes, little-endian (`delta/ranges.rs`, golden file `test/fixtures/store-v1/ranges.bin`). A range counts only when
    one record holds all of it, and every run first cuts a torn record off the end. The first need is the chunk index (the pointer
    of the feed; its SHA256 must be `ChunkIndexSHA256`). Then the installed files that the index also lists by path are chunked with
    the CDC parameters of the index (a file that cannot be read is skipped), and every file that is not in the tree yet is written
    to `part/` from installed or downloaded chunks, each verified by its hash, then verified as a whole, flushed and renamed into the
    tree. What is in the tree is therefore complete. Every downloaded chunk of a file that turns out damaged is asked for again in
    the same run. Renames into the tree are retried (`misc::retry_io`): on Windows antivirus reads a file that was just written.
    Content that the index has more than once is downloaded once. Needed ranges that are closer than 32 KiB become one request of at
    most 1 MiB; a single index or chunk can be larger. `files.txt` gets the hashes of the index, not of the disk.
  - **`--whole`**: `<dir>/package.nupkg` missing or short gives `VPK:NEED-PACKAGE`. Its size and checksum are checked, then `bundle.rs`
    extracts it into `part/` (the one folder below `lib`, every name and link by the rules of `names.rs`), the parts are renamed
    into place and hashed for `files.txt`. The index is not read.
  - **Finish**: the tree must have its manifest, `files.txt` is written, the record becomes `Ready` with `FilesSHA256` and the
    `BaseStamp` of the installed app, and only then `ranges.bin`, `package.nupkg` (and the `.partial` of the C# library) and `part/`
    are deleted and the other records of the root are discarded. A run that finds the update `Ready` does these two as well, so a
    kill before them changes nothing.
  - **Tree**: Windows `current/`, `updater/Update.exe`, `stubs/<name>.exe`; macOS `current/` is the bundle; Linux `current` is the
    AppImage file, so an index with more than one file is unusable there. Files get mode 0755 on Linux and macOS.
- **`apply-prepared --id I --rootDir R --storeDir S [--waitPid N] [--norestart] [-- args]`** (`commands/apply_prepared.rs`).
  `update.rs` sets the working directory to the home of the app (on macOS/Linux the binary's own folder is inside the app), recovers
  and only then locates the app. `commands::apply_prepared` waits for `--waitPid` on a thread and meanwhile takes the app lock (up to a
  minute), reads the record (it must be `Ready` for this root, else it is left as it is), locates the directory (`dir::locate`) and
  verifies it against `files.txt`. A missing directory, any mismatch, a directory in `areas` when the process is elevated, and a
  `BaseStamp` that is not the installed app's make the record `Garbage`. Then comes the swap of the OS,
  `apply_prepared_impl(locator, id, dir, record, hook_mode) -> Result<VelopackLocator>` in `apply_prepared_{windows,macos,linux}.rs`
  (its contract is the module comment of `apply_prepared.rs`), after which the record is `Garbage`. The lock is
  released, the app is started again by `apply::restart_after` (the one exit rule, shared with `apply`: whatever failed, and with
  `VELOPACK_RESTART`, so a failing update cannot loop), and only then the `Garbage` updates of the root are deleted
  (`remove_garbage`), so the user does not wait for the delete of the previous version (#1129).
- **Windows swap** (`shared/swap_windows.rs`, `commands/apply_prepared_windows.rs`). Whoever replaces `current` holds the app lock
  and `Root\.velopack_swap_lock`; access denied on that lock file (and not elevated) means an elevated process has to do it. After
  the prerequisite check, the `--veloapp-obsolete` hook and `force_stop_package`, `swap_windows::replace` is the one place that
  swaps: the `BaseStamp` once more, `current` → `<dir>\old`, `<dir>\current` → `current` (`old` is moved back when that fails), then
  the stubs and the updater, each checked against `files.txt`, where a failure is only logged. A running `Update.exe` is renamed to
  `Update.exe.old`, never overwritten. The order and its reasons are the comments of that file. Then registry, `--veloapp-updated`
  hook and shortcuts as before.
  - **Elevated child**: `apply-prepared --elevatedChild --id I --from D --filesSha H --baseStamp B --parentPid P --rootDir R
    --norestart [--silent]`, started with `runas` by the process that holds the app lock and has verified the update. It opens no
    store and takes no app lock: it recovers, takes the swap lock, requires the app to have the stamp `B` and, before the app is
    stopped, takes the update into `R\.velopack-<id>` (`bring_in`). What a killed try left there is deleted and the directory is
    created new, so it has the rights of the root. It gets the file list of `D`, which must have the SHA-256 `H`, and copies of
    the listed updater and stubs. Then `D\current` is renamed into it (`adopt::move_dir`), adopted and verified there. When the
    rename fails (another volume, or a file below it is open), the listed files of the tree are copied instead (`files::copy`,
    hashing while copying, into new files that are flushed). Until the rename the update is whole in the store, from then on in
    the root: that is the rule of `dir::locate`. If `D` already is that directory (an elevated download, or an apply that was
    stopped after its rename), it is adopted, verified and used in place. `replace` deletes the directory when it could not be
    made ready, and a copy whose swap failed; one that was moved or used in place stays for the next apply, because it is the only
    one. After the swap the child deletes it, and the parent marks the record `Garbage` and deletes the store directory. A process
    that can write the root does the same in-process when the directory is in `areas`, and every elevated process adopts and
    verifies a directory that it applies in place.
  - **Adopt** (`prepared/adopt.rs`, the only unsafe code of the swap): a rename keeps the owner and the access list that the
    user gave, so `adopt` gives `current` and everything below it, parents first, those of a folder and a file that it creates in
    the prepared directory for a moment (`SetKernelObjectSecurity` on the handle of each entry; on a volume without access lists
    nothing is set). What it changes, what `move_dir` moves and what the copy reads is opened by itself
    (`FILE_FLAG_OPEN_REPARSE_POINT`) and checked on that handle: it is no link or junction, a file has one name only, and it is
    at its real path (`GetFinalPathNameByHandleW`), so no folder above it was exchanged for a junction. Never set security by
    path instead: that follows links. A real path is in the `\\?\` form, where `/` is no separator, so the `files` functions
    get the plain path. A handle that the user opened before the adoption keeps its rights; that is accepted.
  - **Recovery before dispatch**: `update.rs` runs `recover` before `start`, `apply`, `apply-prepared` and `uninstall` locate the
    app. When that needs a root which the user may not write, it runs `Root\Update.exe sweep --elevatedChild --rootDir R` with
    `runas` (the only case in which starting an app prompts).
- **macOS and Linux swap** (`commands/apply_prepared_{macos,linux}.rs`):
  - **macOS**: the bundle and `current` are exchanged in one step (`renamex_np`, `RENAME_SWAP`). Only on a volume that cannot do
    that (`ENOTSUP`, `EINVAL`) there are two renames through `old/` (`rename_twice`), which the recovery repairs after a kill.
  - **Linux**: `current` gets the mode of the installed AppImage plus `u+x` and is renamed over the resolved root, so a link to the
    AppImage stays a link.
  - **More rights** (`shared/elevate_unix.rs`): when the app may not be replaced (`EACCES`, `EPERM`) or the update is on the disk of
    the store (`EXDEV`), the user is asked and one constant script runs as root, through `osascript` or `pkexec`. Paths and names are
    only ever its arguments, never part of its text: keep it that way. On Linux the new image is its standard input, as a file and not
    a pipe, so a killed updater cannot cut it short. The scripts work in `.velopack-<id>` beside the app, and first delete what root
    left under such a name two days ago or earlier (not a directory with an `old/`). A script killed hard between its last two moves
    leaves the previous bundle in `.velopack-<id>/old`, owned by root: only a person can put that back.
- **`apply [--package F]`** (old libraries; frozen). Without `--package`: the pending record of the root is applied as by
  `apply-prepared`, else the newest `*-full.nupkg` in `--packageDir`, else in the old default packages folder (Windows
  `{root}\packages`, macOS `~/Library/Caches/velopack/{AppId}/packages`; none on Linux);
  `--packageDir` never becomes the store. `apply_package_impl` builds the tree from `F` where it is (`commands/apply_package.rs`,
  `stage_bundle`), in a prepared directory of the default store, with the progress dialog open, and the swap above takes it. Its
  record stays `Downloading` until it becomes `Garbage`, so nobody else applies it and a kill leaves what a later download or sweep
  removes. `F` is deleted only when it cannot be used (`Invalid`); a disk error is not that. On Windows both locks are held from
  before the tree is built (`apply_prepared_windows.rs`), and the migration of Squirrel/Clowd installs in `start_windows_impl.rs`
  calls the same function.
- **Setup** (`commands/install.rs`) is an update without a previous version: `recover` (the existing install may be one whose swap
  was interrupted), both locks, `stage_bundle` from the embedded package into `Root\.velopack-<id>`, the app is stopped once more,
  `swap_windows::replace` (a root without `Update.exe` after it fails Setup), then markers of another install kind
  (`.msi-installed`, `.portable`, `.dead`), `packages` and `app-*` deleted, channel override, shortcuts, install hook, registry,
  start. Nothing else in an existing root is touched, the root is no longer renamed and no nupkg is kept. A failure before the swap
  leaves an existing install as it was.
- **Uninstall**: `commands::remove_updates(store, root, app_id)` discards the records of the root with their directories and deletes
  `apps/<AppId>`; `Update.exe uninstall` and the MSI's impersonated `UserCleanupDeferred` both call it.
- **Rust library** (`src/lib-rust/src/staging/`; only `manager.rs` and `app.rs` use it, and `tests/boundary.rs` holds that and that
  the locator knows only paths). `PackagesDir` of a locator is the store, empty for the default one (`get_packages_dir`); the id for
  staged rollouts is `apps/<AppId>/.betaId` there, taken over once from where the packages were (on Linux only from a folder that
  is this user's own). Nothing is written to a store that
  another user owns (`store::check_owner`): checking, downloading and applying are errors then, and the start of the app is not affected.
  - **Download** (`staging::download`): app lock (`store::lock_app`, about 2 s of tries), nothing to do when the pending record is
    for this asset, then `stage` in rounds (`runner.rs`). The library reads the first `VPK:` line before it writes the asset to
    stdin: log lines come before it, and an update binary without the command never reads stdin. `ranged` starts as
    whether the asset has an index with a 64-hex `ChunkIndexSHA256`, and only this loop sets it to false: the source says
    "not supported", no range arrived in the whole call before a request gave up, exit code 2, or 5 runs without a ready update.
    The next run is then `--whole` and the source downloads `<dir>/package.nupkg` (3 attempts, 2 s and 8 s apart; 3 whole runs at
    most). A request that gives up after a range arrived is the error of the call, and the next call continues (#1102).
  - **Ranges** (`fetch.rs`): one `VPK:NEED` is one call of `UpdateSource::download_release_entry_range` and one `VRNG` record,
    also when it is larger than 1 MiB. 4 workers; 8 retries per request with waits of `random(cap/2, cap)`, `cap = min(30 s, 2^n s)`,
    and every range that arrives gives all requests their retries back; `Error::NotSupported` or a result of another length ends
    the download at once, and the other workers stop before their next request. The waits are a `sleep` argument, so tests of
    `staging::download` and `fetch_ranges` wait for nothing.
  - **Sources**: the range method is a provided method of the trait (default: not supported), forwarded by `Box`, `Arc` and
    `AutoSource`. The HTTP sources go through `download::RangeClient`, which keeps the reader of the last asset, so a git source
    asks its API once per asset: strict `206` with the exact `Content-Range`, redirects by hand with `Authorization` only to the
    first origin, the last URL asked directly until it answers 401/403/404 (then once more from the first URL), `Retry-After` of at
    most 60 s as a time before which no request is sent. `200`, `416`, another range, a compressed body and other 4xx are "not
    supported"; 408, 429, 5xx and connection errors are failures. A package that is not there (no such file, not in any release) is
    "not supported" too, because to try again does not help. C: `vpkc_new_source_custom_callback_with_range` takes the callback
    (`VPKC_RANGE_OK`/`FAILED`/`NOT_SUPPORTED`), the function without it stays; C++: the virtual
    `IUpdateSource::DownloadReleaseEntryRange`, whose exceptions become `VPKC_RANGE_FAILED`. The contract is the doc comment of the
    method, the same text in Rust, C and C++.
  - **Apply and start**: `staging::apply` starts `apply-prepared --id` for the pending record of the root if it is for the asset
    that the caller names (`store::is_same_asset`), else `apply` for the downloaded package of legacy mode; without either it is an
    error. `get_update_pending_restart` and the auto-apply of `VelopackApp::run` need a version above the installed one.
    `staging::clean_up` (every `run`) starts `sweep --storeDir S --rootDir R` in the background at the first run and when
    `sweep.stamp` is older than a day, with its output discarded.
  - **Legacy mode** (`legacy.rs`): an update binary that cannot be run or prints no `VPK:STAGE 1` gets the whole package, verified,
    in a folder of its own: `{store}/apps/<AppId>/legacy`, on Windows `{root}\.velopack-legacy` and the store one only when that is
    denied (an elevated process never looks at the store one). Apply verifies the package once more. Only then Windows
    extracts `lib/app/Squirrel.exe` of the package and runs that one: over the installed `Update.exe` when the folder is in the
    root, to `Update.exe` in the store folder otherwise. Apply is
    `apply --package F [--waitPid N] [--silent] [--norestart] --rootDir R --packageDir <folder>`. An update binary before
    0.0.1440 does not know `--rootDir`: it reads no argument after it, so the places come last, and it finds the app only from the
    root. On Linux the root is not passed: every update binary finds the app from its own path and `$APPIMAGE`, and those of vpk
    1.0 and 1.1 look for `usr/bin` under the root, which the AppImage file does not have. The folder is deleted at the start of
    the app when it holds nothing newer and the app lock is free (a download that is running has only a `.partial` file there),
    and by every sweep.
  - **Tests**: `src/lib-rust/tests/{staging_fetch,source_ranges,manager_legacy,boundary}.rs` need no update binary (legacy mode is
    tested with a file that cannot run, a script and the 0.0.1298 updater out of the legacy fixtures).
    `src/bins/tests/library.rs` runs the library against the built update binary, with a custom source over a package in memory.
    `VelopackApp::run` with an empty `PackagesDir` would sweep the store of the user: tests give a temporary one, and the Node
    tests put a fresh `sweep.stamp` there so that no process outlives them.
- **Tests**: `src/bins/tests/{sweep,stage,apply_prepared,apply_unix,apply_windows}.rs`. `elevated` is an argument of
  the `prepared` functions, of `commands::stage` and of `commands::apply_prepared`, and the current time one of the sweep, so tests
  need neither privileges nor old files. `stage.rs` plays the library (it downloads what a run asks for) against packages that
  `tests/common/package.rs` makes as vpk does, in the layout of the OS that the tests run on. `tests/common/update.rs`
  (`prepare_update`) gives an installed app with a staged, ready update. Every case of `apply_prepared.rs` ends before the swap, so
  it holds whatever an OS does there. `apply_unix.rs` runs the text of both scripts with `sh` and hostile names on macOS and Linux;
  the real prompts (`pkexec`, `osascript` with administrator privileges) have no test. `apply_windows.rs` makes its app portable (no
  registry, no shortcuts) and runs the elevated child in-process (`apply_elevated_child`), since CI runs elevated and a test cannot
  answer a consent prompt; the Setup kill test in `commands.rs` needs `--features windows`. The tree is moved in these tests
  unless a test keeps a file of it open (`hold_tree`), which makes the child copy. Owners and access lists are read with
  Windows PowerShell (`security_of`, started without `PSModulePath`: the one of a PowerShell 7 parent, as on CI, keeps it from
  loading `Get-Acl`); only on a machine like CI, where an elevated process creates files that its user does not own,
  the owner of an adopted tree really changes. The file symlink test needs the right to make one and passes without it.
  Debug builds only: `VELOPACK_FAILPOINT=<name>` ends the process at `shared::failpoint::hit(name)` (exit code 99; `record-written`,
  `directory-created`, `file-staged`, `before-ready`, `record-ready`, `mid-delete`, `file-copied` (elevated copy), `tree-moved`,
  `tree-adopted`, `between-renames`, `updater-moved`, and `swapped`: after the swap of `apply-prepared`, before its record is
  `Garbage`), and `VELOPACK_TEST_STORE` replaces the default store, which Setup and `apply --package` always use: tests that call
  `commands::install`/`commands::apply` in-process set it for their process (`test_store` in `commands.rs`). A test that runs the
  binary passes `--rootDir`: where tests run elevated or as root, a sweep handles only the records of its own root. On Linux the
  binary finds the manifest of the app beside itself, so tests run it from a `usr/bin` folder (`common::install_updater`), and a
  test that calls `commands::apply_prepared` builds the locator by hand (`Update::locator`).

### The C# library (`src/lib-csharp/Staging`)

The library only downloads: the updater builds, checks, applies and deletes updates. Only `UpdateManager`, `VelopackApp` and `UpdateExe` use
`Velopack.Staging`, locators use only `StorePaths` of it, and it knows no kind of source (`ModuleBoundaryTests`).

- **`UpdateDownloader`** is the loop, under the lock of the app (`AcquireUpdateLock`): it runs `stage` (`StageRunner`) and downloads what
  `stage` asks for until it exits with 0. An updater whose first `VPK:` line is not `VPK:STAGE 1` does not have the command. Parts of the
  package are used unless the feed has no pointer to the index or the app overrides
  `VerifyPackageChecksumAsync` (its check has to see the package). Setting `ranged = false` in this loop is the only fallback to the whole
  package: the source has no ranges, exit code 2, or five runs. A whole package gets 3 attempts (2 s and 8 s apart), checksum included,
  as `package.nupkg.partial`, which is renamed when it is right and deleted when the last attempt failed.
- **`RangeFetcher`**: 4 workers append whole ranges to `ranges.bin`. Every failure but "not supported" is retried 8 times
  (`random(cap/2, cap)`, cap `min(30, 2^n)` s), and each range that arrives resets the count of all workers. Giving up is "no ranges" when
  none has arrived in this call, afterwards an error: the next call continues. A dropped link never ends in a silent full download (#1102).
- **Sources do all downloading**: `IUpdateSource.DownloadReleaseEntryRange` and `IFileDownloader.DownloadRange` make one plain request; the
  contract is the doc comment of the former. `NotSupportedException`, `NotImplementedException` or another length mean "no ranges". The
  built-in HTTP requests are in `Sources/HttpRangeReader.cs`, on a client from the virtual `CreateHttpClient`, so authentication there
  applies to ranges too: strict `206`, identity encoding, redirects followed by hand (`Authorization` only to the original origin), the
  final URL cached and resolved once more on 401/403/404, `Retry-After` for all requests (stored at most 60 s ahead, and an earlier
  time never replaces a later one). Body reads race against the token, because the response stream of .NET Framework ignores it.
  `SimpleFileSource` answers "no ranges" for a file that is not in its folder, so nothing is tried again; a folder that cannot be
  reached (a share that dropped) is a failure like any other.
- **`PendingUpdate`** finds the `Ready` record whose `Root` and `BaseStamp` are those of the installed app; `UpdateExe.Apply` starts
  `apply-prepared` for it. `StorePaths` has the rules of `store.rs` that the library needs; tests read the same golden files.
- **`LegacyUpdater`**: with an updater that is older than the library (no `stage`, or none at all as with most `TestVelopackLocator`s) the
  whole package goes to `Root\.velopack-legacy` (Windows), else `{store}/apps/<AppId>/legacy`, and the `apply` command installs it. An elevated
  process never looks into the one in the store. The rules are those of `staging/legacy.rs`: a package that is there already is used
  only when `VerifyPackageChecksumAsync` accepts it; on Windows the updater of the package is extracted when the app applies it, over
  `Root\Update.exe` when the folder is the one in the root (an updater that is too old to know `--rootDir` finds the app only from
  there), else beside the package; `UpdateExe.Apply` passes `--rootDir`, `--storeDir` and `--packageDir` last, because such an updater
  reads no argument after one that it does not know, and like the Rust library it passes no root to the `apply` command on Linux.
- **Start** (`VelopackApp.Run`): applies a pending update that is newer, deletes the folders of legacy mode when nothing in them is, and on
  the first run and once a day starts `sweep` with its output redirected, so its log does not get into the output of a console app.
  `.betaId` is in `apps/<AppId>/`; it is taken over from the old packages directory before the first sweep deletes that.
- **Tests** (`test/Velopack.Tests/Staging`, `UpdateManagerTests.Staging.cs`) run the real updater of the OS: `cargo build` (on Windows with
  `--features windows`) first. `InstalledApp` is an installed app with an update from the packed fixtures, `ScriptedSource` a source that
  fails on demand, and `UpdateManager.RetryDelay` replaces every wait. `VelopackApp.Run` reads and sets the process-wide
  `VelopackLocator.Current` and logs to it, so keep `Run` tests in `UpdateManagerTests` (one class, never parallel) and call `RunVelopackApp`.

### Update Flow

1. **`VelopackApp.Run()`** executes at app startup. It handles fast-exit lifecycle hooks invoked by the update binary (`--veloapp-install`, `--veloapp-updated`, `--veloapp-obsolete`, `--veloapp-uninstall` — each with a version arg). These hooks have strict time limits (15-30s) and the process is killed if exceeded. It also auto-applies a downloaded update that is newer, fires `OnFirstRun`/`OnRestarted` callbacks based on environment variables (`VELOPACK_FIRSTRUN`, `VELOPACK_RESTART`), and cleans up (starts `sweep`).

2. **`UpdateManager.CheckForUpdatesAsync()`** queries an `IUpdateSource` for the remote release feed, compares against the installed version, and returns `UpdateInfo` with `TargetFullRelease` (the latest `Full` asset) and `IsDowngrade`, its only members. `Delta` assets in the feed, which are for apps with Velopack 1.x, are ignored.

3. **`UpdateManager.DownloadUpdatesAsync()`** prepares the update, see "The C# library" and "Rust library". The file name of a package that is downloaded in legacy mode goes through `PathUtil.GetSafeFilename` (C#) / `misc::get_safe_filename` (Rust): only the last path segment of `FileName` is kept, so a feed may reference packages in sub-folders or at absolute URLs (#596) and can never write outside the legacy folder. The raw `FileName` is still what gets resolved against the source's base URL/directory for the download.

   Every request fails after 30 s without response headers or without a received byte (Rust: also after 15 s without a connection);
   lib-rust has no limit on a whole request unless `HttpOptions.TimeoutMilliseconds` sets one. A release feed (C# `DownloadString` /
   `DownloadBytes`, Rust `download_url_as_string`) gets 3 attempts, 1 s and 3 s apart, on IO errors, stalls, 408, 429 and 5xx.
   In the Rust git sources a release whose feed answers 404 is skipped; any other failure fails the check, because a partial feed
   could hide an update or offer a downgrade.

   HTTP in lib-rust uses ureq + rustls (aws-lc-rs provider). `download.rs` trusts Mozilla's roots (`webpki-root-certs`) plus the
   OS trust store (`rustls-native-certs`): the bundled roots keep out-of-date systems (Windows 7) working, and the OS store keeps
   TLS-inspecting enterprise proxies working.

4. **`UpdateManager.ApplyUpdatesAndRestart()`** runs `apply-prepared` for the prepared update, or in legacy mode the update binary's `apply` command with the package, then exits the app. The update binary waits for the app to exit, swaps the app with the prepared tree, calls the app's fast-exit hooks, and relaunches.

### Packaging Flow

The `vpk pack` command (`PackageBuilder<T>` in `Velopack.Packaging`) runs platform-specific command runners:

1. **Preprocessing**: Locates the main executable, detects CPU architecture from the binary, copies files to a staging directory. On Windows: embeds icon in Update.exe, removes ClickOnce manifests, creates execution stubs. On Linux: builds an AppDir with `AppRun` script, `.desktop` file, and icon hierarchy. On macOS: creates or validates `.app` bundle structure.

2. **Code signing** (signtool `--signParams` on Windows only; `--signTemplate` and Azure Trusted Signing of Windows packages on all OSes; `codesign` on macOS): Signs all PE/Mach-O binaries. Supports `signtool.exe` (`--signParams`), custom sign templates, Azure Trusted Signing, and `codesign` with optional notarization (macOS).
   - **Azure Trusted Signing** (`--azureTrustedSignFile`, all OSes) does not use signtool: `Velopack.Packaging.Windows/Signing/` is a managed Authenticode signer (PE digest/embed + `SignedCms`, RFC3161 timestamp from `timestamp.acs.microsoft.com`) whose RSA key calls `Azure.CodeSigning.Sdk`. MSI files (Windows only) are signed via the `AzureSign.Core` package. Already-signed files are skipped: on Windows only if the signature is trusted (`CodeSign.ShouldSign`), on Linux/macOS if the PE has any certificate table. One `AzureTrustedSigner` is reused for the whole pack so the credential and certificate chain are fetched once; if the profile certificate rotates mid-pack (service reports another cert, or the signature does not verify with the cached one) the chain is refetched once and the file retried, for PE and MSI alike. Unlisted `ExcludeCredentials` are force-enabled only on Windows (Dlib parity); elsewhere SDK defaults apply, keeping SharedTokenCache/InteractiveBrowser off. After signing an MSI only signature integrity + signer certificate are checked, not trust (Private Trust profiles chain to roots Windows does not trust).

3. **Content indexing** (`PackageBuilder.BuildChunkIndex`, after signing): `Velopack.Packaging/Chunking/ChunkIndexBuilder` reads
   every file that goes into the release package once (FastCDC-gear-v1 boundaries via `FastCdc`/`GearTable`, per-chunk + per-file
   SHA-256, CRC-32) and checks its path against the rules of the target OS. The index may not exceed 64 MiB.
   - Windows. Rejected (`UserInfoException`): symlinks/junctions, any nested `*Squirrel.exe`, non-top-level
     `*_ExecutionStub.exe`, paths that differ only by case, and the NTFS path rules.
   - macOS: the signed bundle, with a symlink record per symlink. Linux: the AppImage, one file, indexed inside
     `CreateReleasePackage`. An app that breaks a rule is packed with a warning and without an index. A link that leads out of the
     package, or has a `..` after a name in its target, fails the pack instead (`EasyZip.GetSymlinkEntryTarget`): no client installs it.

4. **Package creation** (parallel): Builds multiple outputs simultaneously:
   - **Release package** (`.nupkg`): ZIP with `lib/app/` containing all app files + update binary + `sq.version` manifest, plus a `.nuspec` with metadata. This is the canonical package format.
     A symlink is an entry `<name>.__symlink` that holds the target. With a content index it is written by `Chunking/ChunkedZipWriter` instead of `EasyZip`: each indexed file is deflated
     chunk by chunk (fresh `DeflateStream` + sync flush per chunk, `03 00` final block; stored when that is not smaller), so
     every chunk is a known byte range, and the index trailer (A ‖ B transport map) is the stored, **last** entry
     `package/velopack/chunks.idx` (`idx` is added to `[Content_Types].xml`). Entry order is root metadata, then
     `lib/app/Squirrel.exe`, then the rest of `lib/**` in ordinal UTF-8 order, so old readers' first-suffix matches
     (`.nuspec`, `Squirrel.exe`) are unchanged; no data descriptors, Zip64 only when needed. `VelopackAsset.FromZipPackageNoChecksum`
     locates the trailer and the feed gets `ChunkIndexOffset/Length/SHA256`. The `Legacy*AppCanMigrate*` tests are the
     acceptance criterion for old-reader compatibility of this writer.
   - **Portable package**: On Windows: ZIP with `Update.exe`, `current/` dir, execution stub, and `.portable` marker. On Linux: AppImage (squashfs appended to runtime binary). On macOS: ditto ZIP of `.app` bundle.
   - **Setup installer**: On Windows: `setup.exe` template with the `.nupkg` appended as a bundle (offset+length header + signature). Optional MSI via WiX 5 compilation from Handlebars templates. On macOS: `.pkg` via `pkgbuild`.
   - **No delta packages**: vpk no longer creates `-delta.nupkg` files (no `--delta` option, no `vpk delta`
     commands, no vendored `zstd.exe`). Delta assets already in a `releases.{channel}.json` feed or a
     release dir (the `-delta` file name) are still parsed and kept when vpk rewrites a feed (upload/download merges), for apps
     with Velopack 1.x. The `RELEASES` file, which Squirrel and Clowd apps read, never lists them.

5. **Post-processing**: Writes `releases.<channel>.json` (asset feed for update clients) and legacy `RELEASES` file.

vpk only ships on net10.0+, so the chunk writer always runs on zlib-ng and no test asserts byte-identical repacks. The packed golden fixtures
`test/fixtures/delta-v2/ChunkTestApp-*.nupkg` + `releases.win.json` are produced by
`dotnet test --project test/Velopack.Packaging.Tests -- --filter-method "*RegenerateChunkTestAppFixtures*" -explicit only`
(xunit v3 skips `Explicit` tests without `-explicit on|only`) and pinned (Section A, contents, feed pointers) by
`ChunkTestAppFixturesMatchGenerator` and `UnixFixturesMatchGenerator`. `*.nupkg` is git-ignored: add new ones with `git add -f`.

**`--signTemplate`** (`CodeSign.Sign`): the template is a shell command, run by `cmd.exe /C` on Windows and by
`bash -c` on Linux/macOS (passed via `ArgumentList`, unescaped, so quotes/`$VAR`/backticks behave as in bash).
On bash, `{{file}}` is replaced with `'\''`-escaped single-quoted paths, closing any `"`/`'` string the
placeholder sits in so each path stays one word. Do not reintroduce template escaping.

## Dialogs (src/l18n, xdialog 4)

All Setup/Update dialogs go through `velopack_l18n` (`dialogs.rs`, `progress.rs`) on xdialog 4. At startup the
binaries call `shared::init_dialog_icon()` (`src/bins/src/shared/app_icon.rs`), which finds the `vpk pack --icon`
image already in the package — no extra packaging needed: Windows reads icon group 1 that vpk embeds into
Setup.exe/Update.exe and rebuilds an `.ico`; Linux reads `{AppImage root}/.DirIcon`; macOS reads
`Contents/Resources/{CFBundleIconFile}`. Every dialog passes it as `icon_source` (window/taskbar icon).
Info, progress and question dialogs use `XDialogIcon::Custom` (via `general_icon`, which falls back to a stock
icon when no app icon was found); warning/error dialogs keep `Warning`/`Error`.

## Windows 7 support

Our x86/x64 final artifacts — the binaries (update/setup/stub/testapp) and velopack_wix.dll (loaded by our MSI) — must
keep working on Windows 7. They are built on stable for the regular `*-pc-windows-msvc` targets, whose std statically
imports five Win8+ functions (`WaitOnAddress`/`WakeByAddressSingle`/`WakeByAddressAll`, `ProcessPrng`,
`GetSystemTimePreciseAsFileTime`), and windows-core 0.62 (still pulled in by xdialog) links `CoTaskMemAlloc`/`CoTaskMemFree`/
`CoCreateFreeThreadedMarshaler` from `combase.dll` (Windows 8+; Windows 7 has them in ole32). windows-core 0.101, which our own
crates use, links them from ole32 directly. `src/win7-shims` (`velopack_win7_shims::link_win7_shims!()`, invoked in the root of
each of those crates) defines the `__imp_` symbols for them via `global_asm!`, so the imports vanish and calls go through
shims that use the real function when present and a Win7 fallback otherwise. Do not move back to the tier 3
`*-win7-windows-msvc` targets (nightly + `-Z build-std` only, and they break on nightly).
- **Never link the shims into libraries end users link or load themselves** (velopack_libc, velopack_nodeffi): only
  into our own final artifacts that users don't consume directly.
- A new such artifact invokes `link_win7_shims!()` in its own root: the symbols have to be in the final crate's own
  object (an rlib definition loses to the import library), and `global_asm!` keeps them out of a cdylib's export
  table, unlike `#[export_name]`.
- If a new Rust version makes std import another Win8+ function, add a shim for it in `src/win7-shims` (both arch
  variants of the macro; x86 symbols are stdcall-decorated, e.g. `__imp__WaitOnAddress@16`).
- Never statically import Windows 8+ APIs; resolve them at runtime with `libloading` (see `splash.rs`/`mitigate.rs`).
- aws-lc (rustls' crypto provider) resolves `ProcessPrng` at runtime and calls `abort()` (exit code 3) when it is missing;
  `.cargo/config.toml` sets `AWS_LC_SYS_CFLAGS_<x86/x64 msvc target>=-D_WIN32_WINNT=0x0601` so it uses `BCryptGenRandom` instead.
- A new missing import shows up as setup/update exiting with `0xC0000139` (STATUS_ENTRYPOINT_NOT_FOUND) on Windows 7.
  If it comes from our own code or crates (e.g. xdialog), fix the caller there; shim only what std/windows-core link.
- CI covers this with the `win7` job in `build-tests.yml`: it boots a Win7 SP1 qcow2 under QEMU/KVM and runs
  `CrossCompile.RunCrossAppWindows7` over SSH (`VELOPACK_WIN7_SSH=user:password@host:port`). The .NET 8 TestApp
  can't run on Win7, so it uses the x64 and x86 rust testapp packages (`-rust` / `-rust-x86` artifact ids; the
  x86 testapp ships as `testapp_x86.exe`, and x86 runs under WOW64 on the x64 VM). Commands run through a scheduled
  task in the desktop session, since Win32-OpenSSH kills a session's child processes (e.g. Update.exe) on exit.
- The image is built by the private `velopack/win7-build` repo (unattended install from the stock ISO, see its README);
  every push there replaces `ghcr.io/velopack/win7-build:latest`, which the `win7` job pulls with ORAS using its own
  `GITHUB_TOKEN` (`packages: read`; this repo has Read access under the package's "Manage Actions access"). To change
  the VM (installed updates, settings, OpenSSH), change that repo, not this one.

## 32-bit ARM Linux

32-bit ARM (`RuntimeCpu.arm`, RID `linux-arm`) means **ARMv7 hard-float only**, the same baseline as .NET's
`linux-arm` and Node's armv7l builds. `UpdateNix_arm` and `testapp_linux_arm` are `armv7-unknown-linux-musleabihf`, the
libs (`velopack_libc_linux_armhf_gnu.*`, `velopack_nodeffi_linux_armhf_gnu.node`) are `armv7-unknown-linux-gnueabihf`,
and the AppImage runtime is type2-runtime's `runtime-armhf`. Soft-float (armel) and ARMv6 (Pi Zero / Pi 1) are not
supported; C# maps only `Architecture.Arm` (not `Armv6`) to `RuntimeCpu.arm`.

## Locators

Locators (`IVelopackLocator` in C#, `VelopackLocator` in Rust) resolve platform-specific paths and app metadata. Both implementations follow the same logic and must stay in sync. In both `PackagesDir` is the store (see "Store, records and prepared directories"): empty (C#: or null) means the default one, and locators write nothing. For the Rust locators see "Rust library". All locators read app identity (ID, version, channel) from a `sq.version` manifest file.

**Windows** (`WindowsVelopackLocator` / `locator.rs`):
- Discovers install by finding `Update.exe` in the parent directory of the running executable
- Layout: `{RootAppDir}/Update.exe`, `{RootAppDir}/current/sq.version`, `{RootAppDir}/current/<app files>`
- Portable mode: detected by presence of `.portable` file in RootAppDir
- Legacy fallback: if no manifest, tries parsing version from `app-{version}` directory name

**Linux** (`LinuxVelopackLocator` / `locator.rs`):
- Apps are distributed as AppImage files. When an AppImage runs, it mounts a filesystem containing the app. The locator detects this by finding `/usr/bin/` in the current exe path and extracting the mount root before it.
- Requires `$APPIMAGE` environment variable (set automatically by AppImage runtime) pointing to the .AppImage file on disk
- Layout inside the mounted AppImage: `{root}/usr/bin/UpdateNix`, `{root}/usr/bin/sq.version`, `{root}/usr/bin/<app files>`
- Never portable

**macOS** (`OsxVelopackLocator` / `locator.rs`):
- Discovers install by finding `.app/` in the current exe path, extracting the bundle root
- Layout: `{App}.app/Contents/MacOS/UpdateMac`, `{App}.app/Contents/MacOS/sq.version`
- Never portable

**TestVelopackLocator** (C# only): Mock locator for unit tests — all properties throw unless explicitly set in the constructor.

## Key Conventions

- **Do not `cd` to the repo root** — you are already there. Never prefix commands with `cd /c/Source/velopack &&`. You may `cd` into a subdirectory only if genuinely needed.
- **Test framework**: xunit v3. Test helpers in `test/PathHelper.cs` — use `PathHelper.GetFixturesDir()` for test fixture paths and `PathHelper.IsCI` to detect CI.
- **Versioning**: Nerdbank.GitVersioning (NBGV) — version derived from git height, not manually set.
- **Assembly signing**: All assemblies signed with `src/Velopack.snk`.
- **Build output**: Goes to `build/{Configuration}/{TargetFramework}/` (not default `bin/`).
- **Rust output**: `target/debug/` or `target/release/`.
- **Main branch**: `develop` (not `main`/`master`). Releases from `master`.
- **Nullable reference types**: Enabled project-wide in `lib-csharp`, `Velopack.Core`, `Velopack.Flow`, `Velopack.Build`,
  `Velopack.Packaging.Windows`, `Velopack.CommandLine.Tests` and `Velopack.Deployment.Tests`; other projects opt in per file
  with `#nullable enable`.
- **C# lang version**: The main Velopack package (`src/lib-csharp`) uses C# 9 to preserve .NET Framework compatibility; other source and test projects use C# 15.
- **Target frameworks**: `lib-csharp` (the Velopack NuGet package) targets netstandard2.0, net472, net8.0, net10.0 and net11.0. vpk and its libraries (`src/vpk/*`) target only in-support .NET (net10.0; the `vpk` tool multi-targets net10.0;net11.0), so their packages can track the newest .NET band. Tests target net10.0; `TestApp` stays on net8.0 so the lowest modern TFM of lib-csharp is exercised end-to-end.
- **Max line length**: 150 characters (C# and Rust).
- **Indent**: 4 spaces for C#, 2 spaces for XML/csproj/props, spaces everywhere (no tabs).
- **Rust formatting**: Always run `rustfmt` on Rust files after finishing edits.
- **Lock files** (`LockFile.cs`, `lockfile.rs`): share mode 0 on Windows, `flock` on Linux/macOS, so a second holder in the same
  process is refused too. The file itself stays.
- **Temporary files**: `TempUtil` (C#) and `scratch::ScratchDir` (Rust) name an entry `<32 hex>` and hold `<name>.lock` beside it while it
  is in use; an entry whose lock is free is a leftover and is swept. The C# root is `VELOPACK_TEMP`, else `<temp>\velopack` on Windows and
  `<temp>/velopack-<user>` on Linux/macOS.
- **Deleting directories in Rust bins**: use `shared::remove_dir_all` / `remove_dir_contents_except_self`
  (`src/bins/src/shared/remove_dir.rs`): std first, then on Windows a best-effort
  walkdir pass that removes everything except what is locked (on Linux/macOS std's result stands). Do not bring back the `remove_dir_all` crate (it opens every file with
  read access, which makes antivirus scan it: #1129). The fallback walks by path, so code running as SYSTEM over a
  user-writable dir (wix-dll `CleanupDeferred`) uses plain `std::fs::remove_dir_all` instead.

## Deployment Tests (test/Velopack.Deployment.Tests)

Covers every `vpk` upload/download destination (local, S3, Azure, Gitea x3 versions, GitHub) and
update-*source* tests run cross-language via small CLI harnesses in 5 languages (C# in-process,
Rust, C++, Node.js, Python — see `harnesses/`). Destinations/sources run against a local docker
stack (Gitea, GitLab, Azurite, S3Mock), except GitHub which is live and uses a 5-repo lock pool
(`caesay/velopack-test-{1..5}`).

- **Start the stack once**, then re-run tests freely (see `test/Velopack.Deployment.Tests/docker/README.md`):
  ```bash
  docker compose -f test/Velopack.Deployment.Tests/docker/docker-compose.yml up -d
  ```
  GitLab takes several minutes to become healthy on first boot; other services are up in seconds.
- Tests **self-skip (never fail)** when a service, toolchain, or token is unavailable.
- **Live GitHub tests are currently disabled** (`DeploymentTestEnv.GitHubTestsDisabled = true`): their lock-pool
  polling shares the CI token's API rate limit and starved concurrent runs. Flip the flag to re-enable.
- Live GitHub tests need the `VELOPACK_DEPLOYMENT_TEST_TOKEN` env var (on Windows a User-level
  variable works — tests also read `EnvironmentVariableTarget.User`).
- Language harnesses are built once per test session (cargo / npm / maturin venv / cmake); a
  missing toolchain skips just that language's rows.
- A source row installs version 1.0.0 for real (`InstalledAppFixture.CreateInstalledLayout`, with the update binary of the build)
  and passes when the 2.0.0 update waits to be applied (`pendingVersion` of the harness result). The file and HTTP rows
  read `RangedFeedDir`, whose checksums no package has, so only a download in ranges passes; the rows that upload the feed to a
  service use the true feed. `CppSourceTests` runs a C++ subclass of `IUpdateSource` with and without a range method (the
  harness source kind `custom`).
- **Avoid running test projects in parallel processes** — the C# TestApp is published once per
  test process (cached in `Velopack.TestCommon.TestApp`; the test string is injected via a
  `test_string.txt` file at pack time, not compiled in), but that publish still writes referenced
  projects' outputs to the shared `build/{Configuration}/` dir, so concurrent processes can race.

## CI runners

- macOS jobs run on the self-hosted `caesay-runners` pool, `runs-on: csr-mac-arm64-<size>` (a size suffix is required, or the
  job queues forever). Use `sm` by default and `md` for the long-running `vpk*` test jobs.
- `build-samples.yml` is the exception: its macOS jobs use GitHub-hosted runners (`macos-latest`, or `xcode-27` for MAUI, whose
  workload needs a newer Xcode). They only run on the `develop` branch itself, not on PRs or `master`.
- Windows and Linux jobs use GitHub-hosted runners. Blacksmith is no longer used.
- In `build-tests.yml` a failed test step must not hide the ones after it: gate later test steps on
  `!cancelled() && steps.<setup id>.outcome == 'success'`. nextest's `ci` profile has `fail-fast = false` for the same reason.
- The `Check lib-rust` step compiles `tests/source_custom.rs` with the default features, so a custom source of another crate keeps
  compiling without `public-utils`.
- MSI tests belong in `Velopack.Packaging.Tests`: the `vpk-pack` job runs `Velopack.Pack.Tests` with only `velopack_bins` built, so
  there is no `velopack_wix.dll`.

## Supply-chain audit

- `.github/scripts/supply_chain_audit.py` audits advisories for Rust (`cargo deny`), npm (`src/lib-nodejs`) and Python (`src/lib-python`, pip-audit).
- PR/push builds (`build-tests.yml` → `supply-chain`) gate on `cargo deny check bans licenses sources`, but only fail on advisories the change **introduces** vs the base commit (`diff --base`); pre-existing ones are warnings.
- `supply-chain.yml` runs daily on `develop` (`report`) and keeps one open issue labelled `supply-chain` while advisories exist, closing it when clean. Fix those on `develop` directly.

## Python type stubs (lib-python)

`src/lib-python` ships a committed `velopack.pyi` (PEP 561 stubs, generated by `pyo3-stub-gen`) plus a `py.typed` marker; maturin bundles both into the wheel via the `[tool.maturin] include` list. Regenerate after any change to the lib-python public API:

```bash
cd src/lib-python
cargo run --no-default-features --features stub-gen --bin stub_gen   # writes velopack.pyi
```

- The DTO stubs/docstrings come from `///` comments on the Rust structs and are emitted by `src/code-generator/Templates/python_asset.hbs` — regenerate `types.rs` with the code-generator, do not hand-edit it.
- **Python ≥ 3.10** is the minimum, both for the shipped wheel (`requires-python = ">=3.10"`, `abi3-py310`) and for stub generation (pyo3-stub-gen references `Py_3_10` types). The generator builds `--no-default-features` (abi3 OFF) against the real interpreter. If only an older `python3` is on PATH, point pyo3 at a newer one, e.g. `PYO3_PYTHON=$(uv python find 3.12)`.
- pyo3 features are split so this works: the default `extension` feature enables `pyo3/extension-module` + `abi3` + `abi3-py310`; `--no-default-features --features stub-gen` turns those off and pulls in the optional `pyo3-stub-gen`. CI (`build-python.yml` → `stub-check`, on Linux) fails if `velopack.pyi` is stale.
