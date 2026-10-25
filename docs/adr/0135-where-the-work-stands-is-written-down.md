# ADR-0135: Where the work stands is written down, and a unit stops when it is stuck

- **Status**: Accepted
- **Date**: 2026-10-25
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-5. Nothing in the repository said where the work stood. ROADMAP.md says what
each phase delivered once it closes. What was half done, what was next and what was
unresolved lived only in a session's context. On 2026-10-19 a session resumed without that
context. AD-3's ROADMAP entry already read "Done" while the work was uncommitted and its
hand-written ciphers had no tests, and the state had to be worked out again from git and
the tree. The owner's Rust project template keeps a Status section, overwritten at the end of each
unit of work, and stops a unit after three attempts that fail to explain a failure.

## Decision

- ROADMAP.md has a Status section: what was done, the next step, and every unresolved
  problem, uncommitted work included. It is overwritten at the end of each unit of work.
  It is a snapshot; history is in git.
- PLANNING.md's "A unit of work" says so. It adds the stop: after three attempts that fail
  to explain a failure or a mismatch, record what fails, where, by how much, what was
  tried and the hypothesis, and stop rather than loosen a test.

## Consequences

Nothing checks either. A Status that is not updated reads as current, which is the failure
this is meant to prevent, so it is held by review and by the start of each unit reading it.
