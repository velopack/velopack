# Guard delta preparation

Status: Proposed

## Context

A reconstructed full ZIP can differ byte-for-byte from the publisher's full
ZIP. Its locally calculated digest is meaningful only if the reconstruction
inputs, executable and temporary workspace are protected. The legacy `patch`
command does not establish that boundary.

## Decision

Prototype a Windows-only `secure-patch-verified-v1` path. Authenticate the local base
against independently supplied feed metadata and authenticate every delta.
Verify the patch executable against the authenticated base and pin it, the
inputs and the checked installation ancestors. The updater repeats the
private-root and input checks and patches in a protected workspace while the
caller holds the packages lock. Compare reconstructed non-payload metadata
against the authenticated final delta, and verify all reconstructed payload
entries against its version-1 manifest. Hash and pin the resulting ZIP before
handing its digest to preparation only when an independently trusted target payload
identity is available. Current full-release metadata does not carry one: a
same-version delta may belong to a different publication. Therefore the
opt-in preparation API uses the authenticated full package and does not
invoke the prototype. ZIP byte equality is not a substitute for target content
identity.

The per-user trust model, including its trusted principals and assumptions about
previously retained access, remains subject to security review; see
[`windows-payload-manifest.md`](../windows-payload-manifest.md).

## Alternatives considered

Hashing any reconstructed ZIP without protecting the patch execution or using
the feed's full ZIP digest for it does not establish its provenance. Always
downloading the full package is safer than an unguarded reconstruction but gives
up delta bandwidth savings.

## Consequences

Older updater binaries and feeds without authenticated base metadata fall back
to a full download. Elevated or untrusted Windows installations are rejected
before download or updater write/launch; callers can explicitly choose the
unchanged legacy API instead. The private-root checks and trusted updater
bootstrap add Windows interop and require focused security and real-process
tests before release. Crash recovery with arbitrary non-idempotent hooks remains
unresolved and blocks release of prepared activation.
