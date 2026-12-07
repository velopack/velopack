# Recover prepared swaps without replaying hooks

Status: Superseded by [0004](0004-use-stable-launcher-for-versioned-apps.md)

## Context

A crash between the prepared swap's two renames leaves `current` absent. A
retained backup may instead belong to an earlier update, and lifecycle hooks
can have non-idempotent partial effects. Ordinary Setup shortcuts target
`current` directly and cannot start recovery while it is absent.

## Decision

For an explicitly opted-in, verified private Windows root, record the old and
prepared directory identities and authenticated full-package digest before
hooks or renames. Under the package lock, recover only when the protected
record, receipt, package, stage and directory identities agree. Preserve old
backups in distinct quarantine directories before later swaps.

Persist hook claims before invocation. A retry from the same directory skips
an already-claimed hook, even for a different target; a crash before invocation
can also skip it. This is **not** full legacy lifecycle compatibility.

Keep prepared activation disabled until eligible managed shortcuts can be
migrated to a verified stable launcher without losing concurrent edits. Direct
executable launches retain the legacy interrupted-rename limitation.

## Alternatives considered

Blind backup restoration can roll back a later installation. Retrying hooks
cannot guarantee exactly-once behavior. Hashing the existing v1 payload
manifest alone does not bind all target package metadata; use verified full
packages as described in [0001](0001-guard-delta-preparation.md).

## Consequences

Ambiguous or untrusted recovery fails closed. Quarantines consume disk space
until an explicit safe retention policy is defined. The launcher migration,
end-to-end crash tests, power-loss durability and cross-target hook semantics
require review before prepared activation can be enabled.
