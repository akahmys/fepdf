# ADR-0147: The secret scan names its config

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)
- **Amends**: [ADR-0130](0130-the-secret-scan-had-no-rules.md), [ADR-0137](0137-personal-data-fails-closed-and-the-history-is-scanned.md)

## Context

The audit's Rule 18 failed on 2026-12-18 while AE-8b was being gated. It found 111 things
in the working tree and 14 in the history from `8d62800`. Every one was in a place
`.betterleaks.toml` allows: build output under `target/`, interface labels containing
*password*, and the two fixed passwords the encryption cross-checks use. Today's three
commits scanned on their own came out clean, and the history up to `d4d70e0` failed the
same way, so the failure was older than the change being gated.

betterleaks 1.10.0 had been installed on this machine on 2026-11-05. Version 1.10 reads a
`.betterleaks.toml` in the scanned directory only when given `-c`, an environment
variable, or `--unsafe-auto-load-config`. Without one of those it scans with its default
rules. Measured that day:

- `betterleaks config check` loaded 466 rules, and 467 with `-c .betterleaks.toml`. The
  difference is the project's own `path-outside-project` rule.
- An absolute path into a home directory fed to `betterleaks stdin` passed without `-c`
  and failed with it.
- With `-c`, the working tree and the history from `8d62800` both had nothing to report.

So since 2026-11-05 every scan run here had used the defaults alone: the audit, the
`pre-commit` hook and the `commit-msg` hook. None of them had the path rule ADR-0137 added,
and none had an allowlist. The audit's guard, ADR-0130's count of at least a hundred
rules, was met by the defaults and saw nothing. CI pins 1.9.0, which still read the file
by itself, so CI was not affected.

## Decision

- **Every project scan names its config.** The audit and both hooks pass
  `-c .betterleaks.toml`. That form behaves the same on 1.9 and 1.10, and does not depend
  on which directory betterleaks searches.
- **The audit proves the file loaded with a canary.** It feeds betterleaks a path into a
  home directory, built at run time so that the script itself holds none, and fails when
  the file's own rule does not find it. The rule-count check stays: it catches a config
  that loses `[extend]`. The canary catches a config that is not read at all.
- The personal-rule scans already passed their file with `-c`, and are unchanged.

## Consequences

- The canary was shown to fire by removing `-c` from the audit's lines: it printed its
  failure and set the error.
- A betterleaks upgrade that changes how a config is found now fails the audit instead of
  narrowing the scan without saying so.
- CI should move to 1.10 only after this lands. It now could.
