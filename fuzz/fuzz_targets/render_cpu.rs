//! A document's first page drawn by Vello's CPU rasteriser (ROADMAP AE-6b).
//!
//! `open_draw_save` draws into a counting backend, so it never reaches Vello, and a page
//! that made Vello's CPU path panic went unfound until an old finding was replayed. This
//! draws through it, at a quarter of the page's size to keep each run short.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(doc) = fepdf::PdfDocument::open(data.to_vec().into()) else { return };
    let Ok(page) = doc.get_page_box(0) else { return };
    let keep = (page.x1.min(page.x2), page.y1.min(page.y2), page.x1.max(page.x2), page.y1.max(page.y2));
    let _ = doc.render_region_with(0, keep, 0.25, fepdf::Rasteriser::Cpu);
});
