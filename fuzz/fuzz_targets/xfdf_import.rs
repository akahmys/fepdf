//! An XFDF file (ISO 19444-1) imported into a document (ROADMAP AE-6).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(mut doc) = fepdf::PdfDocument::create_empty() else { return };
    let _ = doc.apply(fepdf::Operation::ImportXfdf { xfdf: data.to_vec() });
});
