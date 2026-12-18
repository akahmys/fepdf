# ADR-0145: PDF 1.7 output is a slot, not a feature

- **Status**: Accepted; amends [ADR-0014](0014-the-faithful-copy-path-is-not-built.md)
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)

## Context

[ADR-0014](0014-the-faithful-copy-path-is-not-built.md) put general PDF 1.7 output out of
scope together with the faithful-copy path, and ROADMAP's "Read broadly, write 2.0" kept
it there, at the cost of PDF/A-3 output. The two are different things. A faithful copy
keeps the source bytes and appends to them, which a normalised `Document` cannot do
(ADR-0013). Writing 1.7 makes a new document, as a 2.0 save does (ADR-0012), and what 2.0
can say that 1.7 cannot is a choice the translator can record as a `Decision`.

The save path was measured on 2026-12-18 for where it assumes 2.0:

- the version is a string, and `written_version` in `crates/fepdf/src/lib.rs` refuses
  anything but `"2.0"`;
- `%PDF-2.0` is written as a literal in `crates/fepdf-model/src/writer/linearized.rs`
  and in `crates/fepdf/src/lib.rs`, past that check;
- an FDF's catalogue gets `/Version 2.0` as a literal, twice, in
  `crates/fepdf-doc/src/fdf.rs`;
- the encryption revision (R6 only, ADR-0015) and the string encoding (UTF-8 is 2.0's)
  are options of their own, not a consequence of the version.

The operations already avoid what 2.0 deprecates (`/NeedAppearances` gives way to drawn
appearances, for one), and what they make is valid 1.7 too, so they need no seam.

## Decision

- **No 1.7 writer is built.** The owner decided on 2026-12-18 that the scope stays as
  ADR-0014 left it.
- **The save path is shaped so one can be added beside the 2.0 writer, as its equal.**
  The version written becomes a type with one value, 2.0, and every choice that depends
  on it — the header, the encryption revisions allowed, the default string encoding —
  is taken from that type in one place. The four literals above go through it.
- **What 2.0 has and 1.7 does not is dropped in one pass, beside the copy a save makes
  (`fepdf-doc`'s `assembly`).** For 2.0 that pass does nothing. A 1.7 writer would fill
  it, recording a `Decision` for each thing it drops.
- **It is an enum and a `match`, not a trait.** With one implementation, a trait is a
  declaration that nothing exercises, which is what
  [ADR-0071](0071-three-declarations-that-read-nothing-and-one-that-wrote-nothing.md)
  removed.

## Consequences

- Adding 1.7 later is a variant, its arm in each `match`, and the body of the lowering
  pass. The compiler lists the arms.
- The type is built after file I/O has its own crate
  ([ADR-0144](0144-file-io-leaves-the-model-once-its-dependencies-point-one-way.md)), so
  the seam is made once, in the place it will stay.
- Building 1.7 output is still a scope change, recorded as this one is, and it reopens
  PDF/A-3.
