//! Flattening a page's annotations into its content (12.5.5, ROADMAP AD-2a).
//!
//! **Each annotation that shows is drawn where 12.5.5 places it, and every annotation on
//! the page is removed; a widget is flattened with its field's value.** A flattened page
//! renders as it did, carries no annotation or form field on that page, and its text —
//! both the page's own and what the flattened annotations and widgets drew — still
//! extracts.

use fepdf::{
    AnnotationKind, AnnotationSpec, Authorship, FieldKind, FormFieldSpec, FormValue,
    IngestionOptions, NewField, Operation, PageSelection, PdfDocument, SaveOptions, form_of,
};
use fepdf_fixtures::{assemble, recorder::Recorder};
use kurbo::Affine;

fn round_trip(doc: &PdfDocument) -> PdfDocument {
    let path = std::env::temp_dir().join(format!(
        "fepdf_flatten_{}_{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    doc.save_with_options(&path, "2.0", &SaveOptions::default()).expect("the document saves");
    let bytes = std::fs::read(&path).expect("the saved file reads");
    let _ = std::fs::remove_file(&path);
    PdfDocument::open_with_options(bytes.into(), &IngestionOptions::default())
        .expect("the saved file opens")
}

/// **A flattened page renders as it did, carries no annotation, and its text still
/// extracts** — including a widget's field value and a free-text annotation's words.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "a test reads as one scenario, from its setup to its assertions"
)]
fn a_flattened_page_renders_as_it_did_carries_no_annotation_and_its_text_extracts() {
    let mut doc =
        PdfDocument::from_text("契約書本文", fepdf::TextSetting::default()).expect("a text page");

    doc.apply(Operation::AddAnnotation(AnnotationSpec {
        page: 0,
        rect: [72.0, 620.0, 240.0, 650.0],
        kind: AnnotationKind::Typewriter { contents: "追記テキスト".into(), font_size: 12.0 },
        by: Authorship::default(),
    }))
    .expect("the typewriter annotation applies");

    doc.apply(Operation::AddFormField(NewField {
        name: "signer".into(),
        tooltip: "Signer".into(),
        page: 0,
        rect: (72.0, 560.0, 240.0, 584.0),
        kind: FieldKind::Text { value: String::new() },
    }))
    .expect("the field is added");
    doc.apply(Operation::SetFormFieldValue(FormFieldSpec {
        name: "signer".into(),
        value: FormValue::Text("Yamada Taro".into()),
    }))
    .expect("the field is filled");

    let mut before = Recorder::new();
    doc.render_page(0, &mut before, Affine::IDENTITY).expect("renders before flattening");
    let text_before = doc.extract_text(0).expect("text extracts before flattening");
    assert!(text_before.contains("契約書本文"), "{text_before:?}");
    assert!(text_before.contains("追記テキスト"), "{text_before:?}");
    assert!(text_before.contains("Yamada Taro"), "{text_before:?}");

    doc.apply(Operation::Flatten(PageSelection::All)).expect("flattening succeeds");
    let saved = round_trip(&doc);

    assert!(
        saved.comments(0).expect("comments read").is_empty(),
        "flattened page still carries annotations: {:?}",
        saved.comments(0)
    );
    assert!(
        saved.get_page(0).expect("page 0").get_attribute("Annots").is_none(),
        "flattened page still has /Annots"
    );
    assert_eq!(
        form_of(saved.inner()).fields,
        0,
        "flattened widget's field remained in /AcroForm: {:?}",
        form_of(saved.inner())
    );

    let mut after = Recorder::new();
    saved.render_page(0, &mut after, Affine::IDENTITY).expect("renders after flattening");
    assert_eq!(
        after.device_fills(),
        before.device_fills(),
        "flattening changed the filled shapes the renderer received"
    );
    assert_eq!(
        after.device_text_matrices(),
        before.device_text_matrices(),
        "flattening changed the text matrices the renderer received"
    );
    assert_eq!(after.text(), before.text(), "flattening changed the glyphs the renderer received");

    let text_after = saved.extract_text(0).expect("text extracts after flattening");
    assert_eq!(text_after, text_before, "flattening changed the extracted text");
}

/// **`Do` already applies the form's `/Matrix` (8.10.1), so `cm` before `Do` carries only
/// step 2 of 12.5.5's algorithm.** Putting `appearance_placement` (`Matrix × A`) in `cm`
/// would apply `/Matrix` twice and turn a 90°-rotated appearance by 180°.
#[test]
fn flattening_a_rotated_appearance_does_not_apply_its_matrix_twice() {
    let appearance = "0 0 0 rg 0 0 20 10 re f\n";
    let raw = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [4 0 R] >>",
        "<< /Type /Annot /Subtype /Stamp /Rect [30 50 70 130] /AP << /N 5 0 R >> >>",
        &format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 20 10] /Matrix [0 1 -1 0 0 0] \
             /Resources << >> /Length {} >>\nstream\n{appearance}endstream",
            appearance.len()
        ),
    ]);
    let mut doc = PdfDocument::open_with_options(raw.into(), &IngestionOptions::default())
        .expect("the fixture opens");

    let mut before = Recorder::new();
    doc.render_page(0, &mut before, Affine::IDENTITY).expect("renders before");
    assert_eq!(before.device_fills().len(), 1);

    doc.apply(Operation::Flatten(PageSelection::Single(0))).expect("flattens");

    let mut after = Recorder::new();
    doc.render_page(0, &mut after, Affine::IDENTITY).expect("renders after");
    assert_eq!(
        after.device_fills(),
        before.device_fills(),
        "a rotated appearance landed somewhere else after flattening"
    );
}

/// **A hidden annotation is removed without being drawn into the page.**
#[test]
fn a_hidden_annotation_is_removed_and_not_drawn_when_flattened() {
    let appearance = "0 0 0 rg 0 0 10 10 re f\n";
    let raw = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [4 0 R] >>",
        "<< /Type /Annot /Subtype /Square /F 2 /Rect [20 40 120 90] /AP << /N 5 0 R >> >>",
        &format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> \
             /Length {} >>\nstream\n{appearance}endstream",
            appearance.len()
        ),
    ]);
    let mut doc = PdfDocument::open_with_options(raw.into(), &IngestionOptions::default())
        .expect("the fixture opens");
    doc.apply(Operation::Flatten(PageSelection::All)).expect("flattens");

    let mut after = Recorder::new();
    doc.render_page(0, &mut after, Affine::IDENTITY).expect("renders after");
    assert!(
        after.device_fills().is_empty(),
        "a hidden annotation was drawn into the page: {:?}",
        after.device_fills()
    );
    assert!(doc.get_page(0).expect("page").get_attribute("Annots").is_none());
}
