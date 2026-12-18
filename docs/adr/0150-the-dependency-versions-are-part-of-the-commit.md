# ADR-0150: The dependency versions are part of the commit

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)

## Context

`.gitignore` listed `Cargo.lock` from the first commit, `a8a6830`, so each checkout chose
its own dependency versions. A checkout already built kept its lock. A clone, a worktree or
a CI runner resolved whatever was newest that day.

This came to light on 2026-12-18. During AF-6 the DCT re-encode of a save seemed to depend
on where the binary was built. Measured that day:

- A worktree of the same commit resolved 242 of 573 packages differently from this
  checkout. Among them were zune-jpeg 0.5.15 → 0.5.17, miniz_oxide 0.8.9 → 0.9.1 and
  flate2 1.1.9 → 1.1.11, and zlib-rs, which this checkout did not have.
- A program that only decodes, built both ways, decoded 16 of the 17 DCT images in
  `samples/02_低段汚水ポンプ電動機.pdf` to different pixels. Built here, the saves matched
  its pixels exactly, so the code downstream of the decoder behaved the same in both
  builds.
- An embedded file in `8.9.2.4.10-t01-fail-a.pdf` of the PDF/UA-2 corpus decoded to 29,090
  bytes with the older flate stack and to "incomplete deflate stream" with the newer one.

So the translator's output varied with the day it was built, not only with its code (the
first principle in `AGENTS.md`). CI's `cargo test --workspace` resolved afresh on every
run. The golden baseline in `out/golden/` held only for this checkout's lock. A dependency
release would have made it read DIFFER with no change to the code.

## Decision

- **`Cargo.lock` is tracked.** The workspace ships executables (the CLI, the GUI and the
  MCP server), and a lock is how Cargo pins what they are built from.
- **CI builds with `--locked`.** `ci.yml` runs `cargo fetch --locked` before the audit,
  and passes `--locked` to check, test and clippy. The release build in
  `multi_platform_build.yml` passes it as well. A lock the manifests have moved past fails
  the run instead of being re-resolved.
- **The audit's `[Lock]` step** fails when `Cargo.lock` is not tracked or
  `cargo metadata --locked` refuses it. It runs before any other `cargo` in the script,
  because every other `cargo` command would rewrite a stale lock without saying so.
- **An update of dependencies is a commit of its own** (`TESTING.md` §2). That way an
  output that moves can be traced to the update. Nothing checks this rule.
- **`fuzz/Cargo.lock` stays untracked.** The fuzzer builds with the nightly toolchain,
  outside the workspace and the gate
  ([ADR-0136](0136-every-way-in-is-fuzzed-and-a-slow-input-is-not-a-finding.md)). It runs
  only when started by hand ([ADR-0143](0143-the-fuzzer-runs-when-asked-not-every-night.md)),
  and a finding becomes a workspace test (F3). Its versions do not reach anything that
  ships.

## Consequences

- The lock tracked is this checkout's lock, so the golden baseline and the AF-6
  comparisons stay valid against it.
- The step was shown to fire both ways. Removed from the index (`git rm --cached`), the
  lock failed the first check. With a dependency added to a manifest and the lock left
  as it was, the second check failed.
- A clone and CI now build what the gate built.
