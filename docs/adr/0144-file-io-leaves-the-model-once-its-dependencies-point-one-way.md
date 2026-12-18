# ADR-0144: File I/O leaves the model, once its dependencies point one way

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)

## Context

The owner asked for the library to read as four parts: the model, the operations, file
I/O, and the bridge to a rendering library. Two of the four existed already: the
operations are `fepdf-doc` (Rule D), and the bridge is `fepdf-content`'s `RenderBackend`
with `fepdf-render` implementing it (Rule B). File I/O did not. It sat inside
`fepdf-model`, the largest crate (42,374 lines on 2026-12-18), beside the graph it reads
into and writes out of.

Eleven of `fepdf-model`'s modules were taken as I/O: `reader`, `writer`, `parser`,
`filters`, `decrypt`, `encryption`, `file_structure`, `ingest`, `refine`, `source` and
`signature`. A grep for `crate::<module>` and `fepdf_model::<module>` over the crate's
sources counted the references between its modules. Measured 2026-12-18:

- I/O to the rest: `object` 50, `interpretation` 33, `handle` 24, `arena` 17, `error` 17,
  `access` 13, and fewer elsewhere. These point the way a split needs.
- The rest to I/O: **46 sites in production code**, and 10 more in test modules. These
  point back, and each one is a cycle once the two halves are separate crates. They
  fell into four kinds:
  1. **25** were helpers that give a value its meaning, kept in `refine`: text strings
     and names (`refine::text`, 7.9.2), dates (`refine::metadata::parse_date_string`,
     7.9.4), and what an XMP packet carries (`refine::xmp_carry`), called from
     `metadata`, `object`, `font`, `access`, `actions` and `declarations`.
  2. **11** were ways in from bytes kept on model types: `Document::open` calling
     `reader::load_document` and `Ingestor::ingest`; `catalog` and `interactive` reading
     raw bytes through `reader` and `decrypt::unlock_raw`; and the constant
     `decrypt::NO_SECURITY`.
  3. **4** were a stream decoded on demand: `arena` and `actions` calling `filters`,
     whose `process_arena_filters` resolves `/DecodeParms` through the arena, and whose
     codecs themselves reach `parser` (CCITT) and `graphics::PixelFormat` (JPX).
  4. **6** were single sites: `inline_image` using `parser`, `font` using
     `ingest::discovery::accumulate_resources`, `coverage` using `file_structure`, and
     `lib.rs` re-exporting `refine`.

Outside the crate, 14 files in `fepdf`, 16 in `fepdf-doc`, 5 in `fepdf-audit` and 3 in
`fepdf-content` named these modules; no frontend did. `fepdf-macros` generates paths into
`fepdf_model::object` only.

The count is a grep, not the compiler's; a reference spelled any other way is not in it.

## Decision

- **File I/O becomes a crate of its own, `fepdf-io`, below the facade and above the
  model.** The owner chose the name. Rule C holds: reading and writing move together.
- **The dependencies are turned first, and the crate is cut last.** Moving the files
  while 46 sites point back would be a cycle that cargo refuses, and fixing those sites
  inside one crate keeps each step small enough to compare. The order, and what each
  step moves, is ROADMAP Phase AF.
- **What gives a value its meaning stays in the model; what turns bytes into a
  `Document`, and a `Document` into bytes, is I/O.** The first kind of site above moves
  down. `ingest` and `refine`'s pipeline, where reading records its `Decision`s
  (`ARCHITECTURE.md` §4.3), go with I/O, since that is the read half of the round trip.
- **`parser` stays in the model.** It makes objects out of bytes in an arena, and a
  content stream's inline image needs it as the reader does.
- **`filters`' codecs go below the model, into `fepdf-codec`.** The model decodes a
  stream on demand, so the codecs cannot sit above it. A crate of their own, rather than
  `fepdf-syntax`, leaves that crate as [ADR-0002](0002-the-syntax-layer-is-lexer-and-crypto-only.md)
  made it. What resolves `/DecodeParms` through the arena stays in the model.
- **FDF and XFDF split on the same line.** Their bytes to values, and values to bytes,
  go to `fepdf-io`; applying the values to a document stays an operation.

## Consequences

- Each step before the cut changes no output. `scripts/test/golden_outputs.sh check`
  compares a plain, a linearised and an encrypted save, the text, the fonts, the
  coverage and the decisions per input, so a step that moves behaviour shows up there.
- The cut changes `ARCHITECTURE.md` §2 and §3, and it is a rule change: four audit
  scripts and `status.sh` name `decrypt.rs`, `writer.rs`, `filters/jpx.rs`,
  `refine/mod.rs` or `IngestionOptions` by their path in `fepdf-model`. That commit
  amends this record and names it, as the `commit-msg` hook requires.
- `fepdf`, `fepdf-doc`, `fepdf-audit` and `fepdf-content` change their imports. No
  frontend does, because Rule A already kept them above the facade.
- The way in from bytes changes its home: `Document::open` becomes a function of the
  I/O crate, and the facade calls that.
- A writer for another version has a place to go
  ([ADR-0145](0145-pdf-1-7-output-is-a-slot-not-a-feature.md)).
