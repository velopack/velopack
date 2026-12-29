# Other ways to pack macOS apps on Linux

What else could replace `codesign`, `pkgbuild`, `productbuild`, `ditto` and `notarytool`, besides the three options already on the table: the
Rust helper (`osx-cross`), the C# version (`osx-managed`) and Darling. Everything marked **tried** was run on Ubuntu 24.04 x64 in December 2026.
Nothing here has been opened on a Mac, and nothing was notarized.

## Ranking

| # | Option | Gives | Verdict |
|---|---|---|---|
| 1 | Rust helper as one binary per host platform | sign, zip, pkg, notarize, staple | **Do this** if the Rust helper is chosen. Same delivery as `UpdateNix`. Tried: a static musl build works |
| 2 | Bundle on Linux, sign on a Mac | everything, with Apple's own tools | **Document it now.** Most of it exists already. Still needs a Mac |
| 3 | Signing key in a cloud vault | no `.p12` file on the build machine | **Worth adding later** to whichever signer wins. vpk has the building block |
| 4 | Rust helper as one WebAssembly file | sign, zip, pkg from one 3.7 MB file | **Works, but a poor trade**: a 16-30 MB runtime per platform, slower, no network. Tried |
| 5 | `.dmg` as an extra download | the familiar drag-to-Applications window | **Possible, optional.** Does not replace the `.pkg`. Tried; needs a Mac to confirm |
| 6 | Signing service in Velopack Flow | no signing setup for users | **A product decision**, not a shortcut: it needs one of the signers anyway |
| 7 | rcodesign's remote signing | the key stays on a colleague's machine | **Not for unattended builds**; its author calls it alpha and unaudited |
| 8 | quill, zsign, ldid | Mach-O signing only | **No**: each covers less than the crate already used |
| 9 | .NET's own Mach-O signer | ad-hoc signatures only | **No**: internal API; read it as reference |
| 10 | macOS in a VM on Linux | everything | **No**: licence |

