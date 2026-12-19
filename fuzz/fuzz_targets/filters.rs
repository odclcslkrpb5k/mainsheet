//! Every filter and predictor on arbitrary input: the first byte chooses the filter and its
//! parameters, the rest is data. Never a panic, never past the limit.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_filters::{Filter, Params, Predictor, decode};

fuzz_target!(|data: &[u8]| {
    let Some((&choice, rest)) = data.split_first() else { return };
    let filter = match choice % 5 {
        0 => Filter::Flate,
        1 => Filter::Lzw,
        2 => Filter::Ascii85,
        3 => Filter::AsciiHex,
        _ => Filter::RunLength,
    };
    let predictor = match (choice >> 3) % 4 {
        0 => None,
        1 => Predictor::from_params(12, 1, 8, 5).ok().flatten(),
        2 => Predictor::from_params(15, 3, 8, 7).ok().flatten(),
        _ => Predictor::from_params(2, 2, 4, 9).ok().flatten(),
    };
    let params = Params { predictor, early_change: choice & 0x80 == 0 };
    let limit = 1 << 18;
    let out = decode(filter, &params, rest, limit);
    assert!(out.data.len() <= limit.max(rest.len()));
});
