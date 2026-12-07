# Isolated prepared-update end-to-end test design

These isolated end-to-end tests are still **not implemented**. Compatible Windows
installs now have a stable launcher and immutable version directories, but the
normal shared-host process-stop path remains unsuitable for an uncontrolled
test machine. Never forge package verification or launcher receipts to make a
test pass.

## Required isolation

- Run on a disposable Windows VM/profile or provide reviewed test-only
  isolation for *both* stub and updater logging. The stub currently uses the
  user's known-folder LocalAppData; setting `LOCALAPPDATA` is insufficient.
  An explicit `--log` on Update.exe now avoids its default-path fallback.
- Use a unique private fixed-NTFS root with a `.portable` marker and a
  writable packages directory. Check root ownership, ACLs, volume and absence
  of reparse points. Portable mode skips the normal registry and shortcut
  integration, but does not suppress hooks, prerequisites or process stops.
- Build an actual local Update.exe, stub and purpose-built fixture app and
  package. No network or prerequisite installation. Hook and app outputs go
  only to unique fixture files/pipes. The harness must own and reap every
  spawned process, and check its executable and root before interacting.
- Add a test-only, non-shipping process-selection seam restricted to handles
  of fixture-owned children; the real force-stop path enumerates system-wide
  processes and is unsuitable for a shared host. Explicitly document that
  injecting this seam does not test production process discovery.
- Add a deterministic test-only barrier immediately after the first rename.
  Signal through an owned pipe or event, then terminate **only** the owned
  updater child at that barrier. Do not use sleeps, broad process-name kills,
  or general-purpose production crash switches.
- Inject a temporary-only managed-shortcut inventory and atomic-save adapter;
  never enumerate or modify actual Desktop, Start Menu, pinned links, registry,
  or another user's state. Verify every side effect before launching a test.

## Scenarios

1. Keep the fixture app or a share-delete file handle active while the real
   preparation command runs. Assert the current version and process remain
   unchanged. On a versioned fixture, assert the complete target payload is already
   present under `current/versions/<semver>`, its digest-bound completion evidence
   validates, and the active selection still names the old version. Release the
   handle before apply using synchronization.
2. Apply the prepared package and assert activation does not copy or replace the
   target payload; only required same-volume promotion and selection-record work
   may occur. Keep this assertion separate from timing claims.
3. With a genuine stable launcher and authenticated preparation receipt, apply the
   package and confirm the prepared path was selected. Check both versions, package
   authentication, hook counts, complete payload and quarantine. Exercise no-restart
   and a fixture-owned restart.
4. Stop an owned updater at the first-rename barrier. Launch through the actual
   stable stub, assert recovery restores the correct version and does not replay
   hooks, and capture exact argument values and working directory from the fixture
   app. Verify stale backups and tampered evidence never restore.

Record stopwatch observations separately, without pass/fail timing thresholds.
For a representative-payload restart-latency comparison including post-swap
work and backup handling, see [the benchmark plan](prepared-update-benchmark.md).
