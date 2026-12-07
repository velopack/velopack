# Use a stable launcher for versioned application layouts

Status: Accepted

## Context

Windows updates currently replace the mutable `current` tree. Existing shortcut targets can point directly at `current/<mainExe>`, so a prepared swap cannot safely remove or rename that path without a launcher or shortcut migration. The old proposals in [0002](0002-recover-prepared-swaps.md) and [0003](0003-evaluate-supported-shortcut-migration.md) describe recovery and shortcut gates for a directory-swap design.

## Decision

For eligible Windows installs, keep `current/<mainExe>` as a stable execution stub and place each complete app payload in `current/versions/<semver>`. A small active selection record chooses the version; retain the last known-good version separately and validate both the completion marker and manifest before launch. Write selection records through flushed temporary files and atomic replacement, committing the recovery selection before the active selection. On first migration, snapshot the old current payload before replacing the launcher. Do not enumerate or rewrite existing shortcuts. New managed shortcuts target the stable launcher.

Ordinary updates migrate eligible legacy installs. Background preparation remains explicit through `DownloadUpdatesAndPrepareAsync`; applying still uses the host's normal `ApplyUpdatesAndRestart` call and restart arguments. Non-Windows installs and unsupported legacy packages retain the legacy path. A versioned install may use a package without a stub only when its existing launcher and selection validate. If an install already has versioned selection state but cannot safely activate a package, fail closed rather than replacing the selected version directory. Preserve lifecycle hook names, ordering, and arguments. Do not rely on TxF, shortcut rewrites, hard links, or a feed redesign.

## Alternatives considered

- Rewriting shortcuts with a per-link journal: risks concurrent user edits and still leaves recovery gaps.
- TxF: deprecated and not an acceptable foundation.
- Mutating the active payload directory: cannot provide immutable versions or protect a stable shortcut target.
- Hard links and feed changes: outside this decision's scope.

## Consequences

The active payload is selected without renaming the running application tree, and existing shortcut targets remain valid. Complete but unselected directories may remain after interruption and require later safe cleanup; previous versions consume additional disk space. This design does not claim power-loss durability beyond the documented file-flush and atomic-replacement behavior, and no restart-speed improvement is claimed without an end-to-end benchmark. The opt-in preparation API still requires a trusted full-package digest and an eligible private Windows root; see [the preparation test design](../prepared-update-e2e.md) and [benchmark plan](../prepared-update-benchmark.md).
