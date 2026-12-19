//! Opens arbitrary bytes as a PDF and walks everything: the page tree, every object, every
//! stream's data, under tight limits. Never a panic, never past the limits.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_pdf_syntax::{Document, Limits, Object};

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_depth: 32,
        max_container_len: 4096,
        max_objects: 4096,
        max_xref_sections: 32,
        max_pages: 4096,
        max_stream_bytes: 1 << 20,
        max_total_decoded: 1 << 22,
        work_floor: 1 << 24,
        work_per_byte: 64,
    };
    let Ok(doc) = Document::open(data, limits) else { return };
    if let Ok(pages) = doc.pages() {
        assert!(pages.len() <= limits.max_pages);
    }
    for r in doc.object_refs() {
        if let Ok(Object::Stream(s)) = doc.get(r) {
            assert!(doc.stream_data(&s).data.len() <= limits.max_stream_bytes);
        }
    }
});
