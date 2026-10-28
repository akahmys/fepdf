//! A path under a transformation the rasteriser cannot represent is not drawn, and the
//! page says so (ROADMAP AE-6b).
//!
//! A Type 3 glyph that shows text in its own font draws itself, 64 levels deep, each level
//! scaled by the font size times `/FontMatrix`: here 10 x 0.001, so the innermost levels
//! are drawn at a scale near 1e-128. Vello works in `f32`, where that is zero, and its CPU
//! path panicked computing tiles from it (`vello_shaders` `path_count`). The fuzzer never
//! reached it: its target draws into a counting backend. Found replaying an old finding.

use fepdf::{PdfDocument, Rasteriser};

/// A one-page document whose Type 3 glyph `a` shows `a` in its own font and then strokes
/// and fills a triangle.
fn self_drawing_type3(font_matrix: &str) -> Vec<u8> {
    let page = "BT /F 10 Tf 0 10 Td (a) Tj ET";
    let glyph = "(a) Tj 730 20 l b*";
    fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 80] /Contents 4 0 R \
         /Resources << /Font << /F 5 0 R >> >> >>"
            .to_string(),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 750 750] /FontMatrix {font_matrix} \
             /CharProcs << /g 6 0 R >> /Encoding << /Differences [97 /g] >> /FirstChar 97 \
             /LastChar 97 /Widths [1000] /Resources << /Font << /F 5 0 R >> >> >>"
        ),
        format!("<< /Length {} >>\nstream\n{glyph}\nendstream", glyph.len()),
    ])
}

fn render_on_the_cpu(bytes: Vec<u8>, name: &str) -> PdfDocument {
    let doc = PdfDocument::open(bytes.into()).expect("it opens");
    let path = std::env::temp_dir().join(format!("fepdf_unrepresentable_{name}.png"));
    doc.render_page_to_file_with(0, &path, Rasteriser::Cpu).expect("the page renders");
    std::fs::remove_file(&path).expect("the render removed");
    doc
}

#[test]
fn a_glyph_drawn_too_small_to_represent_is_not_drawn_and_is_recorded() {
    let doc = render_on_the_cpu(self_drawing_type3("[0.001 0 0 0.001 0 0]"), "small");
    let said = doc.decisions().iter().any(|d| d.clause == "8.3.4");
    assert!(said, "the paths left undrawn are recorded: {:?}", doc.decisions());
}

#[test]
fn a_glyph_drawn_too_large_to_represent_is_not_drawn_and_is_recorded() {
    let doc = render_on_the_cpu(self_drawing_type3("[1 0 0 1 0 0]"), "large");
    let said = doc.decisions().iter().any(|d| d.clause == "8.3.4");
    assert!(said, "the paths left undrawn are recorded: {:?}", doc.decisions());
}
