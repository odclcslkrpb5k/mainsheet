//! The stream filters: known vectors, round trips through encoders written here, and arbitrary
//! input (never a panic, never past the limit).

use mainsheet_filters::{Decoded, Error, Fax, Filter, Params, Predictor, decode, decode_metered};
use proptest::prelude::*;

// An output limit (16 MiB) no test input comes near: the tests here are not about limits.
const BIG: usize = 1 << 24;

fn run(filter: Filter, input: &[u8]) -> Decoded {
    decode(filter, &Params::default(), input, BIG)
}

#[test]
fn names_map_to_filters_long_and_short() {
    assert_eq!(Filter::from_name(b"FlateDecode"), Filter::Flate);
    assert_eq!(Filter::from_name(b"BrotliDecode"), Filter::Brotli);
    assert_eq!(Filter::from_name(b"AHx"), Filter::AsciiHex);
    assert_eq!(Filter::from_name(b"A85"), Filter::Ascii85);
    assert_eq!(Filter::from_name(b"LZW"), Filter::Lzw);
    assert_eq!(Filter::from_name(b"RL"), Filter::RunLength);
    assert_eq!(Filter::from_name(b"DCTDecode"), Filter::Other);
    assert_eq!(run(Filter::Other, b"x").problem, Some(Error::Unsupported));
}

#[test]
fn ascii_hex_decodes_with_whitespace_and_an_odd_tail() {
    let out = run(Filter::AsciiHex, b"48 65\n6c6C 6f7>");
    assert_eq!(out.data, b"Hello\x70");
    assert_eq!(out.problem, None);
    assert_eq!(run(Filter::AsciiHex, b"4g>").problem, Some(Error::BadInput { at: 1 }));
    assert_eq!(run(Filter::AsciiHex, b"4142").problem, Some(Error::MissingEnd));
    assert_eq!(run(Filter::AsciiHex, b"4142").data, b"AB");
}

#[test]
fn ascii_85_decodes_the_classic_vector() {
    // "Man is distinguished" from the Wikipedia example, with the <~ ~> wrapper.
    let out = run(Filter::Ascii85, b"<~9jqo^BlbD-BleB1DJ+*+F(f,q~>");
    assert_eq!(out.data, b"Man is distinguished");
    assert_eq!(out.problem, None);
    assert_eq!(run(Filter::Ascii85, b"z~>").data, [0, 0, 0, 0]);
    assert_eq!(run(Filter::Ascii85, b"9jqo^~>").data, b"Man ");
    assert_eq!(run(Filter::Ascii85, b"9jqo~>").data, b"Man");
    assert!(matches!(run(Filter::Ascii85, b"s8W-\"~>").problem, Some(Error::BadInput { .. })));
    assert!(matches!(run(Filter::Ascii85, b"9~>").problem, Some(Error::BadInput { .. })));
}

#[test]
fn run_length_copies_repeats_and_ends() {
    let out = run(Filter::RunLength, &[2, b'a', b'b', b'c', 254, b'z', 128, b'x']);
    assert_eq!(out.data, b"abczzz");
    assert_eq!(out.problem, None);
    assert_eq!(run(Filter::RunLength, &[5, b'a']).problem, Some(Error::MissingEnd));
    assert_eq!(run(Filter::RunLength, &[5, b'a']).data, b"a");
}

#[test]
fn lzw_decodes_the_specification_example() {
    // ISO 32000-2 §7.4.4.2, Example 2: 45 45 45 45 45 65 45 45 45 66 encodes to these bytes.
    let out = run(Filter::Lzw, &[0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01]);
    assert_eq!(out.data, [0x2d, 0x2d, 0x2d, 0x2d, 0x2d, 0x41, 0x2d, 0x2d, 0x2d, 0x42]);
    assert_eq!(out.problem, None);
}

