//! ICC profiles on arbitrary bytes (mainsheet-color): parsed, and when one is of the
//! matrix-and-curve kind, every grey level and the RGB cube's corners converted. Never a panic.
//! The harness is `mainsheet_color::exercise_icc`, which also replays the committed seeds.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = mainsheet_color::exercise_icc(data) {
        panic!("{e}");
    }
});
