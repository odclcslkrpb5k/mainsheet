//! Filters: what other people's encoders wrote comes back, however the data is cut into pieces, and the program goes on
//! right behind it.

use std::fmt::Write as _;

use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress};
use proptest::prelude::*;

/// What `program` leaves, the last operand last.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn run(program: &[u8]) -> Vec<String> {
    let mut machine = Machine::new(program, DOCUMENT_WORK).unwrap();
    let mut end = Progress::NotYet;
    while !matches!(end, Progress::End(_)) {
        end = machine.run(1 << 20);
    }
    let mut stack: Vec<String> = machine.operands().iter().map(|o| machine.shown(*o)).collect();
    if end != Progress::End(End::Finished) {
        stack.push(format!("{end:?}"));
    }
    stack
}

fn hexadecimal(data: &[u8]) -> String {
    data.iter().fold(String::new(), |mut all, b| {
        let _ignored = write!(all, "{b:02x}");
        all
    })
}

/// How a string of `data` is shown.
fn shown(data: &[u8]) -> String {
    format!("({})", data.escape_ascii())
}

/// Decodes `coded` by `filter`, `piece` bytes at a time from a procedure, and in strings of `read` bytes.
fn in_pieces(coded: &[u8], filter: &str, piece: usize, read: usize) -> String {
    let program = format!(
        "/d <{}> def /at 0 def
         /f {{ d at d length at sub {piece} 2 copy gt {{exch}} if pop getinterval /at at {piece} add d length
              2 copy gt {{exch}} if pop def }} {filter} filter def
         /out {} string def /to 0 def /s {read} string def
         {{ f s readstring exch out to 2 index putinterval length to add /to exch def not {{exit}} if }} loop
         out 0 to getinterval f status",
        hexadecimal(coded),
        400_000,
    );
    let stack = run(program.as_bytes());
    assert_eq!(
        stack.last().map(String::as_str),
        Some("false"),
        "a file at its end is closed: {stack:?}"
    );
    stack.into_iter().rev().nth(1).unwrap_or_default()
}

/// `RunLengthDecode`'s other half: every other run as it is, the rest repeated.
fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunk_by(|a, b| a == b) {
        for part in part.chunks(128) {
            let byte = part.first().copied().unwrap_or(0);
            let count =
                if part.len() == 1 { 0 } else { u8::try_from(257 - part.len()).unwrap_or(128) };
            out.extend([count, byte]);
        }
    }
    out.push(128);
    out
}

fn base85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for group in data.chunks(4) {
        let mut bytes = [0; 4];
        for (to, from) in bytes.iter_mut().zip(group) {
            *to = *from;
        }
        let value = u32::from_be_bytes(bytes);
        if value == 0 && group.len() == 4 {
            out.push(b'z');
            continue;
        }
        let digits =
            (0..5).rev().map(|i| b'!' + u8::try_from(value / 85u32.pow(i) % 85).unwrap_or(0));
        out.extend(digits.take(group.len() + 1));
        if out.len() % 70 < 5 {
            out.push(b'\n');
        }
    }
    out.extend(b"~>");
    out
}

/// LZW as TIFF and PostScript have it, codes growing one early or not.
fn lzw(data: &[u8], early: usize) -> Vec<u8> {
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0u32);
    let mut table: std::collections::BTreeMap<Vec<u8>, usize> = std::collections::BTreeMap::new();
    let mut width = 9;
    let mut put = |code: usize, width: u32, last: bool| {
        bits = bits << width | u32::try_from(code).unwrap_or(0);
        held += width;
        while held >= 8 || (last && held > 0) {
            let byte = if held >= 8 { bits >> (held - 8) } else { bits << (8 - held) };
            out.push(u8::try_from(byte & 0xFF).unwrap_or(0));
            held = held.saturating_sub(8);
        }
    };
    put(256, 9, false);
    let mut word: Vec<u8> = Vec::new();
    let code = |table: &std::collections::BTreeMap<Vec<u8>, usize>, word: &[u8]| match word {
        [one] => usize::from(*one),
        _ => table.get(word).copied().unwrap_or(0),
    };
    for byte in data {
        let mut longer = word.clone();
        longer.push(*byte);
        if longer.len() == 1 || table.contains_key(&longer) {
            word = longer;
            continue;
        }
        put(code(&table, &word), width, false);
        table.insert(longer, 258 + table.len());
        if 258 + table.len() + early > 1 << width && width < 12 {
            width += 1;
        }
        if table.len() >= 4096 - 258 - 2 {
            put(256, width, false);
            table.clear();
            width = 9;
        }
        word = vec![*byte];
    }
    if !word.is_empty() {
        put(code(&table, &word), width, false);
        if 258 + table.len() + 1 + early > 1 << width && width < 12 {
            width += 1;
        }
    }
    put(257, width, true);
    out
}