#[test]
fn png_up_rows_and_predictor_parameters() {
    // Two rows of 3 columns, one byte each, filter 2 (Up).
    let p = Predictor::from_params(12, 1, 8, 3).unwrap().unwrap();
    let out = p.undo(&[2, 1, 2, 3, 2, 1, 1, 1]);
    assert_eq!(out.data, [1, 2, 3, 2, 3, 4]);
    assert_eq!(out.problem, None);
    assert_eq!(Predictor::from_params(1, 1, 8, 1), Ok(None));
    assert_eq!(Predictor::from_params(3, 1, 8, 1), Err(Error::BadPredictor));
    assert_eq!(Predictor::from_params(12, 1, 3, 1), Err(Error::BadPredictor));
    assert_eq!(Predictor::from_params(12, 1, 8, 0), Err(Error::BadPredictor));
    assert_eq!(p.undo(&[9, 1, 2, 3]).problem, Some(Error::BadRowFilter { row: 0 }));
}

#[test]
fn flate_with_a_png_predictor_as_an_xref_stream_uses_it() {
    let rows: Vec<u8> = [[2u8, 1, 0, 16], [2, 0, 0, 5]].concat();
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6);
    let params =
        Params { predictor: Predictor::from_params(12, 1, 8, 3).unwrap(), ..Params::default() };
    let out = decode(Filter::Flate, &params, &packed, BIG);
    assert_eq!(out.data, [1, 0, 16, 1, 0, 21]);
    assert_eq!(out.problem, None);
}

#[test]
fn brotli_with_a_predictor_and_an_allowance() {
    // Two rows of three bytes, each after its tag, stored: a window of 64 KiB (one bit), eight bytes in a block of
    // them (that it is not the last, 0; four nibbles, 00; eight less one; stored, 1), and the end (11).
    let header: u32 = 7 << 4 | 1 << 20;
    let mut packed = header.to_le_bytes()[..3].to_vec();
    packed.extend_from_slice(&[0, 1, 2, 3, 2, 1, 1, 1, 0b11]);
    let predictor = Predictor::from_params(15, 1, 8, 3).unwrap();
    let params = Params { predictor, ..Params::default() };
    let whole = Decoded { data: vec![1, 2, 3, 2, 3, 4], problem: None };
    assert_eq!(decode(Filter::Brotli, &params, &packed, BIG), whole);
    let mut work = 0;
    let out = decode_metered(Filter::Brotli, &params, &packed, BIG, 0, &mut work);
    assert_eq!(out.problem, Some(Error::Brotli(paranoid_brotli::Error::WorkLimit)));
    assert_eq!(work, 0);
}

#[test]
fn tiff_predictor_two_at_every_depth() {
    let p8 = Predictor::from_params(2, 3, 8, 2).unwrap().unwrap();
    assert_eq!(p8.undo(&[10, 20, 30, 1, 2, 3]).data, [10, 20, 30, 11, 22, 33]);
    let p16 = Predictor::from_params(2, 1, 16, 2).unwrap().unwrap();
    assert_eq!(p16.undo(&[0x01, 0x00, 0x00, 0x05]).data, [0x01, 0x00, 0x01, 0x05]);
    let p4 = Predictor::from_params(2, 1, 4, 4).unwrap().unwrap();
    // Samples 1, 1, 1, 1 as differences: 1, 2, 3, 4.
    assert_eq!(p4.undo(&[0x11, 0x11]).data, [0x12, 0x34]);
}

/// Encoders for the round trips, in a test module so the test-only lint allowances apply.
#[cfg(test)]
mod encoders {

    pub(crate) fn hex_encode(data: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = data.iter().flat_map(|b| format!("{b:02x}").into_bytes()).collect();
        out.push(b'>');
        out
    }

