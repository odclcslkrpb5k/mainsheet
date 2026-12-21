//! PDF functions on arbitrary bytes (mainsheet-color): a type 4 program, or a sampled function's
//! header and samples, evaluated over a grid of inputs. Never a panic; every output that is a
//! number lies in the declared range; an evaluation's cost is bounded by the input's size. The
//! harness is `mainsheet_color::exercise`, which also replays the committed seeds as a test.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = mainsheet_color::exercise(data) {
        panic!("{e}");
    }
});
