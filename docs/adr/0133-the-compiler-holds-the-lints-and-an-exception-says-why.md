# ADR-0133: The compiler holds the lints it can, every crate inherits them, and an exception says why

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-1 and AE-2. The harness was compared on 2026-10-25 with
the owner's Rust project template, a later distillation of these rules, which holds every rule it
can in rustc and clippy (`[workspace.lints]`, `clippy.toml`), writes an exception as
`#[expect]` with a reason, fails a crate that does not inherit the workspace lints, and
runs its audit with `RUSTFLAGS` empty.

Measured in fepdf that day:

- Rule 1 was an awk count that skipped tests and read `// RR-15 Limit: GUI` and
  `// RR-15 Limit: Dispatcher` comments as exemptions of 200 and 500 lines, 57 of them.
  Rule 10 was a grep over the core crates only.
- `fepdf-model`, the largest crate, and `fepdf-font` declared their own `[lints.rust]` and
  so inherited none of `[workspace.lints]`: not pedantic, not nursery, not the cast lints.
  Inheriting them brought out 350 findings, 99 in `fepdf-font` and 251 in `fepdf-model`.
- Exceptions were `#[allow]`, 106 of them, and 111 carried no reason. An `#[allow]` that
  is no longer needed stays silent; turned into `#[expect]`, 36 lint names were found
  suppressing nothing.

## Decision

- Rule 1 is clippy's `too_many_lines` at 50 (`clippy.toml`), denied in
  `[workspace.lints]`. The 72 functions over it, by clippy's count, each carry
  `#[expect(clippy::too_many_lines, reason = …)]`. Where a `// RR-15 Limit` comment stood,
  its text became the reason and the comment went. A test or an example is excepted with
  its reason like any other function, not exempted as a class. The awk count is removed.
- Rule 10 is clippy's `disallowed_types` over the paths `clippy.toml` names, everywhere.
  The grep is removed. A path that resolves to nothing makes clippy warn and exit 0, which
  `-D warnings` does not change, so the audit reads clippy's output for that warning and
  fails on it.
- Every member inherits the workspace lints (`[lints] workspace = true`), checked by
  `scripts/audit/manifests.py`. Of the 350 findings this brought out in `fepdf-model` and
  `fepdf-font`, those that were cheap and could not change an output were fixed.
  `cast_lossless` and `unnecessary_literal_bound` were fixed in test code only. Each lint
  still firing is excepted at the crate root with its count, as `AE-1b`. Each of these
  fails as unfulfilled once its last site is fixed, so the debt cannot go quiet. Fixing
  `suboptimal_flops` changes rounding, so it waits for a save's bytes to be compared
  before and after.
- Rule 22: an exception is `#[expect(lint, reason = "…")]`, never `#[allow]`.
  `allow_attributes` and `allow_attributes_without_reason` are denied. The 36 unfulfilled
  lint names were removed. Each remaining exception gained a reason: from a comment on its
  own line where one said why, and otherwise from the code it covers, read for that
  purpose.
- The audit exports an empty `RUSTFLAGS`, which takes precedence over `rustflags` in any
  cargo configuration.
- Rules 2 and 5 stay command-line steps, because a lint in `[workspace.lints]` applies to
  every target. Rule 2 governs production code only, and Rule 5 names exempt types.

## Consequences

- Shown to fire, each by a planted breach that was then removed: an `#[allow]` and a
  reasonless one fail `allow_attributes` and `allow_attributes_without_reason`; a
  `HashMap` fails `disallowed_types`; a 57-line function fails `too_many_lines`; a member
  with its own `[lints.rust]` fails `manifests.py`; `HashSetX` in `clippy.toml` made clippy
  warn and exit 0, the case the audit now reads for.
- Every function past 50 lines now carries its reason in a form the compiler checks. One
  that is shortened below the threshold fails until its exception is removed.
- `AE-1b` is the debt in `fepdf-model` and `fepdf-font`, listed lint by lint in each
  crate's `lib.rs`.