    pub(crate) fn a85_encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in data.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            let mut v = u32::from_be_bytes(word);
            if chunk.len() == 4 && v == 0 {
                out.push(b'z');
                continue;
            }
            let mut digits = [0u8; 5];
            for d in digits.iter_mut().rev() {
                *d = u8::try_from(v % 85).unwrap() + b'!';
                v /= 85;
            }
            out.extend_from_slice(&digits[..=chunk.len()]);
        }
        out.extend_from_slice(b"~>");
        out
    }

    pub(crate) fn rl_encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in data.chunks(128) {
            out.push(u8::try_from(chunk.len() - 1).unwrap());
            out.extend_from_slice(chunk);
        }
        out.push(128);
        out
    }

    pub(crate) fn lzw_encode(data: &[u8], early: bool) -> Vec<u8> {
        use std::collections::BTreeMap;
        let mut table: BTreeMap<Vec<u8>, u16> =
            (0..=255u8).map(|b| (vec![b], u16::from(b))).collect();
        let mut next = 258u16;
        let mut width = 9u32;
        let (mut bits, mut nbits, mut out) = (0u64, 0u32, Vec::new());
        let mut emit = |code: u16, width: u32, out: &mut Vec<u8>| {
            bits = (bits << width) | u64::from(code);
            nbits += width;
            while nbits >= 8 {
                nbits -= 8;
                out.push(u8::try_from((bits >> nbits) & 0xff).unwrap());
            }
        };
        emit(256, width, &mut out);
        let mut current: Vec<u8> = Vec::new();
        for &b in data {
            let mut candidate = current.clone();
            candidate.push(b);
            if table.contains_key(&candidate) {
                current = candidate;
                continue;
            }
            emit(table[&current], width, &mut out);
            if next < 4096 {
                table.insert(candidate, next);
                next += 1;
                // The encoder's table runs one entry ahead of the decoder's, so it widens one step
                // later: when the decoder's next code (one less than ours) reaches the threshold.
                if u32::from(next - 1 + u16::from(early)) >= (1 << width) && width < 12 {
                    width += 1;
                }
            }
            current = vec![b];
        }
        if !current.is_empty() {
            emit(table[&current], width, &mut out);
            // Reading this last code, the decoder catches up to our table and may widen for EOD.
            if u32::from(next + u16::from(early)) >= (1 << width) && width < 12 {
                width += 1;
            }
        }
        emit(257, width, &mut out);
        emit(0, 7, &mut out);
        out
    }

    /// LZW as real encoders write it: the table is cleared (code 256) whenever it fills.
    pub(crate) fn lzw_encode_resetting(data: &[u8], early: bool) -> Vec<u8> {
        use std::collections::BTreeMap;
        let fresh =
            || -> BTreeMap<Vec<u8>, u16> { (0..=255u8).map(|b| (vec![b], u16::from(b))).collect() };
        let mut table = fresh();
        let mut next = 258u16;
        let mut width = 9u32;
        let (mut bits, mut nbits, mut out) = (0u64, 0u32, Vec::new());
        let mut emit = |code: u16, width: u32, out: &mut Vec<u8>| {
            bits = (bits << width) | u64::from(code);
            nbits += width;
            while nbits >= 8 {
                nbits -= 8;
                out.push(u8::try_from((bits >> nbits) & 0xff).unwrap());
            }
        };
        emit(256, width, &mut out);
        let mut current: Vec<u8> = Vec::new();
        for &b in data {
            let mut candidate = current.clone();
            candidate.push(b);
            if table.contains_key(&candidate) {
                current = candidate;
                continue;
            }
            emit(table[&current], width, &mut out);
            table.insert(candidate, next);
            next += 1;
            if u32::from(next - 1 + u16::from(early)) >= (1 << width) && width < 12 {
                width += 1;
            }
            if next >= 4094 {
                emit(256, width, &mut out);
                table = fresh();
                next = 258;
                width = 9;
            }
            current = vec![b];
        }
        if !current.is_empty() {
            emit(table[&current], width, &mut out);
            if u32::from(next + u16::from(early)) >= (1 << width) && width < 12 {
                width += 1;
            }
        }
        emit(257, width, &mut out);
        emit(0, 7, &mut out);
        out
    }

    pub(crate) fn png_encode(data: &[u8], columns: usize, kind: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut previous = vec![0u8; columns];
        for row in data.chunks(columns) {
            out.push(kind);
            for (i, &x) in row.iter().enumerate() {
                let a = if i > 0 { row[i - 1] } else { 0 };
                let b = previous[i];
                let c = if i > 0 { previous[i - 1] } else { 0 };
                let predicted = match kind {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => u8::try_from(u16::midpoint(u16::from(a), u16::from(b))).unwrap(),
                    _ => {
                        let p = i16::from(a) + i16::from(b) - i16::from(c);
                        let (pa, pb, pc) = (
                            (p - i16::from(a)).abs(),
                            (p - i16::from(b)).abs(),
                            (p - i16::from(c)).abs(),
                        );
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        }
                    }
                };
                out.push(x.wrapping_sub(predicted));
            }
            previous[..row.len()].copy_from_slice(row);
        }
        out
    }
}

