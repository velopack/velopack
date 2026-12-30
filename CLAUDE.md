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
│   ├── Staging/         # Downloads and applies updates with the update binary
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
├── Velopack.Pack.Tests/         # End-to-end tests: pack, install and update the test apps
├── Velopack.CrossCompile.Tests/ # Packages that are made on one OS and run on another, Windows 7 included
├── Velopack.CommandLine.Tests/  # CLI command parsing tests
├── Velopack.Deployment.Tests/   # vpk destination + cross-language update-source tests (docker stack)
├── Velopack.TestCommon/         # Shared test utilities (PathHelper, TestHelper, TestApp, StaticFileServer)
├── TestApp/                     # Test application used by integration tests
├── fixtures/                    # Test fixture files
└── GlobalUsings.cs              # Shared usings (linked into all test projects)
samples/                         # Example apps (C#, C++, Node.js, Python, Rust)
```

## Architecture

**Core libraries**: `lib-csharp` and `lib-rust` are the two core libraries and must be kept in sync. Other language bindings (Node.js, Python, C++) are built on top of `lib-rust`. The libraries invoke the update binaries (`src/bins/` — e.g. `update.exe`) to perform actual install/update operations.

**Backwards compatibility**: Changes to the CLI/binaries must be backwards compatible, because older library versions shipped with apps in the field may call newer executables, and a newer library may find an older updater.

### Updates

An update goes from any version to any version in one step, also to a lower one or to another channel. The library checks the feed and
downloads; the update binary that is installed builds the new version on the disk of the app, replaces the app with it, and deletes what is
no longer needed. It is the same on every OS and for every library (C, C++, Node and Python are built on `lib-rust`):

1. **Start** (`VelopackApp.Run`): runs the hooks that the updater starts the app for (`--veloapp-install`, `-updated`, `-obsolete`,
   `-uninstall`, each with a version; Windows only, stopped after 15 to 60 s). Then it applies an update that is downloaded and newer, unless
   auto-apply is off or `VELOPACK_RESTART` says that the updater started the app. It starts `sweep` in the background at the first run
   (`VELOPACK_FIRSTRUN`) and once a day, and runs `OnFirstRun` / `OnRestarted`.
2. **Check** (`CheckForUpdates`): the highest `Full` asset of the feed. A lower version, and the same version of another channel, count only
   with `AllowVersionDowngrade`.
3. **Download** (`DownloadUpdates`): runs `stage` in rounds and downloads what each run asks for, mostly ranges of the package.
4. **Apply** (`ApplyUpdatesAndRestart`): starts `apply-prepared` and exits the app. The updater swaps the app with the prepared version and
   starts it again. An update that was not downloaded is an error. An update that is not to a higher version is never pending: the app has
   to name it.

**Apps with Velopack 1.x** have to update to packages of this vpk, with their own library and mostly with the new updater. For them the
commands `apply`, `patch`, `start`, `uninstall` and their options are frozen, the package is a normal nupkg, and a feed keeps the `Delta`
assets of an old vpk (the libraries ignore them).

#### Store, records and prepared directories

- **Store** (`lib-rust/src/store.rs`, `lib-csharp/Staging/StorePaths.cs`): the per-user directory for small state. Windows
  `%LocalAppData%\velopack`, macOS `~/Library/Application Support/velopack`, Linux `${XDG_STATE_HOME:-~/.local/state}/velopack`.
  `PackagesDir` of a locator replaces it. It holds `updates/<id>.json` (records), `areas/`, `apps/<AppId>/` (`lock`, `.betaId`, `legacy/`),
  `tmp/` and `sweep.stamp`. On Linux and macOS nothing is written to a store that another user owns (`check_owner`: `sudo` that keeps `$HOME`).
- **Prepared directory** `.velopack-<32 hex id>` (`bins/src/prepared/`): everything big of one update. It is at **home**, on the disk of the
  app: in the root on Windows, beside the bundle or the AppImage elsewhere. Only when creating it there is denied it is in `{store}/areas`,
  and never for an elevated process. The new version in it is `current`; Windows also has `updater/` and `stubs/`. `files.txt` lists all
  of it with hashes.
- **Record** (`store::Record`): `AppId`, `Root`, `State`, `BaseStamp`, `FilesSHA256` (of `files.txt`), `Asset`. `Downloading` is continued by
  the next download of the same asset, `Ready` can be applied, `Garbage` is being deleted. Only the update binary writes records. A record is
  written before its directory is created and deleted after the directory is gone, so no kill leaves a directory that nobody knows.
- **`BaseStamp`** is size and time of the manifest file of the installed app (Linux: of the AppImage) when the update became ready. The update
  is only for that installed version: with another stamp it is garbage. An app is **complete** when that file exists.
- **One lock per app**, `apps/<AppId>/lock`: whoever downloads or applies an update, or marks one as garbage, holds it. The directory of garbage
  can be deleted without it. Whoever replaces `current` on Windows also holds `Root\.velopack_swap_lock`.
- **Contracts**: apps with different Velopack versions share one store, and the versions of library and updater differ. The record, the name
  of the directory, `old/` in it and `ranges.bin` are pinned by `test/fixtures/store-v1/`; a record of another `Format` is left alone. The
  `VPK:` lines and exit codes of `stage` are such a contract too.
- **Deleting** goes through `prepared::dir::remove_dir` alone. It takes only a real directory (on Linux also a file) with exactly such a name
  and never follows a link. If the directory holds the previous version in `old/` and the app is not complete, it puts that back
  (`recover::restore`) and deletes nothing.

#### Commands of the update binary (`src/bins/src/commands/`)

`update.exe` uses clap `ignore_errors(true)`: unknown arguments are silently dropped, so every command checks its own.

- **`stage --rootDir R --storeDir S --parentPid P [--whole]`** (`delta/stage.rs`) gets the feed asset as JSON on stdin and builds the update as
  far as it can with what is on disk, so a run after a kill is like any other. It takes no lock (its parent has it) and ends with its
  parent. It prints `VPK:STAGE 1` first, `VPK:AREA <dir>`, `VPK:PROGRESS <percent>`, `VPK:NEED <offset> <length>`, `VPK:NEED-PACKAGE`,
  `VPK:ERROR <text>`. Exit code 0: ready; 3: download what it named and run it again; 2: the package or its index cannot be used; 4: the disk
  failed; 1: anything else.
  - The library appends each needed range to `ranges.bin` in the directory. First comes the index of the package. Then the installed files
    that the index also lists are chunked in the same way (FastCDC), and each new file is written from installed and downloaded chunks.
    Every chunk and every file is verified before the file is renamed into the tree, so what is in the tree is complete. Ranges closer
    than 32 KiB are joined into requests of up to 1 MiB; one chunk or the index can be larger.
  - `--whole` builds from `package.nupkg` in the directory, and does not read the index.
  - A new download ends an unfinished one of the root, but an update that is `Ready` stays until another one is (#1167).
- **`apply-prepared --id I --rootDir R --storeDir S [--waitPid N] [--norestart] [-- args]`** takes the lock of the app and checks the
  directory against `files.txt` while the app exits; an update with any difference is deleted. After the swap it starts the app again,
  and only then deletes the previous version (#1129). Whatever fails, the app is started again (`apply::restart_after`), with
  `VELOPACK_RESTART`, so a failing update cannot loop.
- **`sweep --storeDir S [--rootDir R]`** repairs the app at `R`, deletes what Velopack 1.x left of it (packages directories, never one that is or
  holds the store in use, and in `/var/tmp` only the user's own: `store::old_packages_place`), and then deletes updates of every app of the
  user: garbage, downloads that nobody continued for 30 days, updates whose app is gone or was replaced, and directories without a record
  after 30 days. It never waits for a lock and leaves the update of an app on a disk that is not connected. An elevated process or
  root handles only records of its own root.
- **`apply [--package F]`** is what libraries of 1.x start. It builds the tree of `F` like `stage --whole` and swaps it in like
  `apply-prepared`. Without `--package` it takes the update that is ready, else the newest package in `--packageDir` or, except on
  Linux, the old packages folder.
- **Setup** (`install.rs`) does the same with the package that it contains, and keeps no package. A failure before the swap leaves an existing
  install as it was.
- **`uninstall`** and the `UserCleanupDeferred` action of the MSI delete the updates and the folder of the app in the store (`remove_updates`).
- `recover` (`prepared/recover.rs`) runs before `start`, `apply`, `apply-prepared`, `uninstall` and Setup look for the app: after a kill
  between the two renames of a swap there is none. In a root that the user may not write it runs `sweep --elevatedChild` with `runas`, the
  only case in which starting an app prompts.

#### The swap

The contract of `apply_prepared_impl` is the module comment of `apply_prepared.rs`.

- **Windows** (`swap_windows.rs`): `current` → `<dir>\old`, `<dir>\current` → `current`, then stubs and updater. A running `Update.exe` is
  renamed to `Update.exe.old`. Hooks, registry and shortcuts are in `apply_prepared_windows.rs`.
- **Windows, root not writable**: the updater starts itself with `runas` as `apply-prepared --elevatedChild`, which opens no store and gets
  everything by argument. Before the app is stopped it takes the update into `Root\.velopack-<id>`: `current` is moved, or copied when it is on
  another volume or in use, and checked there against the list that the parent verified. `prepared/adopt.rs` gives a moved tree the owner
  and access rights of the root. It works on handles and refuses links, junctions and files with a second name: never set
  security by path, that follows links. A handle that the user opened before keeps its rights; that is accepted.
- **macOS**: bundle and `current` are exchanged in one step (`RENAME_SWAP`), or with two renames on a volume that cannot do that.
- **Linux**: `current` is renamed over the resolved path of the AppImage.
- **macOS and Linux, more rights needed** (`elevate_unix.rs`): one constant script runs as root through `osascript` or `pkexec`. Names are
  only ever its arguments, never part of its text. Linux passes the image as standard input, as a file and not a pipe.

#### The download in the libraries (`lib-rust/src/staging/`, `lib-csharp/Staging/`)

Both libraries do the same with the same numbers; change them together. Only the entry points use the module (C# locators its
`StorePaths`), and it knows no kind of source (`boundary.rs`, `ModuleBoundaryTests.cs`).

- **The loop** (`staging::download`, `UpdateDownloader`): ranges, unless the feed says nothing of an index or the C# app overrides
  `VerifyPackageChecksumAsync`, whose check has to see the package. The one fallback is the whole package from the same source: when the
  source has no ranges, no range arrived in the whole call, `stage` exits with 2, or five runs were not enough. When ranges have arrived and
  the connection then fails for good, the call fails and the next one continues (#1102). A whole package gets 3 attempts.
- **Ranges** (`fetch.rs`, `RangeFetcher`): 4 requests at once, 8 retries for each with growing random waits (up to 30 s), and every range that
  arrives gives all of them their retries back. "Not supported" and a result of another length end the ranges at once.
- **Sources do all downloading.** The range method makes one plain request; its contract is its doc comment
  (`IUpdateSource.DownloadReleaseEntryRange`, `UpdateSource::download_release_entry_range`, and the C callback and the C++ virtual method with
  the same text). The built-in HTTP requests (`HttpRangeReader.cs`, `download::RangeClient`) want `206` with the exact range, follow redirects
  by hand with `Authorization` only for the first origin, keep the final URL until it is refused, and honour `Retry-After` up to a minute.
- **Requests** fail after 30 s without headers or without a received byte. A release feed gets 3 attempts. In the Rust git sources a release
  without a feed file is skipped, and any other failure fails the check: a partial feed could hide an update or offer a downgrade.
- **Legacy mode** (`legacy.rs`, `LegacyUpdater`): an app with a new library can still have an updater of vpk 1.x, which has no `stage`. It gets
  the whole package in `Root\.velopack-legacy` (Windows) or `{store}/apps/<AppId>/legacy`, and `apply` installs it: of the installed updater,
  on Windows of the one in the package, which is extracted only then, after the package was verified once more. An elevated process never
  looks in the store. `--rootDir` and `--packageDir` come last, because an updater that does not know them reads no argument after them, and
  Linux gets no `--rootDir`. The first update with a new updater ends the mode.
- **File names** of a feed can have folders or be URLs (#596). Only the last segment becomes a local name (`GetSafeFilename`,
  `misc::get_safe_filename`).
- **TLS in lib-rust**: ureq + rustls with aws-lc-rs. `download.rs` trusts Mozilla's roots, for out-of-date systems like Windows 7, and those of
  the OS, for proxies that inspect TLS.

#### Chunk index

The last, stored entry of a package, `package/velopack/chunks.idx`: every file with its chunks and hashes, and where each chunk is in the
package. `ChunkIndexOffset`, `ChunkIndexLength` and `ChunkIndexSHA256` of the feed asset point at it. vpk writes it
(`Velopack.Packaging/Chunking/ChunkIndex.cs`), and the update binary is its one reader (`bins/src/delta/index.rs`, which takes the path rules of
the OS). An index that cannot be used never blocks an update. The fixtures are described in `test/fixtures/chunk-index/README.md`.

The rules for names and link targets are in `lib-rust/src/names.rs`, for the index, a whole package and `files.txt` alike;
`names::create_link` is the one place that makes a link of a package.

An upload by an older vpk rewrites the feed without the pointers, and clients then download whole packages. Do not mix vpk versions on a channel.

#### Tests of updates

- **End to end**: `Velopack.Pack.Tests/UpdateE2ETests.cs` and `UpdateOverHttpE2ETests.cs` with the C# and the Rust test app on every OS
  (`InstalledTestApp`), `Legacy*AppCanMigrate` from apps of 1.x and older, `OldUpdaterTests` for legacy mode, `CrossCompile.cs`.
- `ReleaseFeedHelper.CorruptFullAssetChecksums` makes the checksums of the packages in a feed wrong: then only an update from ranges can pass.
- Nothing may be started in an install folder on Windows while an update is applied, not even to ask for the version. The updater deletes the
  prepared directory last, so wait for that (`TestHelper.WaitUntilApplied`).
- The libraries in a test app use the real store of the user: give each app an id of its own and call `TestHelper.DeleteAppState`.
- **Update binary** (`src/bins/tests/`): `stage`, `delta_index`, `sweep`, `apply_prepared`, `apply_windows`, `apply_unix`, `commands` (Setup,
  `apply`, `patch`; Setup needs `--features windows`), and `library`, which runs lib-rust against the built binary. `elevated` and the current
  time are arguments, so no test needs rights or old files. The real prompts (`runas`, `pkexec`, `osascript` with administrator privileges)
  have no test.
- **Debug builds only**: `VELOPACK_FAILPOINT=<name>` ends the process at `failpoint::hit(name)`, and `VELOPACK_TEST_STORE` replaces the
  default store. A test that runs the binary passes `--rootDir` and `--storeDir`.
- **C#** (`Velopack.Tests/Staging`, `UpdateManagerTests.Staging.cs`) runs the real updater: `cargo build` first (Windows:
  `--features windows`). `VelopackApp.Run` sets the process-wide `VelopackLocator.Current`, so keep tests of it in `UpdateManagerTests` and call
  `RunVelopackApp`.
- **lib-rust**: `cargo test -p velopack --features public-utils`. Retries wait through an argument, so no test waits for one.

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
`test/fixtures/chunk-index/ChunkTestApp-*.nupkg` + `releases.win.json` are produced by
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

Locators (`IVelopackLocator` in C#, `VelopackLocator` in Rust) resolve platform-specific paths and app metadata. Both implementations follow the same logic and must stay in sync. In both `PackagesDir` is the store (see "Store, records and prepared directories"), and empty (C#: or null) means the default one. The only thing that locators write is the id for staged rollouts, `.betaId` there. All locators read app identity (ID, version, channel) from a `sq.version` manifest file.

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
- **Test framework**: xunit v3. Test helpers are in `test/Velopack.TestCommon` — use `PathHelper.GetFixturesDir()` for test fixture paths and `PathHelper.IsCI` to detect CI.
  Copy a program that a test starts with `PathHelper.CopyExecutable`: after `File.Copy` Linux can refuse to start it ("Text file busy").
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
  and passes when the 2.0.0 update waits to be applied (`pendingVersion` of the harness result). The file, HTTP and
  GitLab rows read `RangedFeedDir`, whose checksums no package has, so only a download in ranges passes; the Gitea and GitHub rows
  upload with vpk, which writes the true feed. `CppSourceTests` runs a C++ subclass of `IUpdateSource` with and without a range method (the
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
