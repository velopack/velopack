# Darling: running macOS binaries on Linux

**Verdict: not viable for vpk.** Darling itself works: it built, and it ran Velopack's own `UpdateMac`. But the tools vpk calls are not in it.
They are stubs, cut-down rewrites or missing. Using Apple's real ones would mean copying proprietary binaries, which Apple's licence does not
appear to allow off a Mac, and it would need a near-privileged Linux x64 host.

Tested with [Darling](https://github.com/darlinghq/darling) v0.1.20260608, built from source on Ubuntu 24.04 x64 (kernel 6.18), December 2026.
No Apple binary was downloaded or run, so nothing here shows how Apple's real `codesign` or `pkgbuild` would behave under Darling.

## The tools vpk needs

Paths are in the Darling source tree. "Ran" is what happened in our build.

| Tool | Status | Source | Ran |
|---|---|---|---|
| `codesign` | **stub** | `src/tools/codesign.c` | prints "DID NOT ACTUALLY VERIFY THE SIGNATURE...", **exits 0**, signs nothing |
| `spctl` | **stub** | `src/tools/spctl.c` | prints nothing, **exits 0** for any file |
| `ditto` | **stub** (bash) | `src/ditto/ditto` | `-rsrc a b` runs `cp -a`; vpk's `-c -k --keepParent` fails: "Bad argument #1" |
| `pkgbuild`, `productbuild`, `productsign` | **missing** | none; `PackageKit` classes only log "Stub called" | command not found |
| `notarytool`, `stapler` | **missing** | none | `xcrun` cannot find them |
| `plutil` | **missing** | two copies in the tree, neither built | command not found (`PlistBuddy` works) |
| `pkgutil` | partial rewrite | `src/external/installer/src/main-pkgutil.cpp` | lists receipts; no `--expand` or `--check-signature` |
| `installer` | real rewrite, no signature check | `src/external/installer` | **installed the `.pkg` made by `osx-cross`** |
| `lsbom` | partial rewrite | `src/external/installer/src/main-lsbom.cpp` | lists only the top folder of our Bom, with no options, modes or sizes |
| `xar` | real (Apple source), broken here | `src/external/xar` | lists our `.pkg`; writes two of its six files as 0 bytes, yet exits 0; cannot read an archive it made |
| `xcrun` | real (launcher only) | `src/clt/xcrun.c`, `src/xcselect` | works, finds only Darling's own tools |

The `codesign` and `spctl` stubs are the dangerous ones: a script would report success with nothing signed or checked.

The two files `xar` emptied are intact in our package: every checksum in its table of contents matches when read with Python.
A successful `installer` run is weak evidence, as it ignores signatures. The check on a real Mac is the one that counts.

## What ran

| Program | Result |
|---|---|
| `uname -a` | `Darwin localhost 20.6.0 Darwin Kernel Version 20.6.0 x86_64` |
| `sw_vers` | macOS 11.7.4, build "Darling" |
| `UpdateMac --version` / `--help` (Velopack 1.2.161, x64 half) | fails: no AppKit in the `cli` build. **Works** with empty stand-ins for 7 missing GUI frameworks. Applying an update was not tried |
| Self-contained .NET 10 app, `osx-x64` | **fails**: `GC: Failed to initialize GCToOSInterface`, after also needing a descriptor limit of 10240 |
| Self-contained .NET 8 app, `osx-x64` | **fails**: the connection to `darlingserver` is lost |

So Darling could not serve as a macOS test runner for .NET apps either.

## One surprise: Apple's signing code works, partly

Darling builds Apple's open-source Security framework. A 30-line C program calling its private `SecCodeSigner` API ad-hoc signed `UpdateMac`,
both x64 and arm64 halves. A separate Python check of every page hash passed. It stops there:

- `.app` bundles fail with error 100102 (operation not supported).
- `security import` of a `.p12` hung until killed, so signing with a certificate was not reached.
- Verifying its own signatures fails with error 100022 (invalid argument).
- That source is readable, so it is a good reference for `osx-cross` and `osx-managed`. It is not a reason to ship Darling.

## What it needs to run

`darling` must run as root (it is installed setuid root). It creates namespaces and mounts an overlay, `/dev/shm` and `/proc`.

| Docker options | Result |
|---|---|
| none, as root or as a normal user | **fails**: "Cannot unshare UTS and IPC namespaces" |
| `--cap-add SYS_ADMIN`, as root | works |
| `--cap-add SYS_ADMIN`, as a normal user | fails |
| `--privileged`, as root or as a normal user | works |

The prefix (`DPREFIX`) cannot be on the container's own overlay filesystem. These runs used `--tmpfs`.

## Could vpk use it?

- **Apple's licence.** Darling is GPLv3 and can be used freely. Signing and packaging would still need Apple's tools, some from macOS and some from
  Xcode. From memory, both licences limit use to Apple-branded computers. The text could not be checked (apple.com is blocked here), so
  get legal advice before relying on this either way. Darling's `clt_install.py` does offer to download Apple's command line tools.
- **arm64 hosts: no.** The loader stops with `#error TODO: aarch64` (`src/startup/mldr/mldr.c`). arm64-only macOS programs will not run either.
- **Windows hosts: no**, except inside WSL. The source has WSL workarounds; not tried.
- **Size.** 272 MB installed for the smallest useful set, 480 MB as a Docker image (108 MB compressed). `osx-cross` is about 9 MB.
- **CI.** Building took about 20 minutes on 3 cores from 5 GB of source. Rootless and unprivileged runners cannot run it.
- **Speed is fine.** Once started, a command takes about 75 ms.

PR #1065 (through `rcodesign`) and `osx-cross` sign for real, as an ordinary user, with no Apple software. Darling offers nothing over them.

## Reproducing

```bash
cmake -DCOMPONENTS=cli -DTARGET_i386=OFF -GNinja .. && ninja   # do not set CMAKE_BUILD_TYPE=Release, it breaks objc4 and dyld
DESTDIR=$PWD/root cmake --install .                            # copy root/usr into an ubuntu:24.04 image
docker run --privileged --tmpfs /p:exec -e DPREFIX=/p/d <image> darling shell uname -a
```

- The `cli` set fails to link `secd`. Comment out `CoreData` in `src/external/security/keychain/securityd/CMakeLists.txt`.
- Darling leaves a server running that holds the output open, so piping `darling shell` hangs. Write to a file instead.
- The Swift libraries were git-lfs placeholders in this build. Swift programs were not tried.
