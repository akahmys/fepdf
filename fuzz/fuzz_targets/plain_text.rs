//! Plain text set as pages (ROADMAP AA-6; AE-6): line breaking, paragraphs and page breaks
//! over whatever text arrives.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let _ = fepdf::PdfDocument::from_text(&text, fepdf::TextSetting::default());
});
