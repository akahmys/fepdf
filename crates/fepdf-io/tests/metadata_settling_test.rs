//! Moved from `fepdf-model`'s `metadata` (`mod tests`) in AF-5: it reads a file, which the
//! model can no longer do on its own.

use fepdf_model::metadata::*;
use fepdf_model::{Document, Object};

/// Moving the deprecated entries is not a departure and must not be logged as one.
///
/// `ARCHITECTURE.md` §4.3: a decision that fires on conforming input is worse than
/// none, because it makes the log a constant rather than a signal. All nine corpus
/// files carry deprecated `/Info` entries, so recording the move put a line in every
/// one of their logs — the same shape ADR-0008 removed.
#[test]
fn moving_the_deprecated_entries_is_not_recorded() {
    // The disagreement in this fixture is a real loss, so exactly one decision is
    // expected: the ambiguity. Not two.
    let doc = open_fixture(info_and_xmp_disagree());
    let taken = doc.decisions.entries();
    assert_eq!(taken.len(), 1, "{taken:?}");
    assert_eq!(taken[0].severity, fepdf_model::interpretation::Severity::Ambiguity);
}

/// A file whose `/Info` and metadata stream agree loses nothing at all, and says so.
#[test]
fn a_document_that_loses_nothing_records_nothing() {
    let doc = open_fixture(metadata_on_more_than_the_catalogue());
    assert!(doc.decisions.is_conforming(), "{:?}", doc.decisions.entries());
}

/// A document carrying metadata on an object as well as on the catalogue, which is
/// what `--strip` used to walk past: 14.3.2 lets any stream or dictionary that
/// represents a resource bear a `/Metadata` entry, and an Illustrator document
/// puts one on almost everything.
fn metadata_on_more_than_the_catalogue() -> Vec<u8> {
    let packet = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<dc:creator><rdf:Seq><rdf:li>A Person</rdf:li></rdf:Seq></dc:creator>\
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"r\"?>";
    let stream = |body: &str| {
        format!(
            "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{body}\nendstream",
            body.len()
        )
    };
    let bodies: [String; 6] = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        // 14.3.2: the page bears one too, and so does nothing else in this file.
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Metadata 6 0 R >>"
            .to_string(),
        stream(packet),
        "<< /CreationDate (D:20240101000000Z) >>".to_string(),
        stream(packet),
    ];
    fepdf_fixtures::Pdf::new().trailer_entries("/Info 5 0 R").assemble(&bodies)
}

#[test]
fn stripping_reaches_metadata_on_objects_not_only_the_catalogue() {
    let doc = open_fixture(metadata_on_more_than_the_catalogue());
    let mut log = fepdf_model::interpretation::DecisionLog::default();
    let report = strip_metadata_streams(&doc, &mut log);
    assert!(report.entries >= 2, "only {} entries removed", report.entries);

    let arena = doc.arena();
    let key = arena.name("Metadata");
    for dh in arena.all_dict_handles() {
        let Some(dict) = arena.get_dict(dh) else { continue };
        assert!(!dict.contains_key(&key), "a /Metadata entry survived the strip");
    }
    assert!(
        log.entries().iter().any(|d| d.clause == "14.3.2"),
        "the strip was not recorded: {:?}",
        log.entries()
    );
}

/// Nothing to strip is not a repair, and must not be reported as one.
#[test]
fn stripping_a_document_without_metadata_says_nothing() {
    let doc = open_fixture(metadata_on_more_than_the_catalogue());
    let mut log = fepdf_model::interpretation::DecisionLog::default();
    strip_metadata_streams(&doc, &mut log);
    let mut second = fepdf_model::interpretation::DecisionLog::default();
    let report = strip_metadata_streams(&doc, &mut second);
    assert_eq!(report, StripReport::default());
    assert!(second.is_conforming(), "{:?}", second.entries());
}

/// A document whose `/Info` and metadata stream disagree, and whose `/Info` carries
/// entries 14.3.3 deprecates. Built rather than found: no corpus file has both a
/// title in each place *and* a disagreement, which is what has to be exercised.
fn info_and_xmp_disagree() -> Vec<u8> {
    let xmp = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<dc:title>\n   <rdf:Alt>\n      <rdf:li xml:lang=\"x-default\">From the packet</rdf:li>\n   \
</rdf:Alt>\n</dc:title></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"r\"?>";

    let bodies: [String; 5] = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>".to_string(),
        format!(
            "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream",
            xmp.len()
        ),
        "<< /Title (From /Info) /Author (An Author) /Producer (A Producer) \
         /CreationDate (D:20240101000000Z) /ModDate (D:20240101000000Z) >>"
            .to_string(),
    ];

    fepdf_fixtures::Pdf::new().trailer_entries("/Info 5 0 R").assemble(&bodies)
}

fn open_fixture(bytes: Vec<u8>) -> Document {
    fepdf_io::ingest::open(
        bytes::Bytes::from(bytes),
        &fepdf_io::ingest::IngestionOptions::default(),
    )
    .expect("the fixture is a readable document")
}

