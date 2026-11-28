# ADR-0143: The fuzzer runs when asked, not every night

- **Status**: Accepted
- **Date**: 2026-11-29
- **Commit**: (see the commit that adds this file)

## Context

[ADR-0136](0136-every-way-in-is-fuzzed-and-a-slow-input-is-not-a-finding.md) made
`.github/workflows/fuzz.yml` run each target every night at 03:00 JST, eight jobs of
twenty minutes each, and TESTING.md F3 stated it as a rule. It was the only scheduled
workflow in the repository.

The owner asked for it to stop running every night.

## Decision

- **The schedule is removed.** `fuzz.yml` runs on `workflow_dispatch` only, with the same
  targets, time per target and corpus cache.
- **F3 says so.** A target runs when the workflow is started by hand; that anyone starts
  it is checked by nothing.

## Consequences

- No fuzzing happens unless someone runs `gh workflow run fuzz.yml` or
  `scripts/test/fuzz.sh` locally. A regression the fuzzer would find is found only then.
- The corpus cache carries over between runs as before, but a cache unused for seven days
  is evicted by GitHub, so a run after a long gap starts from the seeds.
- Restoring the schedule is a rule change, recorded as this one is.
