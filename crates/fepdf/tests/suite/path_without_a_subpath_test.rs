//! A segment or `h` with no subpath open is recorded (8.5.2.1, ROADMAP AE-6c).
//!
//! `PathBuilder` began such a segment at the origin and ignored such an `h`, and said
//! nothing about either.

use fepdf::PdfDocument;

/// A one-page document drawing `content`.
fn page(content: &str) -> PdfDocument {
    let bytes = fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>".to_string(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1),
    ]);
    PdfDocument::open(bytes.into()).expect("the page opens")
}

/// What drawing the page recorded under 8.5.2.1.
fn found(content: &str) -> Vec<String> {
    let doc = page(content);
    doc.extract_text(0).expect("the page reads");
    doc.decisions()
        .into_iter()
        .filter(|d| d.clause == "8.5.2.1" && d.found.contains("no current point"))
        .map(|d| d.found)
        .collect()
}

#[test]
fn each_construction_operator_without_a_subpath_is_recorded() {
    for (op, content) in [
        ("l", "10 10 l S"),
        ("c", "1 1 2 2 3 3 c S"),
        ("v", "2 2 3 3 v S"),
        ("y", "1 1 3 3 y S"),
        ("h", "h n"),
    ] {
        let found = found(content);
        assert!(found.iter().any(|f| f.contains(&format!("{op:?}"))), "{op}: {found:#?}");
    }
}

#[test]
fn a_segment_after_painting_has_no_subpath_either() {
    // Painting ends the path (8.5.3), so the `l` after `S` starts from nothing.
    assert_eq!(found("0 0 m 5 5 l S 10 10 l S").len(), 1);
}

#[test]
fn a_well_formed_path_records_nothing() {
    assert!(found("0 0 m 5 5 l 1 1 2 2 3 3 c h S 10 10 5 5 re 1 1 l h f").is_empty());
}
