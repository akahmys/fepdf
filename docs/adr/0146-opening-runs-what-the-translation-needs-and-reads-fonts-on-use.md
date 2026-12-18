# ADR-0146: Opening runs what the translation needs, and reads the fallback faces on use

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-8b asked for an inventory, per frontend, of what parses when a file is opened
and what only after a reader acts, each marked needed by default or gateable, and for
what could be gated to be gated. Three candidates were known by reading and none was
measured: refinement on by default, missing appearances given on every open
(ADR-0120), and `fepdf-mcp` building with `render`.

A probe, kept outside the tree, opened each of the ten samples and the 515 files under
`target/external/` three times in a release build and kept the fastest, step by step. It
also saved each file opened with and without refinement, both stamped with one moment so
two saves of one document agree byte for byte. On 2026-12-18:

- Every frontend opened through `PdfDocument::open_with_options`, so the list was one
  list.
- **Refinement** was 17% of opening across the external files and 1.33 s of 2.57 s on
  `intel_sdm.pdf`. Without it a save differed on 514 of the 515 external files and on all
  ten samples, and the decisions differed on 14.
- **Missing appearances** cost at most 3.6 ms on a sample and 0.01% of opening across the
  external files.
- **`render`** gave `fepdf-mcp` 303 crates against 261 without it, by
  `cargo tree -e normal`. Its `Cargo.toml` said 285 against 116, from 2026-09-08; the
  part without it had grown since.
- **The fallback faces**, which no list had named, were read from disk on every open:
  about 25 MB, 2.3 to 5.8 ms, against about 3 ms to open a small external file whole.
  Nothing during opening used them. Ingestion ran on a document with none, and
  `Document::open` read them after it.

## Decision

- **The fallback faces are read on first use.** `Document::system_fonts` is a
  `SystemFonts`, which reads them the first time a face is asked for and shares what it
  read with every copy of the document. A document being read still has none, as before,
  so ingestion finds the faces it always found.
- **Refinement and missing appearances stay on.** Each changes what a save writes, so
  neither is a gate on attack surface; each is a translation choice, made in ADR-0013 and
  ADR-0120. The CLI's `--no-refinement` and `--no-metadata-recovery` remain for a caller
  who asks.
- **`render` stays on in `fepdf-mcp`.** Turning it off removes `render_page` from the
  tools a client is shown, which is a choice about the server and not a gate. The
  figure in its `Cargo.toml` is re-derived.
- **The inventory is `ARCHITECTURE.md` §4.7**, with the costs and their date.

## Consequences

- A document whose fonts are all embedded never reads the host's. One that needs a face
  reads them at its first draw or text decoding instead of at open. The bytes it is given
  are the same, and `golden_outputs.sh check --external` showed no difference over 531
  inputs.
- A process that opens many documents, the MCP server above all, reads the faces once
  per document that needs them, and not once per document.
- `Document::system_fonts.get(kind)` reads as it did, and `.all()` gives the whole map,
  which is what a `VelloBackend` takes.
