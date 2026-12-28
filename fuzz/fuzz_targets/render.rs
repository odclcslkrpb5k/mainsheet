//! The outline, the layers, and every page's text and links read, and every page rendered under a small budget: the interpreter and the raster core on any bytes.
//!
//! The budget is the renderer's only defence against time, so it is set small (about 4 M units,
//! tens of milliseconds) and the soak gives this target a 2 s timeout: an input that still runs
//! long is doing work the budget never charged, and libFuzzer saves it as a timeout artifact.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_pdf_interp::{
    Links, Options, Switched, Viewport, layers, outline, page_text, render_page, render_switched,
};
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_text::Unit;

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_depth: 32,
        max_container_len: 4096,
        max_objects: 4096,
        max_xref_sections: 32,
        max_pages: 64,
        max_stream_bytes: 1 << 20,
        max_total_decoded: 1 << 22,
        work_floor: 1 << 18,
        work_per_byte: 64,
    };
    let Ok(doc) = Document::open(data, limits) else { return };
    let Ok(pages) = doc.pages() else { return };
    let options = Options {
        dpi: 36.0,
        budget: 1 << 22,
        budget_per_pixel: 16,
        codec_budget: 1 << 22,
        content_work: 1 << 20,
        max_pixels: 1 << 20,
        viewport: None,
    };
    let _entries = outline(&doc, &pages);
    // The file's last bytes choose a viewport for every other page, as a zoomed viewer asks.
    let tail = |i: usize| u32::from(data.get(data.len().wrapping_sub(i)).copied().unwrap_or(0));
    let zoomed =
        Viewport { x: tail(1) * 7, y: tail(2) * 7, width: tail(3) + 1, height: tail(4) + 1 };
    for (i, page) in pages.iter().take(4).enumerate() {
        let text = page_text(&doc, page);
        let corner = (f64::from(tail(1)), f64::from(tail(2)));
        let part = text.between(corner, (f64::from(tail(3)), f64::from(tail(4))), Unit::Words);
        let _boxes = text.bounds(part.clone());
        // What is selected is found again, unless it is nothing but blanks.
        let words = text.text(part);
        if !words.trim().is_empty() && words.len() < 256 {
            assert!(!text.find(&words).is_empty(), "{words:?}");
        }
        let links = Links::of(&doc, page);
        let _place = links.at(f64::from(tail(1)), f64::from(tail(2)));
        // Where the first few lead: an answer is asked for one link at a time.
        for index in 0..4 {
            let _target = links.target(&doc, &pages, index);
        }
        let options = Options { viewport: (i % 2 == 1).then_some(zoomed), ..options };
        if let Ok(rendered) = render_page(&doc, page, &options) {
            assert!(
                u64::from(rendered.pixmap.width()) * u64::from(rendered.pixmap.height()) <= 1 << 20
            );
        }
    }
    // The first few layers switched, one after another; what is switched stays so, unless it is locked.
    let mut switched = Switched::default();
    let few = layers(&doc, &switched);
    for layer in few.iter().take(4).filter_map(|listed| listed.layer) {
        switched.switch(&doc, layer, !layer.shown);
    }
    if let Some(page) = pages.first().filter(|_| few.iter().any(|listed| listed.layer.is_some())) {
        let _rendered = render_switched(&doc, page, &options, &switched);
    }
});