/// 14.9.2.1: the natural language of the document's text, in the catalogue rather
/// than in the XMP packet — it is a statement about the content, not about the
/// document as a work.
#[test]
fn the_language_is_written_to_the_catalogue() {
    let doc = open_fixture(info_and_xmp_disagree());
    let mut info = doc.metadata();
    info.language = Some("ja-JP".to_string());
    update_document_metadata(&doc, &info, 0).expect("the metadata should update");

    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(*doc.root_handle()) else {
        panic!("the catalogue is not a dictionary");
    };
    let catalog = arena.get_dict(dh).expect("a catalogue");
    assert_eq!(
        catalog.get(&arena.name("Lang")).map(|v| v.resolve(arena)),
        Some(Object::Text("ja-JP".to_string())),
        "/Lang is not in the catalogue"
    );
}

/// A save that does not ask for a language leaves the one already there. `/Lang` is
/// not descriptive metadata, so `--strip` has no business removing it either.
#[test]
fn a_save_without_a_language_does_not_clear_one() {
    let doc = open_fixture(info_and_xmp_disagree());
    let mut info = doc.metadata();
    info.language = Some("cy".to_string());
    update_document_metadata(&doc, &info, 0).expect("a first save");

    update_document_metadata(&doc, &MetadataInfo::default(), 0).expect("a stripping save");

    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(*doc.root_handle()) else {
        panic!("the catalogue is not a dictionary");
    };
    assert_eq!(
        arena.get_dict(dh).expect("a catalogue").get(&arena.name("Lang")).map(|v| v.resolve(arena)),
        Some(Object::Text("cy".to_string())),
        "stripping removed the document's language"
    );
}

/// `dc:rights`, which has no `/Info` entry to live in — 14.3.3 has no key for a
/// copyright notice, and deprecates `/Info` besides.
#[test]
fn the_copyright_notice_reaches_the_xmp_packet() {
    let doc = open_fixture(info_and_xmp_disagree());
    let mut info = doc.metadata();
    info.rights = Some("(c) 2026 nobody".to_string());
    update_document_metadata(&doc, &info, 0).expect("the metadata should update");

    let packet = fepdf_model::metadata::info_xmp::info_to_xmp_derived(
        &build_refined_metadata_map(&info),
        &doc.provenance,
        0,
    );
    assert!(packet.contains("dc:rights"), "no dc:rights element: {packet}");
    assert!(packet.contains("(c) 2026 nobody"), "the notice is not in the packet");

    // Written, it is read back: it was not, so the next save lost it.
    assert_eq!(doc.metadata().rights.as_deref(), Some("(c) 2026 nobody"));

    let fresh = open_fixture(info_and_xmp_disagree());
    let without = fepdf_model::metadata::info_xmp::info_to_xmp_derived(
        &build_refined_metadata_map(&fresh.metadata()),
        &fresh.provenance,
        0,
    );
    assert!(!without.contains("dc:rights"), "dc:rights appears without being asked for");
}

#[test]
fn settling_records_the_disagreement_and_takes_the_packet() {
    let doc = open_fixture(info_and_xmp_disagree());
    let said: Vec<String> = doc.decisions.entries().iter().map(|d| d.found.clone()).collect();
    assert!(
        said.iter().any(|f| f.contains("/Info /Title") && f.contains("From the packet")),
        "the disagreement was not recorded: {said:?}"
    );
    assert_eq!(doc.metadata().title.as_deref(), Some("From the packet"));
}

#[test]
fn settling_moves_the_deprecated_entries_out_of_info() {
    let doc = open_fixture(info_and_xmp_disagree());
    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(doc.info_handle().expect("an /Info"))
    else {
        panic!("/Info is not a dictionary")
    };
    let dict = arena.get_dict(dh).expect("a readable /Info");
    for gone in ["Title", "Author", "Producer"] {
        assert!(!dict.contains_key(&arena.name(gone)), "/{gone} survived in /Info");
    }
    // 14.3.3 still allows these two, so they stay.
    for kept in ["CreationDate", "ModDate"] {
        assert!(dict.contains_key(&arena.name(kept)), "/{kept} was removed from /Info");
    }
    // What left /Info is reachable, which is the point of moving it rather than
    // dropping it: /Author has nowhere else to live in this file.
    assert_eq!(doc.metadata().author.as_deref(), Some("An Author"));
}

/// With settling off the document keeps both states and says nothing, which is what
/// every reading did before ADR-0013.
#[test]
fn settling_can_be_turned_off() {
    let options =
        fepdf_io::ingest::IngestionOptions { sublime_metadata: false, ..Default::default() };
    let doc = fepdf_io::ingest::open(bytes::Bytes::from(info_and_xmp_disagree()), &options)
        .expect("the fixture is a readable document");
    assert!(doc.decisions.is_conforming(), "{:?}", doc.decisions.entries());
    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(doc.info_handle().expect("an /Info"))
    else {
        panic!("/Info is not a dictionary")
    };
    assert!(arena.get_dict(dh).expect("a readable /Info").contains_key(&arena.name("Title")));
}