use encoders::{a85_encode, hex_encode, lzw_encode, png_encode, rl_encode};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn round_trips(data in proptest::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(run(Filter::AsciiHex, &hex_encode(&data)), Decoded { data: data.clone(), problem: None });
        prop_assert_eq!(run(Filter::Ascii85, &a85_encode(&data)), Decoded { data: data.clone(), problem: None });
        prop_assert_eq!(run(Filter::RunLength, &rl_encode(&data)), Decoded { data: data.clone(), problem: None });
        for early in [true, false] {
            let params = Params { early_change: early, ..Params::default() };
            prop_assert_eq!(decode(Filter::Lzw, &params, &lzw_encode(&data, early), BIG), Decoded { data: data.clone(), problem: None });
        }
    }

    #[test]
    fn png_rows_round_trip(rows in proptest::collection::vec(any::<u8>(), 0..400), columns in 1usize..20, kind in 0u8..5) {
        let whole = rows.len() / columns * columns;
        let data = &rows[..whole];
        let p = Predictor::from_params(15, 1, 8, i64::try_from(columns).unwrap()).unwrap().unwrap();
        prop_assert_eq!(p.undo(&png_encode(data, columns, kind)), Decoded { data: data.to_vec(), problem: None });
    }

    #[test]
    fn arbitrary_input_is_safe(input in proptest::collection::vec(any::<u8>(), 0..600), limit in 0usize..2000) {
        for filter in [Filter::Flate, Filter::Brotli, Filter::Lzw, Filter::Ascii85, Filter::AsciiHex, Filter::RunLength, Filter::CcittFax] {
            for early_change in [true, false] {
                let params = Params { early_change, ..Params::default() };
                prop_assert!(decode(filter, &params, &input, limit).data.len() <= limit);
            }
        }
        let p = Predictor::from_params(12, 3, 8, 7).unwrap().unwrap();
        prop_assert!(p.undo(&input).data.len() <= input.len());
        let t = Predictor::from_params(2, 2, 4, 5).unwrap().unwrap();
        prop_assert_eq!(t.undo(&input).data.len(), input.len());
    }
}

/// Replays the committed fuzz seeds (fuzz/seeds/filters) as the fuzz target reads them: the
/// first byte chooses the filter. Each seed decodes cleanly.
#[test]
fn every_fuzz_seed_decodes_cleanly() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/filters");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        let (&choice, rest) = data.split_first().unwrap();
        count += 1;
        if choice >= 0xF8 {
            let [flags, columns, rows, rest @ ..] = rest else { panic!("{}", path.display()) };
            let fax = Fax {
                k: i64::from(flags % 3) - 1,
                columns: i64::from(*columns) * i64::from(1 + (flags >> 4) * 16),
                rows: i64::from(*rows),
                byte_align: flags & 4 != 0,
                black_is_1: flags & 8 != 0,
            };
            let params = Params { fax, ..Params::default() };
            let out = decode(Filter::CcittFax, &params, rest, BIG);
            assert_eq!(out.problem, None, "{}", path.display());
            continue;
        }
        if choice >= 0xF0 {
            let out = decode(Filter::Brotli, &Params::default(), rest, BIG);
            assert_eq!(out.problem, None, "{}", path.display());
            continue;
        }
        let filter =
            [Filter::Flate, Filter::Lzw, Filter::Ascii85, Filter::AsciiHex, Filter::RunLength]
                [usize::from(choice % 5)];
        let predictor = match (choice >> 3) % 4 {
            0 => None,
            1 => Predictor::from_params(12, 1, 8, 5).unwrap(),
            2 => Predictor::from_params(15, 3, 8, 7).unwrap(),
            _ => Predictor::from_params(2, 2, 4, 9).unwrap(),
        };
        let params = Params { predictor, early_change: choice & 0x80 == 0, ..Params::default() };
        let out = decode(filter, &params, rest, BIG);
        assert_eq!(out.problem, None, "{}", path.display());
    }
    assert!(count >= 15, "only {count} seeds in {}", dir.display());
}

// --- edges found by mutation testing -------------------------------------------------------

