# The fuzzer

ROADMAP Z-1 and AE-6. One target for each way the engine reads bytes a caller hands it
(TESTING.md F1):

| Target | What it does with the bytes |
| :--- | :--- |
| `open_draw_save` | Opens them as a document, draws the first page, extracts its text and saves it |
| `type1_program` | Reconstructs them as an embedded font program, a Type 1 one converted to CFF |
| `fdf_import` | Imports them as an FDF file into an empty document (12.7.8) |
| `xfdf_import` | Imports them as an XFDF file (ISO 19444-1) |
| `image_pages` | Makes a page of them as a picture: JPEG, PNG or TIFF |
| `plain_text` | Sets them as plain text, read as UTF-8 with replacement |
| `pkcs12` | Reads them as a `.p12`/`.pfx` file with a password |
| `render_cpu` | Opens them as a document and draws its first page with Vello's CPU rasteriser, the one target that reaches Vello |

A refusal is an answer. A panic, a hang past the per-input timeout, or an allocation past
the memory limit is a finding, and becomes a test the way Z-2's did
(`crates/fepdf/tests/suite/hostile_input_test.rs`).

**Not in the gate, and not in the workspace** ([ADR-0113](../docs/adr/0113-another-projects-findings-cross-as-facts-not-code.md)):
`cargo-fuzz` builds on nightly, and the gate's toolchain is pinned to 1.98.1.

## Running

Once: `cargo install cargo-fuzz`. Then, from the repository root,
[`scripts/test/fuzz.sh`](../scripts/test/fuzz.sh) runs each target for the seconds it is
given (900 by default) and fails if one finds anything; `FUZZ_TARGETS=type1_program`
runs one. It holds the flags. `.github/workflows/fuzz.yml` runs it when started by
hand (`gh workflow run fuzz.yml`), keeps the corpus from one run to the next, and uploads
what it finds.

```bash
./scripts/test/fuzz.sh 900
```

`-a` keeps debug assertions on, so an arithmetic overflow is a finding rather than a
wrapped value. **The timeout is 60 s because the build is instrumented**: under the address
sanitizer and debug assertions an input runs some thirty times slower than in a release
build, so 60 s here is about two seconds there. 10 s flagged as hangs pages that a release
build draws in a third of a second.

The page is drawn into a backend that counts calls and keeps none. The fixtures'
`Recorder` keeps every call, and a page nesting Type 3 glyphs to the limit makes about six
million of them (2026-10-08): a run with it ran out of memory measuring the recorder.

The corpus and what a run finds live under `target/fuzz/`, beside the other generated
corpora, and are not committed.

## Seeds

- `open_draw_save`: every PDF of 64 KiB or less under `target/external/`
  (`scripts/test/fetch_external_corpus.sh`) and `target/malformed/`
  (`scripts/test/make_malformed.py`).
- `type1_program`: the `/FontFile` programs of the external files that embed Type 1,
  taken out with `qpdf --show-object=N --filtered-stream-data`.
