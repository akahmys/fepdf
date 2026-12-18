# ADR-0148: Rule 5 exempts no file without a self-match

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)
- **Amends**: [ADR-0144](0144-file-io-leaves-the-model-once-its-dependencies-point-one-way.md)

## Context

Rule 5 lets `Self` through a wildcard arm only in files whose `match self` is over an
exempt type. `verify_compliance.sh` named three: `object.rs`, `object/sublimation.rs` and
`refine/mod.rs`. AF-5 moved the last to `crates/fepdf-io/src/refine/mod.rs` and
repointed the exemption. ADR-0144's amendment said it likely exempted nothing, and that
Rule 5 had no check to say so.

`refine/mod.rs` held a `match self` over `RefinedObject` until AF-1 (`6fc873d`), which
moved `RefinedObject` to `object/refined.rs`. From then on the file had no `match self`,
and the exemption covered a file with nothing to exempt. Any self-match with a wildcard
added there would have passed the audit.

Measured on 2026-12-18 by running the Rule 5 block alone:

- With the exemption, a probe enum and a `match self { Self::A => .., _ => .. }` added to
  `refine/mod.rs` passed.
- Without it, the same probe failed at `crates/fepdf-io/src/refine/mod.rs:236:13`.
- Without it and without the probe, Rule 5 passed. `object/refined.rs` needed no
  exemption, since its self-matches have no wildcard.

## Decision

- **The exemption for `refine/mod.rs` is removed.** `Self` is exempt in two files,
  `object.rs` and `object/sublimation.rs`, which both still match `self` over `Object`.
- **CODING.md says two files**, not three.

A check that an exempt file still has a self-match was not added. Rule 5 has two such
files, and this record notes how the third went stale.

## Consequences

- A wildcard over a domain enum's `Self` in `refine/mod.rs` now fails the audit.
- An exemption that outlives its `match self` is still found only by reading.
