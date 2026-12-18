//! The host's fallback faces are read when a page first needs one, not when a document is
//! opened (ROADMAP AE-8b, ADR-0146).
//!
//! Opening read about 25 MB of the host's font files into every document, which was most
//! of opening a small file, and nothing during opening used them.

use fepdf::PdfDocument;

use fepdf_fixtures::assemble;

/// A one-page document drawing `content` with `resources`.
fn one_page(resources: &str, content: &str) -> PdfDocument {
    let bodies = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
             /Resources << {resources} >> /Contents 4 0 R >>"
        ),
        format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
    ];
    PdfDocument::open(assemble(&bodies).into()).expect("the fixture opens")
}

#[test]
fn opening_a_document_reads_no_fallback_face() {
    let doc = one_page("", "0 0 10 10 re f\n");
    assert!(!doc.inner().system_fonts.is_read(), "opening read the host's fonts");
}

#[test]
fn a_face_the_page_does_not_embed_is_read_when_the_text_is_decoded() {
    let doc = one_page(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        "BT /F1 12 Tf 10 10 Td (a) Tj ET\n",
    );
    assert!(!doc.inner().system_fonts.is_read(), "opening read the host's fonts");
    let _ = doc.extract_text(0).expect("the page interprets");
    assert!(doc.inner().system_fonts.is_read(), "decoding a face it does not embed read nothing");
}
