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

## Amendment, AF-3 (2026-12-18)

The codecs moved to `fepdf-codec`, and `silent_branches.py`'s exemption for
`JpxFilter::format_of` moved with `jpx.rs`, from `crates/fepdf-model/src/filters/` to
`crates/fepdf-codec/src/`. Pointing it back at the old path once made the count of
silent arms go from 3 to 4 and reported the old entry as stale.

What a codec is given changed shape on the way. It had been a `FilterContext` holding
the raw `/DecodeParms` object and the arena, and each codec resolved what it read. It is
now a `Params`: the integers, the booleans and, for `/JBIG2Globals` under `/JBIG2Decode`
alone, the decoded stream, which the model's `filters` resolves before it calls a codec.
Two things followed:

- `/DecodeParms` given as an indirect reference inside an array of them reached the
  predictor unresolved and was refused as not a dictionary, while LZW and CCITT
  resolved the same value and read it. Every codec now sees it resolved.
- CCITT interned each key it looked up into the arena. Nothing reads those names, and
  it no longer does.

- Decoding `/JBIG2Globals` had always gone back through the filters, and the codec had
  done it out of the audit's sight. Once the model did it, Rule 6's check found the cycle,
  and it was real: a globals stream that named itself overflowed the stack. The globals
  are now read one level down and not from inside themselves, which Table 13 allows,
  since it gives them no globals of their own. Removing that bound once made the new
  test abort with a stack overflow.

`golden_outputs.sh check --external` agreed with the baseline over 531 inputs, so none of
these moved an output there.

## Amendment, AF-5 (2026-12-18)

The cut was made: `reader`, `writer`, `decrypt`, `encryption`, `file_structure`,
`ingest`, `refine`, `source`, `signature` and `coverage` left `fepdf-model` for
`fepdf-io`. The owner approved moving the rule sites that named them. Each check
named the same function at the new path:

- `unbounded_recursion.py`: `decrypt_value` and `write_object`.
- `silent_branches.py`: `Credentials::build_handler`.
- `verify_compliance.sh`, Rule 5: the exemption for `refine/mod.rs`.
- `status.sh`: the `IngestionOptions` row.

Run against the old paths, the first two reported each entry as a STALE EXEMPTION and
failed. Rule 5's exemption for `refine/mod.rs` was moved and not tested that way: the
file has no `match self` since AF-1 took `RefinedObject`'s impl to `object/refined.rs`,
so it likely exempts nothing, and Rule 5 has no stale check to say so.

Tests went with what they test. Nine integration tests and eleven examples of the
model's opened a file and moved whole. Seven test modules inside the model's sources
did too, and at the boundary fifteen tests among them turned out to read no file. Those
went back to the model: seven of `catalog`'s, six of `metadata`'s and two of `font`'s.
Ten helpers in `access`, `accumulate_resources`, `parse_inline_image` and
`build_refined_metadata_map` became `pub`, because the I/O crate or its tests now call
them from outside.

The crate-level `#![expect]` lists were counted again rather than divided by hand. Each
crate's clippy was run with its list removed, and each lint's sites were counted:
`cast_possible_truncation` is 50 in the model and 10 in I/O, for example.
