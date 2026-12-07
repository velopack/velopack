# Materialize prepared versions before restart

Status: Accepted

## Context

The prepared-update path previously verified and extracted a full package into .velopack-prepared, then copied its payload into current/versions/<semver> during apply. That left the full payload copy on the restart path, contrary to the purpose of doing preparation in the background.

## Decision

After authenticating the full-package SHA-256 and verifying every extracted payload entry against the package manifest, materialize a complete immutable version directory under current/versions/<semver> during background preparation. Verify the copied stage against the same authenticated package before writing its completion marker, which also records the package digest. Do not change the active or previous selection records during preparation. Prepared activation must match the digest-bound completion marker and only then commit the selection records; it must not copy the target payload again. Ordinary non-prepared apply remains unchanged.

If pre-materialization fails, abort that preparation before committing its receipt; the host can use ordinary apply. Packages that cannot use the versioned layout remain on the existing authenticated legacy-apply path. One-time legacy migration work may still be required when first installing the stable launcher.

## Alternatives considered

- Copy the prepared tree during apply: keeps the existing behavior but repeats a full payload write after restart.
- Select the target during background preparation: would activate it before the user requests restart.
- Use delta reconstruction: target payload identity is not independently authenticated by current full-package metadata; see [0001](0001-guard-delta-preparation.md).

## Consequences

Successful preparation performs additional disk I/O and consumes space before restart, while prepared activation avoids a second payload copy. A complete but unselected target may remain after interruption and is never selected unless its completion and package-digest evidence validate. No restart-speed claim is made without a representative end-to-end benchmark. See [0004](0004-use-stable-launcher-for-versioned-apps.md).
