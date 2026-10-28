# ADR-0138: A drawing the rasteriser cannot represent is left out, and the page says so

- **Status**: Accepted
- **Date**: 2026-10-26
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-6b. Replaying the fuzz findings left on disk from 2026-10-08, one input made
`publish render --cpu` panic inside `vello_shaders`. The CPU path's `path_count` indexed
a tile array at -5 taken as `usize`, and with other inputs `flatten` asserted against a
NaN. The GPU path drew the same page. The CPU path is also the one taken when the GPU will
not initialise, so on such a machine the page took the process down; the release profile
aborts on panic.

Reduced and rebuilt by hand, the page holds a Type 3 glyph that shows text in its own
font. The interpreter bounds the recursion at 64 levels, each scaled by the font size
times `/FontMatrix`. At 10 × 0.001 the innermost levels draw at a scale near 1e-128, and
with an identity matrix at 1e64. Vello works in `f32`, where the first is zero and the
second infinite, and it computed tiles from them. The fuzzer could not have found this,
because its document target draws into a counting backend that never reaches Vello.

## Decision

- `fepdf-render` checks every fill, stroke, clip, glyph and image before handing it to
  Vello. Each transform coefficient must be finite, the determinant a normal `f32`, and
  the device box within 1e7 pixels. A 14,400-point page at 64 times its size is under a
  million.
- What fails is not drawn. A clip that fails becomes the empty clip, which lets nothing
  through, as a clip at a scale of zero would, and keeps the clip count paired.
- The page records how many drawings were left out, once, as a violation of 8.3.4. At such
  a scale a drawing is smaller than a pixel or larger than any page.
- A fuzz target, `render_cpu`, draws each input's first page through Vello's CPU
  rasteriser. TESTING.md F1 now asks for one.

## Consequences

- `unrepresentable_transform_test.rs` builds both forms of the glyph by hand and fails
  without the check, with the two panics `vello_shaders` gave. `render_cpu`, seeded with
  the glyph and run with the check removed, found it within 60 seconds. With the check it
  ran 13,938 inputs clean in two minutes.
- The check runs on the GPU path as well, so both rasterisers leave out the same drawings.
