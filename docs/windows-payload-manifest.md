# Windows package payload manifest

Windows full `.nupkg` releases contain `velopack.payload.v1.json` at the archive root.
The object has an integer `version` of `1` and a `files` array. Each entry has a
`path` equal to a `lib/app/` ZIP entry name and a lowercase hexadecimal `sha256`
of the entry's uncompressed bytes. Directory entries are omitted. Updater and
launcher stub entries are included. An encoded symlink is represented by its
`.__symlink` entry name and the UTF-8 bytes of its target text.

The packer computes hashes from the final staging inputs after signing, before
creating the ZIP. Existing clients can ignore this root metadata. Delta packages
carry the new release's root metadata through reconstruction. This extends the
existing `.nupkg` format; it does not implement the alternative proposed in
[issue #63](https://github.com/velopack/velopack/issues/63).

The manifest is not a signature and does not establish the authenticity of
the package or a prepared directory. A consumer must authenticate the package,
validate all paths and hashes, and protect staged contents through activation.
The opt-in Windows preparation path authenticates the full package, verifies
the extracted payload against this manifest, and materializes an immutable
version directory before restart. The digest-bound completion marker is written
only after the copied tree has been verified. Prepared activation validates
that marker and changes the active selection without copying the payload again.
Hard-link reuse is not implemented.

Preparation requires a supported payload manifest; missing, unsupported or
malformed manifests make preparation unavailable while leaving ordinary apply
available. Authentication failures, invalid archive structures and unsafe
archive paths are errors.

The private-root checks are intended to exclude other principals and elevated
activation, not a hostile process running as the installing user. Hashes alone
do not provide that protection; see the trust assumptions below.

## Opt-in preparation

Applications can explicitly await
`UpdateManager.DownloadUpdatesAndPrepareAsync(updateInfo, progress, cancellationToken)`.
It returns `true` only when the preparation process succeeds. A successful
download followed by unsupported or unsuccessful preparation returns `false`;
download or authentication failures throw, and cancellation propagates. The
package remains available for the ordinary apply path. The original
`DownloadUpdatesAsync` does not opt in or change its behavior.

On eligible Windows installations this API revalidates existing full packages
against the trusted source's size and SHA-256, downloading and verifying the
full package if necessary. It does not currently reconstruct deltas. An
authenticated final delta's manifest can prove that a reconstruction matches
that delta, but it does not prove that the reconstruction matches the
independently selected full release if the publisher republishes the same
version. Full and reconstructed ZIP byte hashes need not match. Safe delta
preparation requires an independently authenticated target content identity,
such as a target payload-manifest digest bound to the full feed entry.

### Possible target-identity extension (not implemented)

An optional digest on the authenticated full-release feed entry could bind the
exact bytes of a versioned target content manifest. The packer would derive it
from the final full package, not from the delta; a missing, unsupported or
invalid digest would select the verified full download. A reconstructed
package would be promoted only after its manifest matches this trusted digest
and every declared entry's path, type and content have been checked.

The existing version-1 manifest is insufficient by itself: it covers `lib/app`
but not the `.nuspec` and other package metadata. A same-version republished
full package can have identical payload hashes but different metadata. The
target identity must independently cover all install-relevant full-package
entries and reject extras, omissions, collisions and unsafe paths. The current
comparison of reconstructed metadata with the final delta does not prove that
metadata matches the target full release. A new manifest version or separately
authenticated complete metadata index is needed; its precise scope and format
require design and security review.

The JSON feed already carries extensible asset objects. Existing C# and Rust
readers appear to ignore unknown properties, but compatibility needs tests
across clients and publishing providers, including services which generate or
rewrite feeds. A digest is trusted only to the same extent as its feed source.
This extension is a proposal, not authorization to re-enable delta preparation.

The package lock is released before invoking preparation, which acquires it
itself. On Windows the root gate runs before downloading or installing or
launching an updater; an elevated process or untrusted root throws before
download instead of falling back across that boundary. This remains an
unmet compatibility requirement: legacy download-only fallback for elevated
or untrusted locations needs a design that does not let a less-trusted
principal redirect a privileged write or replace the downloaded package before
later apply. A non-default direct-child package directory can be used for
download only when the same private-root checks succeed. Existing updater files
must have trusted ownership and ACLs, be ordinary files without hard-link
aliases, and are checked before replacement; the resulting updater is checked,
authenticated and pinned through child exit. Older feeds without a full-release
SHA-256 download the full package with legacy checksum verification, but do
not replace or launch an updater or prepare it. Unsupported platforms use the
legacy download path and return `false`. Cancellation terminates the
child when possible and waits for it to exit; completion can race cancellation.
Preparation failure returns `false` with a downloaded package still available
for ordinary apply.

On Windows, after independently authenticating a full package, an application
can run `Update.exe prepare --rootDir <root> --package <root/packages/file>
--sha256 <authenticated-full-package-sha256>` in the background. The digest
must come from the trusted download process, not from hashing an arbitrary file
already on disk. A delta-reconstructed package is not generally byte-identical
to the feed's full ZIP; do not pass the feed's full-package digest for it.

On an eligible Windows installation, `Update.exe prepare` verifies the
authenticated full package and materializes its complete version directory
without changing active selection or running lifecycle hooks. For a legacy
installation, the old payload is also snapshotted before restart. If the root,
package or launcher cannot use the versioned layout, preparation declines
before committing its receipt; the authenticated package remains available
for ordinary apply.

The opt-in preparation path requires a non-elevated process, the default
packages directory, a local fixed NTFS volume and a checked per-user
installation root. A stage is created with a protected
user/SYSTEM/Administrators DACL and checked against the authenticated package.
Before materializing or selecting a prepared version, the existing `current`
tree must not grant access to other, untrusted principals or contain reparse
points. The `current` and `versions` directories are checked and pinned while
the version is materialized or selected for activation. An unsafe stage or
version tree falls back only after the package is authenticated; unsafe
archives and digest mismatches remain errors.
Legacy-swap recovery rejects a backup tree writable by other principals; the
versioned path leaves the active `current` directory in place and does not
perform that directory swap.

The root/ancestor checks are point-in-time ACL, owner and reparse-point checks,
with directory handles pinned against replacement. They trust the current user,
SYSTEM, Administrators and TrustedInstaller, and assume access was not retained
before permissions were tightened. They do not prove historical privacy or
protect against a hostile same-user process; the existing per-user install has
the same user-writable executable boundary. Elevated, remote, non-NTFS and
otherwise unverifiable cases do not use prepared activation.

The ancestor policy conservatively rejects an untrusted principal's effective
`DELETE`, `FILE_WRITE_ATTRIBUTES`, or `FILE_WRITE_EA` rights even on a volume
root. `DELETE` is distinct from `FILE_DELETE_CHILD`. An ancestor's
inherit-only ACE or permission to create an unrelated subdirectory can be
allowed, provided the checked descendants remain private. A Sandbox or other
volume with a broader effective root ACE can therefore be ineligible even
when a host with a create-subdirectory-only root grant is eligible.

Versioned activation keeps the stable launcher at `current/<main executable>`
and stores real payloads under `current/versions/<semver>`. Existing shortcut
targets remain unchanged; new managed shortcuts target the stable launcher.
Activation writes the previous selection before the active selection and
resolves only complete versions. This avoids directory-swap recovery for the
versioned path. It does not establish power-loss durability beyond the
documented file-flush and replacement behavior.

Lifecycle hook names, arguments and ordering are preserved. Versioned
activation does not persist hook-completion claims, so a process interruption
may cause a hook to run again on retry. Hooks and post-update integration are
not transactional. End-to-end process/recovery behavior and power-loss
durability have not been established; no restart-speed claim is made before
the benchmark is complete.

Interrupted preparation workspaces are not activated. Subsequent
preparation attempts collect abandoned private workspaces under
the package lock; active, untrusted or inaccessible trees are left untouched.
This does not constitute a general cleanup of every partial package or an
immediate cleanup when no later attempt occurs. Cleanup
currently starts only inside the updater, after the next full package has been
downloaded and authenticated. If abandoned workspaces fill the disk so that the
download cannot complete, automatic cleanup cannot be reached; free space
manually using an installation-specific, safe procedure before retrying.
