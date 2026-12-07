# Supported shortcut migration investigation

Status: **superseded by [ADR 0004](adr/0004-use-stable-launcher-for-versioned-apps.md)**.
The accepted stable-launcher design avoids shortcut migration entirely. This
document preserves the earlier investigation and its security limitations;
shortcut rewriting and TxF are not used by the versioned-layout approach.
The experimental TxF helper is not a production migration path. Microsoft's
[TxF guidance](https://learn.microsoft.com/en-us/windows/win32/fileio/about-transactional-ntfs)
recommends alternatives and warns TxF may disappear.

## Candidate direction

With the update lock held, validate an authenticated full package and a
compatible root launcher, discover the complete set of manifest-managed links,
then migrate one eligible link at a time using a temporary file on the same
volume. Until *all* required links and the launcher are revalidated and held
stable through activation, no prepared proof may be issued. An interrupted
sequence can normally contain old and migrated links while `current` remains
intact; retries must recognize already-migrated links without rewriting them.
Direct launches and unmanaged/custom or pinned links are outside this migration.

This is a candidate, not an established safe algorithm. In particular,
Microsoft recommends [ReplaceFile for document-like data](https://learn.microsoft.com/en-us/windows/win32/fileio/deprecation-of-txf),
but its [documented errors](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)
include a missing original name for 1177, and `REPLACEFILE_WRITE_THROUGH` is
unsupported. Do not assume that every failed call or crash leaves a harmless
old/new mixture. A backup can help recovery but does not by itself prove crash
or power-loss durability.

## Journal and documented replacement failures

The following describes outcomes documented for a call **with a backup
filename**, not guarantees for process termination or power failure during the
call:

| Result | Documented state | Candidate response after validating live evidence |
| --- | --- | --- |
| 1175 | Original and replacement retain their names. | Confirm their identities and contents; leave the original alone. |
| 1176 | Original and replacement retain their names when a backup was specified. | Confirm their identities and contents; leave the original alone. |
| 1177 | Original is at the backup name; replacement remains at its own name and has inherited streams and attributes. | If the original name is absent and the backup is provably the recorded original, attempt a no-overwrite restore. Preserve all artifacts on conflict or ambiguity. |
| Other error | Original and replacement retain their names; no backup exists. | Confirm live identities and do not assume replacement metadata was fully merged. |

Before the call, a protected per-link journal would record the pinned parent
identity, original and replacement identities and content/security evidence,
unique backup name, and operation phase; the temporary file and intent record
would be flushed before replacement. Reopen and verify evidence under the
update lock on retry. Do not assume error codes or names prove object identity,
remove an unverified artifact, or use a recorded hash as authorization.
Uniqueness of the backup name alone does not reserve it against a competing
creator; the protocol must also establish protected directory and name
ownership, fail on collisions and never remove an unverified occupant.

For 1177, a possible restore is to open and verify the backup by handle, then
rename that handle into the pinned parent with `ReplaceIfExists = FALSE`.
If the original name has reappeared, the backup changed, or exclusive access
cannot be obtained, preserve the backup and fail closed rather than overwrite
an edit. An unavailable shortcut may then need a separate repair entry point.
The [documented replacement result](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)
has the replacement file's ID; validate it rather than expecting the old ID.

A journal alone does not establish an ordering guarantee for directory
operations after power loss, nor does the documentation specify all states
when a process or OS stops *during* `ReplaceFileW`. Those cases require live
revalidation and conservative recovery; do not infer them from returned error
codes. [Flushing individual files](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)
is not proof of power-loss durability for directory operations.

## Handle-relative rename

[FILE_RENAME_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)
allows `RootDirectory` to name the target directory for a relative name.
With a previously verified and pinned directory handle, a simple child name,
and a verified source handle, this can narrow ancestor-path races during a
no-overwrite backup restore. The relevant filesystem and OS combinations need
fixture testing; this does not prove a target-identity compare-and-swap.

`ReplaceFileW` itself takes paths, not directory or source handles. A
handle-relative rename elsewhere in the protocol therefore does not make the
replacement call handle-relative, prevent a child name from being swapped
between verification and replacement, or protect against previously opened
handles. In particular, avoid relying on POSIX replacement to solve this:
its [documented semantics](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information)
permit old handles to remain valid.

**Current blocker:** no supported protocol has been established that both
excludes non-cooperating rename/name-substitution races throughout replacement
and lets `ReplaceFileW` open the target for delete. A unique backup and
post-call identity check can detect or preserve some conflicts, but cannot
guarantee restoration of an already-displaced concurrent edit or establish safe
crash recovery by themselves. Keep the migration and prepared activation
disabled pending a defensible protocol; this is not a claim that none is
possible.

## Safety obligations before implementation

- **Trust and inventory:** bind proof to the independently authenticated
  package, actual launcher/updater bytes and complete managed inventory. Do
  not overwrite unrelated root files. Preserve user-deleted, custom-target,
  custom-working-directory and pinned shortcuts. `--noStub` must fall back.
- **Path and ACL races:** verify the link and temp file are ordinary, singly
  linked objects, reject reparse traversal and hostile owner/DACL rights, and
  pin verified ancestors. The private-root checks for the installation do not
  establish trust in Desktop or Start Menu directories. ACL checks do not revoke
  previously obtained handles, and the same-user adversary is outside the
  current private-root model.
- **Concurrent changes:** `ReplaceFileW` reopens paths and requires delete
  access; a handle denying delete conflicts with that operation, whereas
  allowing delete permits a competing rename. Parent pins do not pin child
  names. A prior hash or final identity check alone cannot prevent loss of a
  concurrent edit. No documented target-identity compare-and-swap has been
  established. A supported handle/locking protocol or a clearly justified,
  enforceable narrower trust model is needed; otherwise fail closed.
- **Recovery and rollback:** persist protected, bounded journal records before
  each step, bind link, backup and replacement identities and validate all
  live evidence on retry. Account for all documented replacement errors,
  missing originals, partial batches and malicious or stale journal entries.
  Never blindly restore over a user edit, delete an unproven backup, or enable
  swapping while any entry is ambiguous. Establish a recovery entry point even
  if a shortcut name is missing.
- **Preservation and final proof:** verify target, working directory, arguments,
  icon/index, description, AUMID and other ShellLink properties, plus relevant
  ACLs, attributes, streams and file identity after replacement. Revalidate and
  pin every required link, launcher and updater through the prepared swap;
  final proof must not be a persistent boolean trusted without live checks.
  Existing post-update shortcut code resets icon and AUMID and needs review.
- **Durability:** distinguish process interruption from OS crash and power
  failure; flushing a file is not proof of durable directory operations or
  journal ordering. Unsupported or ambiguous migration must not authorize
  prepared activation; use legacy apply only when it is safe to do so.

## Isolated validation plan

Use only uniquely owned fixed-NTFS temporary fixtures and no real Desktop,
Start Menu, registry, or unrelated processes. Add deterministic barriers around
temp creation/flush, backup/replacement, journal writes and proof publication.
Exercise mixed-link retries; concurrent writes and renames including preopened
handles; symlinks, junctions and hard links; unsafe ACLs and ancestor swaps;
backup/temp collisions; documented replacement errors; custom or deleted
links; and ShellLink property/stream/security preservation. Assert no prepared
promotion, lost edits or canary changes on ambiguous cases. Real process-crash
and power-loss guarantees require a separate disposable VM investigation.
