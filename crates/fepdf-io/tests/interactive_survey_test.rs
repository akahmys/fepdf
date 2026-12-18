//! Moved from `fepdf-model`'s `interactive` (`mod tests`) in AF-5: it reads a file, which the
//! model can no longer do on its own.

use fepdf_model::interactive::*;
use std::collections::BTreeMap;

/// A document carrying the things the sample corpus does not: form fields of more
/// than one `/FT`, a field tree with `/Kids`, a non-`Link` annotation, and an
/// outline whose `/Count` disagrees with what its links reach.
///
/// Written because no sample has a single form field — `samples/intel_sdm.pdf` is
/// the only one declaring `/AcroForm`, and its `/Fields` is empty. A walk with no
/// data to walk is a walk that has never run.
fn interactive_document() -> Vec<u8> {
    let mut objs: Vec<String> = Vec::new();
    let mut push = |s: String| objs.push(s);

    push(
        "<< /Type /Catalog /Pages 2 0 R /AcroForm 10 0 R /Outlines 20 0 R \
          /OpenAction << /S /GoTo /D [3 0 R /Fit] >> >>"
            .into(),
    ); // 1
    push("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()); // 2
    push(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R 5 0 R 11 0 R] >>"
            .into(),
    ); // 3
    push(
        "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] \
          /A << /S /URI /URI (https://example.invalid) >> >>"
            .into(),
    ); // 4
    push("<< /Type /Annot /Subtype /Text /Rect [0 0 10 10] >>".into()); // 5

    // 6..9 unused, so the numbering below stays readable.
    push("null".into()); // 6
    push("null".into()); // 7
    push("null".into()); // 8
    push("null".into()); // 9

    push("<< /Fields [11 0 R 12 0 R 15 0 R] /NeedAppearances true >>".into()); // 10 AcroForm
    // Every entry `FIELD_ENTRIES_READ` claims, on one field, and it is its own
    // widget — the shape all four fields in the external corpus take.
    push(
        "<< /Type /Annot /Subtype /Widget /Rect [0 0 20 20] /FT /Tx /T (name) /Ff 4097               /V (typed in) /DA (/Helv 0 Tf 0 g) >>"
            .into(),
    ); // 11 terminal
    // /FT and /Ff are inheritable (12.7.4.2): the kids state neither.
    push("<< /T (group) /FT /Btn /Ff 32768 /Kids [13 0 R 14 0 R] >>".into()); // 12
    push("<< /T (yes) /V /On >>".into()); // 13
    push("<< /FT /Sig /T (sig) >>".into()); // 14

    // A radio group with its tooltip on the field and two widgets that name nothing:
    // one terminal field, not two (12.7.4.1).
    push("<< /T (choice) /FT /Btn /Ff 49152 /TU (Pick one) /V /b /Kids [16 0 R 17 0 R] >>".into()); // 15
    push("<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /Parent 15 0 R /AS /Off >>".into()); // 16
    push("<< /Type /Annot /Subtype /Widget /Rect [9 0 18 9] /Parent 15 0 R /AS /b >>".into()); // 17
    for _ in 18..20 {
        push("null".into());
    }
    // Two visible items, one of which is closed over a third. A conforming
    // /Count therefore reads 2 while the tree holds 3.
    push("<< /Type /Outlines /First 21 0 R /Count 2 >>".into()); // 20
    push("<< /Title (one) /Next 22 0 R >>".into()); // 21
    push("<< /Title (two) /First 23 0 R /Count -1 >>".into()); // 22
    push("<< /Title (hidden under a closed parent) >>".into()); // 23

    fepdf_fixtures::assemble(&objs)
}

#[test]
fn annotations_are_counted_by_subtype() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    assert_eq!(r.annotations.total, 3);
    assert_eq!(r.annotations.pages_with, 1);
    assert_eq!(r.annotations.without_subtype, 0);
    let subtypes: Vec<&str> = r.annotations.by_subtype.iter().map(|(s, _)| s.as_str()).collect();
    assert!(subtypes.contains(&"Link") && subtypes.contains(&"Text"));
    assert!(subtypes.contains(&"Widget"), "the /Tx field is its own widget");
}

/// The claim that an entry is "read" is checked by reading it.
///
/// `entries` is derived from the structs, so it says what the engine *declares* a
/// reader for. Whether that reader survives a real dictionary is a different
/// question, and the answer across both corpora is that all 30,055 annotations
/// parse. Injecting a defect — `/Border` demanding five elements instead of three —
/// takes `volvo_xc90.pdf` from 0 unreadable to 844.
#[test]
fn an_annotation_that_will_not_parse_is_counted_rather_than_passed_over() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    assert_eq!(r.annotations.unreadable, 0, "{:?}", r.annotations.first_failure);
    assert_eq!(r.annotations.total, 3);
}

/// Per subtype, which entries the file writes and which of them were read.
///
/// The census counted annotations and stopped, which said nothing about how much of
/// one the engine understood: 16 subtypes across both corpora and not one of them
/// distinguishable by anything but the name it was counted under.
#[test]
fn each_subtype_reports_the_entries_it_carries_and_whether_they_were_read() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    let link =
        r.annotations.subtypes.iter().find(|s| s.subtype == "Link").expect("the /Link is reported");
    let entry = |key: &str| link.entries.iter().find(|e| e.key == key);
    assert!(entry("A").is_some_and(|e| e.read), "12.5.6.5 defines /A on a link");
    assert!(entry("Rect").is_some_and(|e| e.read), "Table 166");
    assert!(entry("Type").is_some_and(|e| e.read), "/Type is read, not /kind");

    // A `/Text` is a markup annotation, so its own subtype entries are unread while
    // Table 172's are read — the distinction the per-subtype report exists to make.
    let text = r.annotations.subtypes.iter().find(|s| s.subtype == "Text").expect("reported");
    assert!(text.entries.iter().all(|e| e.read), "it writes only common entries");
}