#[test]
fn every_decoder_stops_exactly_at_the_limit() {
    let data: Vec<u8> = (0..=255u8).cycle().take(3000).collect();
    let cases = [
        (Filter::AsciiHex, hex_encode(&data)),
        (Filter::Ascii85, a85_encode(&data)),
        (Filter::RunLength, rl_encode(&data)),
        (Filter::Lzw, lzw_encode(&data, true)),
    ];
    for (filter, encoded) in cases {
        let out = decode(filter, &Params::default(), &encoded, 1001);
        assert_eq!(out.problem, Some(Error::OutputLimit { limit: 1001 }), "{filter:?}");
        assert_eq!(out.data, &data[..1001], "{filter:?}");
    }
}

#[test]
fn ascii_85_digits_stop_at_u() {
    // 'v' is one past the last digit.
    assert_eq!(run(Filter::Ascii85, b"9jqov~>").problem, Some(Error::BadInput { at: 4 }));
}

#[test]
fn lzw_survives_a_table_reset_midway() {
    // Enough varied data to fill the 4096-entry table, with the encoder clearing it when full.
    let mut x = 3u32;
    let data: Vec<u8> = (0..60_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            u8::try_from(x >> 28).unwrap()
        })
        .collect();
    for early in [true, false] {
        let params = Params { early_change: early, ..Params::default() };
        let out = decode(Filter::Lzw, &params, &encoders::lzw_encode_resetting(&data, early), BIG);
        assert_eq!(out.problem, None, "early change {early}");
        assert_eq!(out.data, data, "early change {early}");
    }
}

#[test]
fn png_filters_look_back_a_whole_pixel() {
    // Three bytes per pixel: Sub adds the byte three back, not one back.
    let p = Predictor::from_params(11, 3, 8, 2).unwrap().unwrap();
    let out = p.undo(&[1, 10, 20, 30, 1, 2, 3]);
    assert_eq!(out.data, [10, 20, 30, 11, 22, 33]);
}

#[test]
fn a_truncated_last_row_decodes_what_is_there_and_says_so() {
    let png = Predictor::from_params(12, 1, 8, 4).unwrap().unwrap();
    let out = png.undo(&[0, 1, 2, 3, 4, 2, 1, 1]);
    assert_eq!(out.data, [1, 2, 3, 4, 2, 3]);
    assert_eq!(out.problem, Some(Error::MissingEnd));
    let tiff = Predictor::from_params(2, 1, 8, 4).unwrap().unwrap();
    let out = tiff.undo(&[1, 1, 1, 1, 5, 1]);
    assert_eq!(out.data, [1, 2, 3, 4, 5, 6]);
    assert_eq!(out.problem, Some(Error::MissingEnd));
    assert_eq!(tiff.undo(&[1, 1, 1, 1]).problem, None);
}

#[test]
fn every_error_has_a_message() {
    let errors = [
        Error::Flate(paranoid_inflate::Error::Truncated),
        Error::Brotli(paranoid_brotli::Error::Truncated),
        Error::MissingEnd,
        Error::BadInput { at: 3 },
        Error::BadCode { at: 4 },
        Error::OutputLimit { limit: 5 },
        Error::AllocationFailed,
        Error::BadPredictor,
        Error::BadRowFilter { row: 6 },
        Error::DamagedImage,
        Error::Unsupported,
    ];
    let messages: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len());
    assert!(Error::BadRowFilter { row: 6 }.to_string().contains('6'));
}

#[test]
fn lzw_keeps_twelve_bits_once_the_table_is_full() {
    // No reset: the encoder keeps writing 12-bit codes after the table fills.
    let mut x = 5u32;
    let data: Vec<u8> = (0..40_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            u8::try_from(x >> 28).unwrap()
        })
        .collect();
    for early in [true, false] {
        let params = Params { early_change: early, ..Params::default() };
        let out = decode(Filter::Lzw, &params, &lzw_encode(&data, early), BIG);
        assert_eq!(out.problem, None, "early change {early}");
        assert_eq!(out.data, data, "early change {early}");
    }
}

// --- CCITTFaxDecode --------------------------------------------------------------------------

/// Fax data of one 163 × 120 drawing, by libtiff (corpus/raster/fax/PROVENANCE).
fn fax_data(hex: &str) -> Vec<u8> {
    run(Filter::AsciiHex, hex.as_bytes()).data
}

