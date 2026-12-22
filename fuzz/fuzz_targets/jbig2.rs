//! JBIG2 of any segments: the image's size in the first two bytes, how many bytes are shared
//! segments in the next two, then those and the page's.
//!
//! Allowed about 8 M units of work, tens of milliseconds: an input that runs long is doing work
//! the meter never charged. The committed seeds are replayed by crates/jbig2/tests/suite.rs.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_jbig2::{Limits, decode_metered};

fuzz_target!(|data: &[u8]| {
    let [w, h, g0, g1, rest @ ..] = data else { return };
    let shared = usize::from(u16::from_be_bytes([*g0, *g1])).min(rest.len());
    let (globals, page) = rest.split_at(shared);
    let limits = Limits { max_pixels: 1 << 20, max_bytes: 1 << 24, max_work: 1 << 23 };
    let (width, height) = (u32::from(*w), u32::from(*h));
    if let Ok(image) = decode_metered(globals, page, width, height, limits, &mut 0) {
        assert_eq!(image.data.len(), image.stride * usize::from(*h));
        // The bits past a row's width stay white.
        if width % 8 != 0 {
            let past = 0xFFu8 >> (width % 8);
            assert!(image.data.chunks(image.stride).all(|row| row[image.stride - 1] & past == 0));
        }
    }
});