/// Data with runs and repetitions, as real data has.
fn data() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..40),
        (any::<u8>(), 1usize..300).prop_map(|(b, n)| vec![b; n]),
        (0usize..50).prop_map(|n| b"the quick brown fox ".repeat(n)),
    ];
    proptest::collection::vec(piece, 0..12).prop_map(|pieces| pieces.concat())
}

/// Data that ends just before, at and just behind the end of what a file decodes at a time, 4096 bytes: with a reference,
/// a run or a group that lies across it.
#[test]
fn nothing_is_lost_where_a_chunk_ends() {
    // The longest reference of Flate is 258 bytes.
    for length in (4090..4096 + 260).step_by(3).chain([4097, 8191, 8192, 8193]) {
        let words: Vec<u8> = b"the quick brown fox ".iter().copied().cycle().take(length).collect();
        for data in [words, vec![7; length]] {
            let zlib = miniz_oxide::deflate::compress_to_vec_zlib(&data, 8);
            for (filter, coded) in [
                ("/FlateDecode", zlib),
                ("/RunLengthDecode", run_length(&data)),
                ("/ASCII85Decode", base85(&data)),
                ("/LZWDecode", lzw(&data, 1)),
            ] {
                let program = [
                    format!("currentfile {filter} filter {} string readstring\n", length + 1)
                        .as_bytes(),
                    &coded,
                ]
                .concat();
                assert_eq!(run(&program), [shown(&data), "false".to_owned()], "{filter} {length}");
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn what_was_encoded_comes_back(data in data(), piece in 1usize..5000, read in 1usize..3000, level in 0u8..10) {
        let whole = shown(&data);
        let zlib = miniz_oxide::deflate::compress_to_vec_zlib(&data, level);
        let cases = [
            ("/FlateDecode", zlib),
            ("/RunLengthDecode", run_length(&data)),
            ("/ASCII85Decode", base85(&data)),
            ("/ASCIIHexDecode", format!("{}>", hexadecimal(&data)).into_bytes()),
            ("/LZWDecode", lzw(&data, 1)),
            ("<</EarlyChange 0>> /LZWDecode", lzw(&data, 0)),
        ];
        for (filter, coded) in cases {
            prop_assert_eq!(in_pieces(&coded, filter, piece, read), whole.clone(), "{} in pieces of {}", filter, piece);
        }
    }

    /// In the document itself a filter stops at its end, wherever the program reads to: the next word is the next.
    #[test]
    fn the_program_goes_on_right_behind_the_data(data in data(), exact in any::<bool>()) {
        prop_assume!(!data.is_empty());
        let zlib = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
        // The whole data and no more, or a byte more than there is.
        let read = data.len() + usize::from(!exact);
        for (filter, coded) in [
            ("/ASCII85Decode filter", base85(&data)),
            ("/ASCIIHexDecode filter", format!("{}>", hexadecimal(&data)).into_bytes()),
            ("/RunLengthDecode filter", run_length(&data)),
            ("/LZWDecode filter", lzw(&data, 1)),
            ("/FlateDecode filter", zlib.clone()),
            ("/ASCII85Decode filter /FlateDecode filter", base85(&zlib)),
        ] {
            let mut program = format!("currentfile {filter} {read} string readstring\n").into_bytes();
            program.extend(coded);
            program.extend(b"/next 7");
            let expected = [shown(&data), exact.to_string(), "/next".to_owned(), "7".to_owned()];
            // An outer filter's own end mark is met only by one that reads to it.
            let stack = run(&program);
            if filter.matches("filter").count() == 1 {
                prop_assert_eq!(&stack[..], &expected[..], "{}", filter);
            } else {
                prop_assert_eq!(&stack[..2], &expected[..2], "{}", filter);
            }
        }
    }

    /// Damaged data ends early, and never anything worse.
    #[test]
    fn damaged_data_ends(data in data(), at in any::<proptest::sample::Index>(), byte in any::<u8>(), piece in 1usize..500) {
        for (filter, mut coded) in [
            ("/FlateDecode", miniz_oxide::deflate::compress_to_vec_zlib(&data, 6)),
            ("/LZWDecode", lzw(&data, 1)),
            ("/ASCII85Decode", base85(&data)),
            ("<</Predictor 12 /Columns 7 /Colors 3>> /FlateDecode", miniz_oxide::deflate::compress_to_vec_zlib(&data, 1)),
        ] {
            let at = at.index(coded.len());
            coded[at] = byte;
            let _text = in_pieces(&coded, filter, piece, 1000);
        }
    }
}

/// The five kinds of PNG's rows and TIFF's differences, by hand (PNG specification, §9.2).
#[test]
fn rows_are_predicted_as_they_were() {
    let decode = |parameters: &str, rows: &[u8]| {
        let coded = miniz_oxide::deflate::compress_to_vec_zlib(rows, 1);
        in_pieces(&coded, &format!("<<{parameters}>> /FlateDecode"), 7, 5)
    };
    let png = "/Predictor 15 /Columns 3";
    assert_eq!(
        decode(png, &[0, 1, 2, 3, 1, 1, 1, 1, 2, 1, 1, 1]),
        shown(&[1, 2, 3, 1, 2, 3, 2, 3, 4])
    );
    // The mean of left and above, and the nearest of three: 10 above 20 above 30, and so on.
    assert_eq!(decode(png, &[0, 10, 20, 30, 3, 1, 1, 1]), shown(&[10, 20, 30, 6, 14, 23]));
    assert_eq!(decode(png, &[0, 10, 20, 30, 4, 1, 1, 1]), shown(&[10, 20, 30, 11, 21, 31]));
    assert_eq!(
        decode("/Predictor 2 /Columns 2 /Colors 3", &[1, 2, 3, 1, 1, 1]),
        shown(&[1, 2, 3, 2, 3, 4])
    );
    assert_eq!(
        decode("/Predictor 2 /Columns 4 /BitsPerComponent 4", &[0x11, 0x1F]),
        shown(&[0x12, 0x32])
    );
    assert_eq!(
        decode("/Predictor 2 /Columns 2 /BitsPerComponent 16", &[0, 255, 0, 1]),
        shown(&[0, 255, 1, 0])
    );
    // A row cut short is what there is of it.
    assert_eq!(decode(png, &[1, 5]), shown(&[5]));
}

/// The encrypted part of a font, as bytes and in digits: the file beneath goes on right behind the byte with which it
/// was closed.
#[test]
fn an_eexec_gives_back_what_it_read_ahead() {
    let plain = b"RANDmark currentfile closefile\n";
    let mut key = 55_665u16;
    let cipher: Vec<u8> = plain
        .iter()
        .map(|b| {
            let c = b ^ key.to_be_bytes()[0];
            key = u16::from(c).wrapping_add(key).wrapping_mul(52_845).wrapping_add(22_719);
            c
        })
        .collect();
    for digits in [false, true] {
        let mut program = b"countdictstack currentfile eexec\n".to_vec();
        if digits {
            program.extend(
                hexadecimal(&cipher).into_bytes().chunks(9).flat_map(|c| [c, b"\n"].concat()),
            );
        } else {
            program.extend(&cipher);
        }
        program.extend(b"cleartomark countdictstack eq (next)");
        assert_eq!(run(&program), ["true", "(next)"], "in digits: {digits}");
        // Out of another filter nothing can be given back: it must not have been read.
        let filtered = format!(
            "<{}> 0 () /SubFileDecode filter cvx exec",
            hexadecimal(&program).trim_matches(['<', '>'])
        );
        assert_eq!(run(filtered.as_bytes()), ["true", "(next)"], "filtered, in digits: {digits}");
    }
}