fn fax(k: i64, rows: i64) -> Fax {
    Fax { k, columns: 163, rows, ..Fax::default() }
}

fn decode_fax(fax: Fax, data: &[u8], limit: usize) -> Decoded {
    decode(Filter::CcittFax, &Params { fax, ..Params::default() }, data, limit)
}

const G4: &str = include_str!("../../../corpus/raster/fax/g4.hex");
const G3: &str = include_str!("../../../corpus/raster/fax/g3.hex");
const G3_2D: &str = include_str!("../../../corpus/raster/fax/g3-2d.hex");
const G3_ALIGNED: &str = include_str!("../../../corpus/raster/fax/g3-aligned.hex");
/// Bytes in a row of 163 pixels, and in the drawing's 120 rows.
const STRIDE: usize = 21;
const WHOLE: usize = STRIDE * 120;

#[test]
fn every_fax_coding_gives_the_same_picture() {
    let g4 = decode_fax(fax(-1, 0), &fax_data(G4), BIG);
    assert_eq!((g4.data.len(), g4.problem), (WHOLE, None));
    // The first row is white: 1 bits, as PDF has it by default.
    assert_eq!(g4.data[0], 0xFF);
    for (fax, hex) in [
        (fax(0, 120), G3),
        (fax(1, 0), G3_2D),
        (Fax { byte_align: true, ..fax(0, 120) }, G3_ALIGNED),
    ] {
        assert_eq!(decode_fax(fax, &fax_data(hex), BIG), g4, "{fax:?}");
    }
    let turned = decode_fax(Fax { black_is_1: true, ..fax(-1, 0) }, &fax_data(G4), BIG);
    assert!(turned.data.iter().zip(&g4.data).all(|(a, b)| *a == !b));
    assert_eq!(Filter::from_name(b"CCITTFaxDecode"), Filter::CcittFax);
    assert_eq!(Filter::from_name(b"CCF"), Filter::CcittFax);
}

#[test]
fn fax_rows_that_are_missing_are_left_out() {
    let data = fax_data(G4);
    let whole = decode_fax(fax(-1, 120), &data, BIG).data;
    // Cut partway: the rows before the cut, and word of the damage.
    let cut = decode_fax(fax(-1, 120), &data[..240], BIG);
    assert_eq!(cut.problem, Some(Error::DamagedImage));
    assert!(cut.data.len().is_multiple_of(STRIDE) && (1..WHOLE).contains(&cut.data.len()));
    let kept = cut.data.len() - STRIDE;
    assert_eq!(cut.data[..kept], whole[..kept]);
    // Fewer rows than wanted, and an end-of-block pattern that says so.
    let short = decode_fax(fax(-1, 200), &data, BIG);
    assert_eq!((short.data, short.problem), (whole, None));
}

#[test]
fn fax_data_is_bounded_by_the_limit_and_the_work_allowed() {
    // A Group 4 bit of 1 is a row like the one above: eight white rows a byte.
    let rows = vec![0xFF; 1000];
    let wide = Fax { k: -1, columns: 8000, ..Fax::default() };
    let out = decode_fax(wide, &rows, 1 << 20);
    assert_eq!((out.data.len(), out.problem), (0, Some(Error::OutputLimit { limit: 1 << 20 })));
    let params = Params { fax: Fax { columns: 8, ..wide }, ..Params::default() };
    let mut work = 0;
    let out = decode_metered(Filter::CcittFax, &params, &rows, BIG, u64::MAX, &mut work);
    assert_eq!((out.data.len(), out.problem), (8000, None));
    // Sixteen units a row and four a bit.
    assert!(work >= 8000 * 20, "{work}");
    let out = decode_metered(Filter::CcittFax, &params, &rows, BIG, 1000, &mut 0);
    assert_eq!(out.problem, Some(Error::OutputLimit { limit: BIG }));
}

#[test]
fn fax_parameters_that_describe_no_image_are_damage() {
    for columns in [0, -1, i64::MAX] {
        let out = decode_fax(Fax { columns, ..fax(-1, 0) }, &fax_data(G4), BIG);
        assert!(out.data.is_empty() && out.problem == Some(Error::DamagedImage), "{columns}");
    }
}
