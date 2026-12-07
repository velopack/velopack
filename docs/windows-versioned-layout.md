# Windows versioned application layout and host integration

Eligible Windows installs keep the compatibility path `current/<mainExe>` as a stable execution stub. Actual application files are stored under `current/versions/<semver>`; an active selection record points to a complete version, and a previous record provides a fallback. The updater validates the completion marker and app manifest before selecting a version. Existing shortcut targets are not enumerated or rewritten during migration, so links to `current/<mainExe>` continue to reach the stable launcher. New managed shortcuts also target that path.

## Opt in to background preparation

The feature is opt-in at the host API. Upgrade to a Velopack version that exposes `UpdateManager.DownloadUpdatesAndPrepareAsync`, then call it after checking for an update:

```csharp
bool prepared = await updateManager.DownloadUpdatesAndPrepareAsync(updateInfo, progress, cancellationToken);
// Continue to use the ordinary restart/apply operation when the user requests it.
updateManager.ApplyUpdatesAndRestart(updateInfo.TargetFullRelease, restartArgs);
```

A successful return means preparation completed; it does not apply or restart the app. A `false` return means the package was downloaded but preparation was unavailable or failed (on non-Windows, it completes the ordinary download without preparation), so the existing apply path remains available. On eligible versioned installations, preparation also materializes and verifies `current/versions/<semver>` while leaving the active selection unchanged; applying that prepared update commits the selection without a second payload copy. One-time legacy migration may still do additional work. Cancellation propagates. Root eligibility, unsupported package metadata, or other pre-download validation failures may throw; callers should preserve their existing download/apply fallback UX. The API requires a trusted full-package SHA-256 and an eligible private Windows install root. It does not use delta reconstruction unless an independently authenticated target identity is available. See [the preparation API](../src/lib-csharp/UpdateManager.Preparation.cs) for the current rules.

## Compatibility and operational notes

- New installs and eligible ordinary updates use versioned payload directories when the package contains the execution stub. Existing installs are snapshotted before the stable launcher replaces the old executable.
- A package without a stub can continue updating an already-versioned installation only while the installed launcher and active selection validate. An unsafe transition fails closed; it does not fall back to replacing the selected version directory.
- Existing shortcut targets remain at their original path. Lifecycle hook names, order, and arguments and the normal restart arguments are preserved. The application's process image and content directory are version-specific; the process working directory remains `current` for compatibility.
- Non-Windows and unsupported legacy installations keep their existing layout.
- Previous versions and interrupted complete-but-unselected directories may consume disk space. No speedup claim is made without a representative end-to-end benchmark.

See [ADR 0004](adr/0004-use-stable-launcher-for-versioned-apps.md), [the preparation test design](prepared-update-e2e.md), and [the benchmark plan](prepared-update-benchmark.md).
