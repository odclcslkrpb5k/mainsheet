//! The `pdf` target's whole walk under a tiny work allowance, to hunt for work the meter misses.
//!
//! With a 64 KiB floor and 64 units per byte, a 64 KiB input may spend at most about 4 M units of
//! charged work, a few milliseconds. Run with a short timeout (tools/soak gives it 2 s), an input
//! that still runs long is doing work the meter never charged: a scan, copy or walk that is not
//! linear in the bytes it pays for. libFuzzer saves it as a timeout artifact.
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
        work_floor: 1 << 16,
        work_per_byte: 64,
    };
    let Ok(doc) = Document::open(data, limits) else { return };
    let _pages = doc.pages();
    for r in doc.object_refs() {
        if let Ok(Object::Stream(s)) = doc.get(r) {
            assert!(doc.stream_data(&s).data.len() <= limits.max_stream_bytes);
        }
    }
    // A second pass over the same objects: anything cached must stay cheap, anything re-read
    // must still be paid for.
    for r in doc.object_refs() {
        let _again = doc.get(r);
    }
});
