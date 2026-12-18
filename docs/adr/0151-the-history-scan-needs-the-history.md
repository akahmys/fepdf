# ADR-0151: The history scan needs the history

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)
- **Amends**: [ADR-0137](0137-personal-data-fails-closed-and-the-history-is-scanned.md)

## Context

ADR-0137 made the audit's Rule 18 scan the history from `8d62800` on. The command was
`betterleaks git` with `--log-opts=8d62800..HEAD`, and its output went to `/dev/null`.
When the scan failed, the audit printed "a secret or a path outside the project in the
history".

`ci.yml` checks the repository out with `actions/checkout` at its default depth, which
is one commit. The clone did not contain `8d62800`, so git refused the range
(`unknown revision`), betterleaks exited 1, and the audit printed that a secret had been
found. Every CI run on `main` failed this way from `9105736` (2026-10-26) to 2026-12-18:
three runs, read as red for an unknown reason. None of them got past the audit, so CI's
test and clippy steps did not run in that time either. A one-commit local clone
reproduced the error, and a full clone passed.

## Decision

- **CI fetches the whole history** (`fetch-depth: 0` in `ci.yml`).
  `visual_regression.yml` already did.
- **The audit checks that the starting commit is in the clone before it scans.** When the
  commit is missing, the audit fails and says why. It does not skip the scan, because a
  scan that cannot reach the history has not checked it.

## Consequences

- The check was shown to fire. In a one-commit clone it printed the missing-history
  failure, and in this checkout it passed.
- A failure of the history scan now means betterleaks found something, or failed in some
  other way that the output does not yet tell apart.
- A CI checkout is slower by the cost of the full history, which is small next to the
  build.
