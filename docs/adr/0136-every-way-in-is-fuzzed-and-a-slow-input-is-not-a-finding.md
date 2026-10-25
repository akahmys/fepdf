# ADR-0136: Every way in is fuzzed, and a slow input is not a finding

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-6. The nightly fuzz workflow, added with Phase Z, failed every night from
2026-10-17 to at least 2026-10-25, and nobody looked. Run 40128128888's artifact held four
files, all `slow-unit-*`. libFuzzer writes such a file for an input that takes longer than
its 10-second report threshold. The run exited 0. `scripts/test/fuzz.sh` counted every new
file under the artifacts directory as a finding.

Each of the four inputs was opened, its first page drawn, its text extracted and the
document saved with the CLI in a debug build. Each took about a second. The time was the
instrumentation's, not the engine's. By the limits set here, a hang past 60 seconds or an
allocation past 2 GiB, none was a finding.

There were two targets, `open_draw_save` and `type1_program`. The engine reads bytes a
caller hands it through five other ways, none fuzzed: FDF and XFDF import, pictures made
into pages, plain text set as pages, and PKCS#12 files, which AD-3 added with hand-written
ciphers that had no tests until AE replaced them. The owner's Rust project template requires a target
for each way an untrusted-input crate reads its input.

## Decision

- A finding is a `crash-`, `timeout-`, `oom-` or `leak-` file this run wrote. A
  `slow-unit-` file is reported with the directory it is in, and fails nothing.
- Five targets join the two: `fdf_import`, `xfdf_import`, `image_pages`, `plain_text` and
  `pkcs12`. `fuzz.sh` runs all seven by default, so the nightly workflow does.
- TESTING.md §6 states the rules: F1, a target per way in; F2, what a finding is; F3, every
  target runs nightly, and a finding becomes a failing test before it is fixed.

## Consequences

- Shown: with a slow unit alone, the count is zero; with a crash beside it, one. A panic
  planted on each new target's path, behind an input longer than eight bytes, was found
  within 60 seconds, and `fuzz.sh` failed naming the target.
- F1 and the test half of F3 are checked by nothing. A new way in needs a new target by
  review.
- The workflow runs one job per target, in parallel, 20 minutes each under a 60-minute
  limit: seven in one job would have run 140 minutes against the 90 it allowed. Each
  target keeps its own corpus and uploads its own findings.
