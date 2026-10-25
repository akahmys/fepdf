//! An FDF file imported into a document (12.7.8; ROADMAP AE-6): its annotations and form
//! values, read from bytes the caller hands over.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(mut doc) = fepdf::PdfDocument::create_empty() else { return };
    let _ = doc.apply(fepdf::Operation::ImportFdf { fdf: data.to_vec() });
});
