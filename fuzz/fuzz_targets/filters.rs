//! Every filter and predictor on arbitrary input: the first byte chooses the filter and its
//! parameters, the rest is data. Never a panic, never past the limit.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_filters::{Fax, Filter, Params, Predictor, decode_metered};

fuzz_target!(|data: &[u8]| {
    let Some((&choice, rest)) = data.split_first() else { return };
    // The top five bits set: fax data, its parameters in the next three bytes.
    if choice >= 0xF8
        && let [flags, columns, rows, rest @ ..] = rest
    {
        let fax = Fax {
            k: i64::from(flags % 3) - 1,
            columns: i64::from(*columns) * i64::from(1 + (flags >> 4) * 16),
            rows: i64::from(*rows),
            byte_align: flags & 4 != 0,
            black_is_1: flags & 8 != 0,
        };
        let params = Params { fax, ..Params::default() };
        // Rows can be a bit each: the work allowed, not the input, bounds them.
        let (limit, mut work) = (1 << 18, 0);
        let out = decode_metered(Filter::CcittFax, &params, rest, limit, 1 << 22, &mut work);
        assert!(out.data.len() <= limit);
        return;
    }
    // The top four bits set, and not the fifth: Brotli, whose own fuzzer is in paranoid-codecs.
    if (0xF0..0xF8).contains(&choice) {
        let (limit, mut work) = (1 << 18, 0);
        let out =
            decode_metered(Filter::Brotli, &Params::default(), rest, limit, 1 << 22, &mut work);
        assert!(out.data.len() <= limit);
        return;
    }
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
    let params = Params { predictor, early_change: choice & 0x80 == 0, ..Params::default() };
    let limit = 1 << 18;
    let out = decode_metered(filter, &params, rest, limit, u64::MAX, &mut 0);
    assert!(out.data.len() <= limit.max(rest.len()));
});
