//! XFDF annotations and form values, exported and imported (ISO 19444-1:2019, AA-4c).
//!
//! **The syntax is `fepdf-io`'s** (`fepdf_io::xfdf`). What is here is what touches a
//! document: the export writes the annotations the FDF export chooses, and the import
//! puts a file's annotations on through the import FDF uses, so `/NM` matches the same
//! way ([ADR-0117]) and an annotation that arrives without an appearance is drawn from its
//! entries ([ADR-0119]).
//!
//! [ADR-0117]: ../../../docs/adr/0117-an-fdf-import-replaces-an-annotation-of-the-same-name.md
//! [ADR-0119]: ../../../docs/adr/0119-an-annotation-without-an-appearance-is-given-one-from-its-own-entries.md

use fepdf_model::{Document, PdfResult};

/// Every markup annotation of `doc` as an XFDF file: the ones `fdf::export` writes, each
/// named, with its replies and states.
///
/// # Errors
/// When a page will not read, or a stream an annotation carries will not decode.
pub fn export(doc: &Document) -> PdfResult<String> {
    fepdf_io::xfdf::write_annotations(doc, &crate::fdf::exportable(doc)?)
}

/// Puts the annotations of the XFDF file `xml` onto `doc`, as the FDF import does.
///
/// One whose `name` matches an annotation on its page replaces it in place, any other is
/// added, and each is drawn from its entries where it has no appearance.
///
/// **Read whole before anything changes** (ADR-0110): a file that is not XFDF changes
/// nothing.
///
/// # Errors
/// When the file is not UTF-8, not XML, or has no `xfdf` element; or a page will not read.
pub fn apply_import(doc: &Document, xml: &[u8]) -> PdfResult<()> {
    let file = fepdf_io::xfdf::read(xml)?;
    for finding in file.findings {
        doc.record(finding);
    }
    crate::fdf::import_annotations(doc, &file.arena, &file.annots)?;
    crate::form_data::put(doc, &file.fields, "ISO 19444-1 6.3")
}

/// The document's form values as an XFDF file. A line break in a value is written as one
/// line feed (6.3.3); a signature's value is not exported.
///
/// # Errors
/// Never, as yet; the signature matches `export`'s.
pub fn export_form(doc: &Document) -> PdfResult<String> {
    let roots = fepdf_io::form_data::tree(crate::form_data::values(doc));
    Ok(fepdf_io::xfdf::write_fields(&roots))
}