One find belongs in the test suite whichever option wins: Electron's `@electron/osx-sign` now has its own `.pkg` writer in JavaScript, see
[below](#an-independent-pkg-writer-to-test-against).

## 1. One helper binary per platform

- **Gives:** the current proof of concept, delivered like `UpdateNix_x64` and `update_x64.exe`: built in `build-rust.yml`, shipped in `vendor/`.
- **Evidence (tried):** the POC binary needs glibc 2.38, so it would not start on Ubuntu 22.04. A static `x86_64-unknown-linux-musl` build
  succeeded without source changes (8.8 MB) and made the same signed app and the same package contents as the glibc build.
- **Compromises:** about 8.7 MB per platform, 2.9 MB compressed. Windows and arm64 builds were not tried. On Windows the file modes have to be guessed.
- **Maintenance:** one more crate in jobs that already build for these targets. The clean musl build took 5 minutes on 4 cores.
- **Licence:** `apple-codesign` is MPL-2.0: fine to ship, but changes to its own files must be published.

## 2. Bundle on Linux, sign on a Mac

- **Gives:** Apple's tools do all the signing; the Mac is only needed for the last step.
- **What exists:** `vpk [osx] bundle` already runs on every platform, before this work too; only `pack` was limited to macOS (`Program.cs`).
  So this works without new code:

  ```bash
  vpk [osx] bundle --packId my.app --packVersion 1.0.0 --packDir publish --mainExe MyApp --outputDir out     # Linux
  tar -czf app.tgz -C out MyApp.app                                                                          # keeps modes and links
  vpk [osx] pack --packId my.app --packVersion 1.0.0 --packDir MyApp.app --mainExe MyApp --signAppIdentity …  # Mac
  ```

- **Why not sign finished releases:** signing changes the files, so the `.nupkg`, the deltas, the zip and the checksums in `releases.json` would
  all have to be made again. A `vpk [osx] sign` command would in effect be `pack`. Passing on the bundle is the better cut.
- **Compromises:** still a Mac, and two CI jobs. Use `tar`: a plain artifact upload can lose the executable bits.
- **Evidence:** the Linux half runs in `osx-cross/scripts/e2e-linux.sh`. The Mac half is vpk's normal path; the hand-over itself was not tried.

## 3. Signing key in a cloud vault

- **Gives:** the Developer ID key can live in Azure Key Vault, AWS KMS or similar. Signing needs only a small RSA operation per file from it.
- **What exists:** vpk signs Windows files this way on Linux today: `Velopack.Packaging.Windows/Signing/RemoteRsa.cs` is an `RSA` whose private
  operation runs elsewhere, passed to `CmsSigner`. `osx-managed` uses the same `CmsSigner`, so it would fit with little work. In the Rust helper the
  key is behind the `KeyInfoSigner` trait, so each vault would need its own client there.
- **Compromises:** one request per Mach-O file and per package. The user must create the certificate request from the vault's key.
- **Evidence:** from reading the code; not tried.

## 4. Rust helper as WebAssembly

- **Gives:** one file for every host, run inside vpk by the Wasmtime NuGet package.
- **Evidence (tried):** `cargo build --target wasm32-wasip1` fails as is, on C code (`lzma-sys`), HTTP and TLS crates, and calls WASI lacks. With
  six dependencies stubbed through `[patch.crates-io]`, notarization left out and one line of `apple-codesign` disabled, it builds. Run from .NET with
  Wasmtime 51.0.2:

  | Test | Result |
  |---|---|
  | Ad-hoc sign the test app | every file identical to the native helper's |
  | Sign with a `.p12` | completes |
  | `.pkg` | same sizes, checksums and links; file modes differ on 348 of 377 entries |
  | Zip | same contents; the same 348 modes differ |
  | Timestamping | fails: no network in this WASI version |
  | Time to sign | 6.8 s instead of 0.5 s, 3-4 s of it compiling the module |
  | Running it in Node 22 instead | the first build crashed Node; not looked into |

- **Compromises:** Wasmtime's native library is 16-30 MB per platform, about 145 MB for the six it ships, against 8.7 MB for the native helper. vpk
  would have to make the timestamp, notary and stapling requests itself. WASI hides
  file modes, so links become 755 instead of 777 and the runtime's `.dll` files 644 instead of 744. The executables keep 755.
- **Maintenance:** the stubs must follow every `apple-codesign` update. **Licence:** Wasmtime is Apache-2.0 with the LLVM exception.
- If one file for all hosts is the goal, `osx-managed` gets there without a runtime to ship.

## 5. A `.dmg`

- **Gives:** the usual drag-to-Applications download.
- **Evidence (tried), no root and nothing mounted:** `xorriso -hfsplus on` writes the app and an `/Applications` link into an HFS+ volume,
  `fsck.hfsplus` repairs one free-block count, and [19 lines of Python](#appendix-dmg-wrapper) wrap it as a compressed `.dmg`. `fsck.hfsplus` then
  reports the volume OK, `7z` extracts an app identical to the original (also with nested frameworks), and `apple-codesign` signs the image.
  It takes 10 seconds; the result is 35.4 MB, as large as the `.pkg`.
- **Unverified:** that current macOS mounts it. I expect so, since macOS still reads HFS+, but only a Mac can tell. The signature carries no team ID, which
  may matter for notarization.
- **Avoid plain ISO images:** `genisoimage` writes ISO 9660 or old HFS, not HFS+. An
  [Apple forum post](https://developer.apple.com/forums/thread/806992) describes a notarized package that installed as "damaged" from such an image.
- **Compromises:** no licence or welcome pages, no choice of install folder, no postinstall script, so no start with `VELOPACK_FIRSTRUN`. An app started
  from the image sits on a read-only volume and cannot update. The portable zip already offers installation by dragging.
- **Licence and maintenance:** `xorriso` is GPL and `hfsprogs` APSL, so vpk should not bundle them casually. Shipping this means writing a small HFS+ writer.
- **To check on a Mac:** `hdiutil attach hello.dmg`, `codesign --verify --deep --strict "/Volumes/Hello App/Hello.app"`, then copy the app out and run it.

## 6. Signing service in Velopack Flow

- **Gives:** users upload an app and get signed, notarized packages, from any host.
- **Two shapes:** Flow keeps the user's Developer ID key (in a vault, option 3) and signs on Linux; or Flow runs Macs and uses Apple's tools.
- **Compromises:** Velopack becomes responsible for customers' keys, abuse and uptime. Signing everyone's apps with Velopack's own certificate is not
  advisable: one bad app could get it revoked for all.
- **Evidence:** reasoning only. Check Apple's developer agreement before holding customers' keys.

## 7. rcodesign's remote signing

- **Gives:** the build machine opens a session; someone with the key joins it and signs. Messages are encrypted end to end through a relay server.
- **Compromises:** a person must join every build. The default relay is the author's own server. The crate's documentation says the feature "is considered
  alpha" and that its cryptography "has not yet undergone an audit". Option 3 solves the same problem without a person.
- **Evidence:** the documentation and source shipped in `apple-codesign` 0.29.0. Not tried.

## 8. Other open source tools

| Tool | Licence | What it lacks here |
|---|---|---|
| [quill](https://github.com/anchore/quill) 0.7.1 (Go) | Apache-2.0 | **Tried.** Signs and notarizes single files. On an `.app` it stops with "is a directory"; its source has no `CodeResources` and no `.pkg` support. 39 MB |
| GoReleaser | MIT, paid Pro | Signs with quill. Its `.dmg` and `.pkg` output is Pro only (search result; its site was not reachable) |
| [zsign](https://github.com/zhlynn/zsign) (C++) | MIT | Made for re-signing iOS apps with provisioning profiles. I found no sign of Developer ID or `.pkg` support. Not tried |
| ldid | not checked | From memory: ad-hoc and iOS signing, no notarization or `.pkg` |
| [go-macho](https://github.com/blacktop/go-macho) | not checked | A Mach-O library, not a packager |
| electron-builder 26.18 | MIT | Skips its signing setup unless it runs on macOS, and runs Apple's `productbuild` and `hdiutil` |
| rcodesign | MPL-2.0 | What PR #1065 calls. No `.pkg` creation |

### An independent `.pkg` writer to test against

`@electron/osx-sign` 2.7.3 (BSD-2-Clause, 2,000 lines of JavaScript) builds a `.pkg` on Linux with `implementation: 'js'`. It is unsigned, since signing still
needs Apple's `productsign`. Its README says the output is tested against Apple's tools: identical uncompressed payloads and identical `lsbom` output.

**Tried:** the same app through it and `osx-cross pkg`. The unpacked payloads are identical, and 376 of 377 BOM lines match. The remaining line is the root
folder: mode 40755 in ours, 0 in theirs, which they say is what `pkgbuild` writes. This is a cheap Linux check of our BOM, in between runs on a Mac.

It rejected vpk's `Info.plist` until I removed the byte order mark at its start. macOS accepts the mark, but writing the file without it is safer.

## 9. .NET's own Mach-O signer

- **Gives:** `Microsoft.NET.HostModel` (MIT) signs the app launcher when `dotnet publish` runs on Linux. The published test app does arrive with an ad-hoc signature.
- **Why not:** the signing classes are internal, and the NuGet package stopped at a 5.0 preview. The listed classes have no parameter for a certificate,
  entitlements or the hardened runtime, and nothing for bundles. All of these are needed for notarization.
- **Use:** compare `osx-managed/MachO.cs` with it.

## 10. macOS in a VM on Linux

- **Gives:** Apple's real tools.
- **Why not:** Apple's macOS licences allow up to two extra virtual copies on a Mac you own or control. That does not cover a Linux server on other hardware,
  nor most cloud build machines. I could not open the current licence text here; have it checked before relying on this. Renting a hosted Mac is simpler.

## Suggested order

1. Choose between the Rust helper (option 1) and `osx-managed` based on the Mac test results.
2. Document option 2 now, for people who already have a Mac runner.
3. Add the `osx-sign` comparison to the tests.
4. Later, if asked for: option 3, then option 5.

## Appendix: DMG wrapper

`udif.py <raw HFS+ volume> <out.dmg>`. The input is the `Apple_HFS` partition cut out of the image `xorriso` writes.

```python
import struct,zlib,plistlib,sys,uuid
raw=open(sys.argv[1],'rb').read(); raw+=b'\0'*(-len(raw)%512); N=len(raw)//512; C=512
out=open(sys.argv[2],'wb'); runs=b''; n=0; pos=0; data=0
for s in range(0,N,C):
    b=raw[s*512:(s+C)*512]; k=len(b)//512
    if not any(b): t,z=2,b''
    else: t,z=0x80000005,zlib.compress(b,9)
    out.write(z); runs+=struct.pack('>IIQQQQ',t,0,s,k,pos if z else 0,len(z)); pos+=len(z); n+=1
runs+=struct.pack('>IIQQQQ',0xffffffff,0,N,0,pos,0); n+=1
crc=lambda v: struct.pack('>II',2,32)+struct.pack('>I',v)+b'\0'*124
raws=zlib.crc32(raw)
mish=struct.pack('>4sIQQQII',b'mish',1,0,N,0,C+8,0)+b'\0'*24+crc(raws)+struct.pack('>I',n)+runs
xml=plistlib.dumps({'resource-fork':{'blkx':[{'Attributes':'0x0050','CFName':'whole disk (Apple_HFS : 0)','Data':mish,'ID':'0','Name':'whole disk (Apple_HFS : 0)'}],'plst':[]}})
out.write(xml); out.flush()
master=zlib.crc32(struct.pack('>I',raws)); datacrc=0
f=open(sys.argv[2],'rb'); datacrc=zlib.crc32(f.read(pos))
koly=struct.pack('>4sIII',b'koly',4,512,1)+struct.pack('>QQQQQII',0,0,pos,0,0,1,1)+uuid.uuid4().bytes+crc(datacrc)+struct.pack('>QQ',pos,len(xml))+b'\0'*120+crc(master)+struct.pack('>IQ',1,N)+b'\0'*12
assert len(koly)==512; out.write(koly); out.close()
```
