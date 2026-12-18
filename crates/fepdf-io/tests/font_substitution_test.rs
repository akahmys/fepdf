//! Which face stands in for a font the file does not embed.
//!
//! The order is the standard's: the collection a CID font declares (9.7.3), then
//! `/FontDescriptor` `/Flags` (9.8.2, Table 121), then — only where there is no
//! descriptor, which before PDF 2.0 is legal exactly for the standard 14 — the name
//! (9.6.2.2). What ISO does not decide is which file stands in for each category.

use fepdf_io::ingest::IngestionOptions;
use fepdf_model::font::FallbackFontType;

fn assemble(objects: &[String]) -> bytes::Bytes {
    let out = fepdf_fixtures::assemble(objects);
    bytes::Bytes::from(out)
}

/// A one-page document whose only font is `font`, at object 5.
fn face_chosen_for(font: &str, extra: &[String]) -> Option<FallbackFontType> {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            .to_string(),
        "<< /Length 33 >>\nstream\nBT /F1 12 Tf 20 100 Td (h) Tj ET\nendstream".to_string(),
        font.to_string(),
    ];
    objects.extend_from_slice(extra);
    let doc = fepdf_io::ingest::open(assemble(&objects), &IngestionOptions::default())
        .expect("the fixture opens");
    doc.get_font(fepdf_model::handle::Handle::new(5)).expect("the font loads").fallback_type
}

const SERIF_DESCRIPTOR: &str = "<< /Type /FontDescriptor /FontName /Frobnicate /Flags 2 \
    /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
    /CapHeight 700 /StemV 80 >>";

/// `/Flags` decides, and it is asked before the name.
///
/// **The entry the standard requires, that nothing read.** Arlington gives
/// `/FontDescriptor` as required whenever the file is 2.0 or the font is not one of
/// the standard 14, and `/Flags` as required within it — so this is the declaration,
/// where a name is a guess about the same thing. `/Flags` was declared in the schema,
/// checked for *presence* by the compliance audit, and read by no code until
/// 2026-09-06.
#[test]
fn the_descriptor_is_asked_before_the_name() {
    for (flags, want) in [
        (2, FallbackFontType::Serif),      // bit 2, Serif
        (1, FallbackFontType::Monospace),  // bit 1, FixedPitch
        (32, FallbackFontType::SansSerif), // bit 6, Nonsymbolic and not Serif
    ] {
        let chosen = face_chosen_for(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Frobnicate \
              /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
            &[format!(
                "<< /Type /FontDescriptor /FontName /Frobnicate /Flags {flags} \
                  /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                  /CapHeight 700 /StemV 80 >>"
            )],
        );
        assert_eq!(chosen, Some(want), "/Flags {flags} decides");
    }
}

/// And it wins over a name that says otherwise.
///
/// `Arial` is a standard-14 alias and a sans by every name heuristic. A descriptor
/// declaring Serif is the file's own statement, and it is the one that counts.
#[test]
fn a_declaration_beats_a_name_that_disagrees_with_it() {
    let chosen = face_chosen_for(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial \
          /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
        &[SERIF_DESCRIPTOR.to_string()],
    );
    assert_eq!(chosen, Some(FallbackFontType::Serif), "the descriptor is the declaration");
}
