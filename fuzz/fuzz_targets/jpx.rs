//! JPEG 2000 of any file: how often to halve it in the first byte, then the file.
//!
//! Allowed about 8 M units of work, tens of milliseconds: an input that runs long is doing work
//! the meter never charged. The committed seeds are replayed by crates/jpx/tests/suite.rs.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_jpx::{Limits, decode_metered, probe};

fuzz_target!(|data: &[u8]| {
    let [reduce, file @ ..] = data else { return };
    let info = probe(file);
    let limits = Limits { max_samples: 1 << 20, max_bytes: 1 << 24, max_work: 1 << 23 };
    if let Ok(image) = decode_metered(file, reduce % 6, limits, &mut 0) {
        // What decodes can be probed, and is what the probe said.
        assert_eq!(info.map(|i| i.components), Ok(image.components.len()));
        for c in &image.components {
            assert_eq!(c.samples.len() as u64, u64::from(c.width) * u64::from(c.height));
            assert!(c.samples.iter().all(|&s| u32::from(s) < 1 << c.precision));
        }
    }
});
