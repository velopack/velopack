# Evaluate supported shortcut migration before activation

Status: Superseded by [0004](0004-use-stable-launcher-for-versioned-apps.md)

## Context

Prepared swaps require managed shortcuts to reach a recovery-capable launcher.
[Microsoft recommends alternatives to TxF](https://learn.microsoft.com/en-us/windows/win32/fileio/deprecation-of-txf)
and warns that it may not be available in future Windows versions. Per-link
replacement and a journal avoid requiring a multi-file transaction, but
concurrent edits, replacement failures and power loss require further proof.

## Decision

Do not enable prepared activation based on TxF alone. Keep the existing
preparation and launcher-proof gates closed and use legacy apply while
investigating a supported, idempotent replacement and recovery protocol.
The experimental TxF helper does not establish a production dependency or
authorize activation. See [the investigation](../windows-shortcut-migration.md).

## Alternatives considered

TxF as the sole path risks future unavailability. Blind `ReplaceFileW`, a
boolean receipt or rollback from an unverified journal can lose edits or leave
a missing shortcut. Proof and recovery rules from
[0002](0002-recover-prepared-swaps.md) still apply to the installation swap.

## Consequences

Background preparation cannot currently activate. A supported migration needs
reviewed trust, concurrency, crash-recovery and durability guarantees, plus
isolated tests, before the gate can be removed. No claim is made that such a
protocol is impossible.
