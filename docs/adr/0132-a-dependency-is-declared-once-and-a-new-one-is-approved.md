# ADR-0132: A dependency is declared once, and a new one is approved

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-3. The harness was compared on 2026-10-25 with the owner's Rust project template, a later
distillation of these rules, whose Rule 20 declares every dependency once in
`[workspace.dependencies]` and has the owner approve a new one before it is added.

Measured that day, seven dependencies were declared in a member's own manifest rather than
inherited: `cms`, `const-oid` and `x509-cert` in `fepdf-syntax`, `x509-cert` and `der` in
`fepdf-model`'s dev-dependencies, `getrandom` in `fepdf-wasm`, and `rand` in
`fepdf-syntax`'s dev-dependencies. `x509-cert` was declared twice with different features,
and `rand` and `der` were declared both in the workspace and again in a member. Nothing
compared them.

Nothing asked before a dependency was added, either. ROADMAP AD-3 added `des` and `rc2` on
2026-10-20 without the owner being asked first. Both are pure Rust under MIT or Apache-2.0,
inside Rules 9 and 16.

## Decision

- Every dependency is declared in `[workspace.dependencies]`, and a member inherits it with
  `workspace = true`, adding features where it needs them. `CODING.md` states this as
  Rule 21. Numbers 12 and 17 stay unused, since a number is never reassigned.
- `scripts/audit/manifests.py` reads every member's dependency tables, the target-specific
  and dev forms included, and fails on a declaration that does not inherit. It reads lines,
  not TOML, because the interpreter the audit runs on has no TOML parser, so a dependency
  written as a split table fails as a form it does not read rather than passing unread.
- A new external dependency is approved by the owner before it is added. Nothing checks
  this.

## Consequences

- The seven declarations moved to the workspace, and a member names only the features it
  adds.
- Shown to fire: a version written back into `fepdf-syntax` for `const-oid` failed the
  check, naming the line, and passed once restored.
- `des` and `rc2` went in before this rule; the owner's approval of them is recorded in the
  ROADMAP entry that closes AE-3.
