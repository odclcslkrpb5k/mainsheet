//! The viewer–helper frames on arbitrary bytes: decoding never panics, and a frame that decodes
//! is exactly the encoding of what it decoded to.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_ipc::{FRAME, Frame, Reply, Request};

fuzz_target!(|data: &[u8]| {
    for chunk in data.chunks_exact(FRAME) {
        let Ok(f) = Frame::try_from(chunk) else { return };
        if let Ok(r) = Reply::decode(&f) {
            assert_eq!(r.encode(), f);
        }
        if let Ok(r) = Request::decode(&f) {
            assert_eq!(r.encode(), f);
        }
    }
});
