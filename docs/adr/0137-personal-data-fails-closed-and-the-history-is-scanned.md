# ADR-0137: Personal data fails closed, the history is scanned, and no path leaves the project

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-7. ADR-0130 put the rules that match the owner's name outside the repository.
The hooks and the audit ran them only when the file was there, so on a machine without it
a commit went ahead unscanned. The audit scanned the working tree with the default rules,
and the history only with the personal ones, from `49befc1` on. The owner's Rust project
template fails closed, scans the history with every rule, and refuses a committed path that
leads outside the project.

Measured on 2026-10-25:

- The personal rules found 3 matches in the whole history and none from `49befc1` on.
  They found none in any commit message or author. ADR-0130 had recorded this.
- The default rules found 2 matches in the history. Both are interface labels holding the
  word *password*, in `8d62800`, while the crate still had its old name, so the path
  allowlist did not cover them.
- A rule for absolute paths into a home or temporary directory found 110 matches in 16
  commits from 2026-04-11 to 2026-06-04. They sit in agent plans and reports since
  deleted, and in early examples, all public. It found none after `8d62800`. In the
  working tree its only matches were in a per-machine settings file that git ignores and
  in a submodule's third-party content.
- A relative path that leaves the root was found once: a rustdoc link in
  `crates/fepdf/src/lib.rs` that climbed one level too many from the crate root's page,
  so it pointed outside the generated documentation. It was broken.

## Decision

- The hooks refuse a commit without the personal rules, and the local audit fails. CI
  holds no personal file, because the file names the owner; there the audit says so and
  goes on.
- The audit scans the history with the default rules from `8d62800` on. The commits up to
  it carry absolute paths into the owner's home directory and are public. Whether to
  rewrite them is the owner's decision, as for the personal data before `49befc1`.
- `.betterleaks.toml` gains `path-outside-project` and an allowlist for that rule only:
  the git-ignored per-machine settings and `external/`.
- `scripts/audit/paths.py` runs in the pre-commit hook and the audit. It resolves each
  committed `../` path against the file holding it, and a `.rs` one also against the page
  rustdoc makes. It fails when the path leaves the root. The broken link was fixed.

## Consequences

- Shown to fire: the commit-msg hook with no personal file refused. A planted
  absolute path into another user's home directory was found by the path rule. A planted `../../other-project/README.md`
  in `README.md` failed `paths.py`, and passed once removed.
- Rewriting the public history is not done here, and stays the owner's.
