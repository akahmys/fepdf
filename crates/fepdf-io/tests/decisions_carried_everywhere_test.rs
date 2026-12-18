//! Every report type carries the decision log.
//!
//! Phase B's last item was to surface it beyond the audit. Without a check this is
//! a claim in a roadmap: a report added later would omit it and nothing would say
//! so. Asserting on the reports rather than on the CLI keeps this fast; the
//! renderers all read the same field.

use fepdf_io::file_structure::FileStructure;

/// A file with 300 bytes before `%PDF-`, which is a `Repaired` under 7.5.2.
fn prefixed() -> Vec<u8> {
    // The junk goes on *after* the table is written, so every offset in it is 300
    // bytes short of where the object now sits. That is the repair being checked.
    let mut prefixed = vec![b'X'; 300];
    prefixed.extend_from_slice(&fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
    ]));
    prefixed
}

#[test]
fn every_report_carries_the_decision_log() {
    let bytes = prefixed();

    let structure = FileStructure::survey(&bytes).expect("structure");
    let catalog = fepdf_io::reader::survey_catalog(&bytes).expect("catalog");
    let interactive = fepdf_io::reader::survey_interactive(&bytes).expect("interactive");

    for (name, decisions) in [
        ("structure", &structure.decisions),
        ("catalog", &catalog.decisions),
        ("interactive", &interactive.decisions),
    ] {
        assert!(
            decisions.iter().any(|d| d.clause == "7.5.2"),
            "{name} does not carry the 7.5.2 repair: {decisions:?}"
        );
    }
}

#[test]
fn a_conforming_file_leaves_every_report_silent() {
    // The other half: a log that is never empty is a log nobody reads. Strip the
    // prefix and the same file must record nothing anywhere.
    let bytes = prefixed()[300..].to_vec();

    assert!(FileStructure::survey(&bytes).expect("structure").decisions.is_empty());
    assert!(fepdf_io::reader::survey_catalog(&bytes).expect("catalog").decisions.is_empty());
    assert!(
        fepdf_io::reader::survey_interactive(&bytes).expect("interactive").decisions.is_empty()
    );
}

/// A file whose `/Info /ModDate` and XMP `xmp:ModifyDate` disagree (14.3.3).
fn metadata_disagrees() -> Vec<u8> {
    let xmp = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
        <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
        xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
        <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">\
        <xmp:ModifyDate>2024-11-08T09:08:18+09:00</xmp:ModifyDate>\
        </rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";
    fepdf_fixtures::Pdf::new().trailer_entries("/Info 5 0 R").assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string(),
        format!(
            "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream",
            xmp.len()
        ),
        "<< /ModDate (D:20241114200008+09'00') >>".to_string(),
    ])
}

/// `FileStructure::survey` reports the raw read's decisions, and refinement's are
/// not among them.
///
/// **`survey`'s doc comment used to claim otherwise** — "the decisions reported are
/// the ones a caller would get from `Document::open`" — and measurement said no:
/// `fepdf inspect info samples/fy05.pdf` showed one 14.3.3 ambiguity where
/// `inspect structure` on the same file printed "none — the file was read without
/// departing from the standard". Both blocks carry the same heading, so a reader
/// comparing them was told two different things about one file.
///
/// The two scopes are both legitimate: `survey` reads layout and has no reason to
/// reconcile metadata. What was wrong was calling the narrower one by the wider
/// name. This test pins the difference so the wording cannot drift back.
#[test]
fn a_layout_survey_does_not_carry_refinements_decisions() {
    let bytes = metadata_disagrees();

    let opened = fepdf_io::ingest::open(
        bytes::Bytes::from(bytes.clone()),
        &fepdf_io::ingest::IngestionOptions::default(),
    )
    .expect("opens");
    assert!(
        opened.decisions.entries().iter().any(|d| d.clause == "14.3.3"),
        "opening the document should reconcile the two dates: {:?}",
        opened.decisions.entries()
    );

    let structure = FileStructure::survey(&bytes).expect("structure");
    assert!(
        !structure.decisions.iter().any(|d| d.clause == "14.3.3"),
        "a layout survey does not refine metadata: {:?}",
        structure.decisions
    );
}
