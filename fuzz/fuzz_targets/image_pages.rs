//! A picture made into a page (ROADMAP AE-5's JPEG, PNG and TIFF readers; AE-6).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = fepdf::PdfDocument::from_images(vec![data.to_vec()], None);
});
