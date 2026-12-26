//! Brotli of any bytes. Never a panic, never past the limit or the allowance; and what a smaller limit gives is the
//! beginning of what a larger one does.
//!
//! Allowed about 8 M units of work, some milliseconds: an input that runs long is doing work the meter never
//! charged. The committed seeds are replayed by crates/brotli/tests/brotli.rs.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_brotli::{Error, decode_metered};

fuzz_target!(|data: &[u8]| {
    let (limit, max) = (1 << 20, 1 << 23);
    let mut work = 0;
    let whole = decode_metered(data, limit, max, &mut work);
    assert!(whole.data.len() <= limit && work <= max);
    let less = whole.data.len() / 2;
    let part = decode_metered(data, less, max, &mut 0);
    assert_eq!(part.data, whole.data[..less]);
    // Unless what is read after the last byte written goes wrong first.
    if less < whole.data.len() {
        assert_eq!(part.problem, Some(Error::OutputLimit { limit: less }));
    }
});
