# ADR-0152: The macOS builds run on an image GitHub still hosts

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)

## Context

`multi_platform_build.yml` built both macOS targets on `macos-14`:
`aarch64-apple-darwin` natively, and `x86_64-apple-darwin` by cross-compiling. They last
succeeded on 2026-10-26. On 2026-11-28 and on 2026-12-18 both jobs failed within a
second with "The configuration 'macos-14-arm64-us-default' is not supported". The
Publish job depends on every build, so it was cancelled.

On 2026-12-18 the `actions/runner-images` table listed macOS 15 and 26, Arm64 and x64,
and no macOS 14. Its policy keeps the latest two GA versions. By TESTING.md's V6 a release
is tagged only on a commit where every workflow succeeded, so no release could have been
cut in this time.

## Decision

- Both macOS jobs run on **`macos-26`**, an Arm64 image. The Intel target is still
  cross-compiled there, as it was on `macos-14`.
- The label is pinned rather than `macos-latest`, as `windows-2022` is, so that an image
  change shows up as a commit instead of arriving unannounced. `macos-26` is the newer of
  the two images kept, so it is the later of the two to be retired.

## Consequences

- Rust sets the binaries' minimum macOS version itself (its deployment-target default),
  independent of the image's SDK, so building on 26 does not raise what the shipped
  binaries require. This is the toolchain's default, not something measured here.
- The first push after this commit is the test, since a hosted runner cannot be run
  locally.
- When GitHub retires `macos-26`, this fails the same way, and the fix is the same edit.
