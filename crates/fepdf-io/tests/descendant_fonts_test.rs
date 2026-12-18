//! A `/DescendantFonts` that names its own font is followed once, not forever.

use fepdf_io::ingest::IngestionOptions;

/// **The defect this was written for.** `fepdf inspect audit` aborted with
/// `fatal runtime error: stack overflow` on the five objects below: object 5 is a
/// Type0 font whose `/DescendantFonts` array names object 5.
///
/// Found by `scripts/audit/unbounded_recursion.py`, on the run that first listed
/// anything. Five sweeps by hand and a throwaway detector had passed over it — the
/// detector looked for `/Kids`, `/K` and `/Next`, and this walk names none of them.
#[test]
fn a_font_that_descends_from_itself_is_not_followed_forever() {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        "<< /Length 34 >>\nstream\nBT /F1 12 Tf 20 100 Td (hi) Tj ET\nendstream",
        "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
          /DescendantFonts [5 0 R] >>",
    ];
    let out = fepdf_fixtures::assemble(&objects);

    let doc = fepdf_io::ingest::open(bytes::Bytes::from(out), &IngestionOptions::default())
        .expect("the fixture opens");
    let fonts = doc.fonts();

    assert!(!fonts.is_empty(), "the font is surveyed rather than skipped");
    assert!(!fonts[0].is_embedded, "a font that descends only from itself carries no font file");
}
