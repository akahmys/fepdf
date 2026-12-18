//! 7.7.3.2 requires a page tree. A file that presents a graph is reported as one.

use fepdf_io::ingest::IngestionOptions;
use fepdf_model::document::*;

fn assemble(objects: &[&str]) -> bytes::Bytes {
    let out = fepdf_fixtures::assemble(objects);
    bytes::Bytes::from(out)
}

fn open(objects: &[&str]) -> Document {
    fepdf_io::ingest::open(assemble(objects), &IngestionOptions::default())
        .expect("the fixture reads")
}

/// A `/Kids` that names an ancestor yields the pages that are there, and says so.
///
/// **This is the defect it was written for.** The walk had a depth limit and no
/// memory, so it followed the loop until the limit: one page pushed every two levels
/// until depth 32 gave **sixteen**. The document then *was* sixteen pages — written
/// back out as `/Kids [6 0 R x16]` — and `DECISIONS TAKEN READING` said "none".
///
/// Verified by removing the visited set: the count returns to 16 and the violation
/// disappears. A depth limit cannot catch this; only remembering can.
#[test]
fn a_kids_that_names_an_ancestor_counts_its_page_once() {
    let doc = open(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [2 0 R] /Count 1 >>",
    ]);

    assert_eq!(doc.find_all_pages().len(), 1, "the file has one page object");

    let decisions = doc.decisions.entries();
    let found = decisions
        .iter()
        .find(|d| d.clause == "7.7.3.2")
        .expect("a page tree that is not a tree is a departure from 7.7.3.2 and must be recorded");
    assert_eq!(found.severity, fepdf_model::interpretation::Severity::Violation);
    assert!(found.found.contains("a second time"), "{}", found.found);
}

/// A nested page tree that is a tree still yields every page.
///
/// Without this, a `seen` that pruned too eagerly — or one keyed on the wrong thing —
/// passes the test above by finding nothing at all.
#[test]
fn a_nested_tree_still_yields_every_page() {
    let doc = open(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 3 >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R 6 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] >>",
    ]);

    assert_eq!(doc.find_all_pages().len(), 3, "two levels, three leaves");
    assert!(
        doc.decisions.entries().iter().all(|d| d.clause != "7.7.3.2"),
        "a conforming tree records nothing"
    );
}

/// One page named twice under one parent is counted once, and reported.
///
/// The looping case above needs two levels to close; this is the one-level form of
/// the same non-conformance, and it is the shape a producer actually emits.
#[test]
fn a_page_named_twice_is_counted_once() {
    let doc = open(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
    ]);

    assert_eq!(doc.find_all_pages().len(), 1, "one page object, named twice");
    assert!(
        doc.decisions.entries().iter().any(|d| d.clause == "7.7.3.2"),
        "naming the same page twice is a departure and is recorded"
    );
}
