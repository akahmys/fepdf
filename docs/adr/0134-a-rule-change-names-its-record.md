# ADR-0134: A rule change names its record, in the commit that makes it

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-4. `AGENTS.md` said only the phase documents state rules and that an ADR
records why a rule is the way it is, but it did not say how a rule changes, and nothing
held a change to that. A commit could change `CODING.md`, an audit script or a lint level
with no record beside it, and nothing would fail. The owner's Rust project template closes this with
a "Changing the rules" section and a `commit-msg` check.

## Decision

- `AGENTS.md` gains "Changing the rules". The owner decides. The change is recorded in an
  ADR. It lands in one commit with what enforces it and the `AUDITING.md` table. A number
  is never reused.
- `scripts/hooks/commit_msg_check.py`, run by the `commit-msg` hook, refuses a commit that
  touches a rule file unless the message names an ADR and an ADR is staged. A rule file is
  `AGENTS.md` or a phase document; anything in `scripts/audit/` or `scripts/hooks/`;
  `scripts/dev/status.sh`, whose "(expect 0)" rows the audit gates; `.github/workflows/`,
  which holds the release rules; `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`,
  `deny.toml` or `.betterleaks.toml`; or a changed lint level in a manifest.
- The same check refuses a message that is not in English.

## Consequences

- Shown to fire on a staged `TESTING.md` change. With no ADR named it was refused. With
  one named but none staged it was refused. With one named and staged it passed. A
  Japanese message was refused. A staged lint-level change in `Cargo.toml` with no ADR was
  refused.
- Whether the owner approved is not something a hook can see. It is held by review.
- A hook can be skipped with `--no-verify`. Nothing guards that here; the template's
  Claude Code guard does, and was not taken.