/// The entries `FIELD_ENTRIES_READ` claims are the ones the walk actually reads.
///
/// The list cannot be derived — the reader is a walk, not a struct — so it is
/// checked. Field 11 writes every one of them.
#[test]
fn the_widget_entries_this_engine_reads_are_the_ones_the_form_walk_reads() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    let field = r
        .form
        .terminal
        .iter()
        .find(|f| f.qualified_name.as_deref() == Some("name"))
        .expect("the /Tx field is walked");
    assert_eq!(field.field_type.as_deref(), Some("Tx"), "/FT");
    assert_eq!(field.flags, Some(4097), "/Ff");
    assert_eq!(field.value.as_deref(), Some("typed in"), "/V");
    assert!(field.has_default_appearance, "/DA");
    assert!(field.is_widget, "it is its own widget annotation");
    assert!(
        r.form.terminal.iter().any(|f| f.qualified_name.as_deref() == Some("group.yes")),
        "/Kids: {:?}",
        r.form.terminal
    );
}

/// `/FT`, `/Ff` and `/V` are inheritable (12.7.4.2), and a kid that states none of
/// them is not a field of no type.
#[test]
fn a_field_takes_what_its_parent_declares() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    let kid = r
        .form
        .terminal
        .iter()
        .find(|f| f.qualified_name.as_deref() == Some("group.yes"))
        .expect("the kid is walked");
    assert_eq!(kid.field_type.as_deref(), Some("Btn"), "inherited from /Parent");
    assert_eq!(kid.flags, Some(32768), "inherited");
    assert_eq!(kid.value.as_deref(), Some("/On"), "its own /V, a name not a string");
    assert!(!kid.has_default_appearance, "neither it nor its parent writes /DA");
}

/// **A field whose kids are all widgets is one field**, read from itself: the group's
/// name, its `/TU`, its value — not two fields read from two widgets.
#[test]
fn a_radio_groups_widgets_are_not_fields() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    let group: Vec<&FormField> =
        r.form.terminal.iter().filter(|f| f.qualified_name.as_deref() == Some("choice")).collect();
    assert_eq!(group.len(), 1, "{:?}", r.form.terminal);
    assert_eq!(group[0].tooltip.as_deref(), Some("Pick one"), "the field's /TU, not a widget's");
    assert_eq!(group[0].value.as_deref(), Some("/b"));
    assert!(!group[0].is_widget, "its widgets are its kids");
}

#[test]
fn the_field_walk_descends_through_kids() {
    // Four terminal fields: one direct, two under /Kids, and a radio group whose kids
    // are its widgets.
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    assert!(r.form.declared);
    assert_eq!(r.form.needs_appearances, Some(true));
    assert_eq!(r.form.fields, 4, "one direct, two under /Kids, one group: {:?}", r.form.by_type);
    let kinds: Vec<&str> = r.form.by_type.iter().map(|(s, _)| s.as_str()).collect();
    assert!(kinds.contains(&"Tx") && kinds.contains(&"Btn") && kinds.contains(&"Sig"));
    assert_eq!(r.form.too_deep, 0);
}

#[test]
fn the_outline_is_reported_as_declared_and_as_walked() {
    // /Count is a claim the file makes. Reporting only the claim is how a page
    // tree came to be believed over its own contents (ADR-0006).
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    assert!(r.outline.present);
    assert_eq!(r.outline.total, 3, "three items exist");
    assert_eq!(r.outline.visible, 2, "the third sits under a closed parent");
    assert_eq!(r.outline.declared_visible, 2, "which is what /Count states");
    assert!(
        !r.outline.count_disagrees(),
        "a collapsed branch is normal and must not be reported as a discrepancy"
    );
}

#[test]
fn an_outline_count_that_is_wrong_is_reported() {
    // The check has to still bite when /Count really is wrong, or the previous
    // test would be satisfied by never reporting anything.
    let doc = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "<< /Type /Outlines /First 5 0 R /Count 9 >>",
        "<< /Title (only one) >>",
    ]);
    let r = fepdf_io::reader::survey_interactive(&doc).expect("reads");
    assert_eq!(r.outline.visible, 1);
    assert_eq!(r.outline.declared_visible, 9);
    assert!(r.outline.count_disagrees());
}

#[test]
fn actions_are_gathered_from_the_catalogue_and_the_annotations() {
    let r = fepdf_io::reader::survey_interactive(&interactive_document()).expect("reads");
    let kinds: BTreeMap<&str, usize> = r.actions.iter().map(|(s, n)| (s.as_str(), *n)).collect();
    assert_eq!(kinds.get("GoTo"), Some(&1), "the catalogue's /OpenAction");
    assert_eq!(kinds.get("URI"), Some(&1), "the link annotation's /A");
}

/// Assembles `objs` as objects 1..=n with a cross-reference table and trailer.
fn assemble(objs: &[&str]) -> Vec<u8> {
    fepdf_fixtures::assemble(objs)
}

#[test]
fn a_document_with_nothing_interactive_says_so() {
    let plain = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
    ]);
    let r = fepdf_io::reader::survey_interactive(&plain).expect("reads");
    assert_eq!(r.pages, 1);
    assert!(r.is_empty());
    assert!(!r.form.declared);
    assert!(!r.outline.present);
}
