//! Moved from `fepdf-model`'s `catalog` (`mod tests`) in AF-5: it reads a file, which the
//! model can no longer do on its own.

/// A file whose catalogue names an object that refers to itself is described, not
/// crashed on.
///
/// **This is the defect it was written for.** `describe` followed references by
/// recursion with no bound, and the four objects below aborted the process:
/// `fatal runtime error: stack overflow`. Verified by putting the recursion back —
/// and the failure is worth knowing: a stack overflow *aborts the test binary*, so
/// the defect does not show up as a red test but as a suite that stops. A bound is
/// the only thing that turns it into an assertion at all.
///
/// The whole phrase is asserted rather than a substring, because "it returned" is
/// also what an empty string would do, and because the phrase staying short is half
/// of what the visited set buys over a depth limit.
#[test]
fn a_catalogue_entry_that_refers_to_itself_is_described_not_followed_forever() {
    let report =
        fepdf_io::reader::survey_catalog(&self_referencing_file()).expect("the file reads");
    let loop_entry =
        report.entries.iter().find(|e| e.key == "Loop").expect("/Loop is in the catalogue");

    assert_eq!(
        loop_entry.value, "4 0 R -> 4 0 R -> (already in this chain)",
        "the phrase must say why it stopped, and stay one phrase"
    );
}

/// A chain of two references — which no file in either corpus carries, and which
/// 7.3.10 permits — is followed to its end rather than cut short.
///
/// The bound exists to stop a loop, not to refuse a conforming file, and a bound
/// taken from the corpus would have been 1.
#[test]
fn a_conforming_chain_of_references_is_followed_to_its_end() {
    let report = fepdf_io::reader::survey_catalog(&chained_file()).expect("the file reads");
    let chain =
        report.entries.iter().find(|e| e.key == "Chain").expect("/Chain is in the catalogue");

    assert_eq!(chain.value.matches("->").count(), 2, "both hops are shown: {}", chain.value);
    assert!(
        chain.value.ends_with("/Done"),
        "the end of the chain is what it names: {}",
        chain.value
    );
}

/// Object 4 holds `4 0 R`, so following `/Loop` never reaches a value.
fn self_referencing_file() -> Vec<u8> {
    fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /Loop 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "4 0 R",
    ])
}

/// `/Chain` is `4 0 R`, object 4 is `5 0 R`, object 5 is the name it ends at.
fn chained_file() -> Vec<u8> {
    fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /Chain 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "5 0 R",
        "/Done",
    ])
}
