//! Brotli: streams of `google/brotli`'s encoder, streams written here bit by bit from RFC 7932, damaged ones, and
//! what they cost.

mod support;

use mainsheet_brotli::{Decoded, Error, decode, decode_metered};
use proptest::prelude::*;
use support::{Writer, command, distance};

/// A page of prose, and what `google/brotli` 1.2.0 makes of it at five qualities, each with another window.
static PLAIN: &[u8] = include_bytes!("data/plain.txt");
static STREAMS: [&[u8]; 5] = [
    include_bytes!("data/quality-0.br"),
    include_bytes!("data/quality-1.br"),
    include_bytes!("data/quality-5.br"),
    include_bytes!("data/quality-9.br"),
    include_bytes!("data/quality-11.br"),
];

/// More than any stream here writes.
const PLENTY: usize = 1 << 20;

fn good(data: &[u8]) -> Decoded {
    Decoded { data: data.to_vec(), problem: None }
}

#[test]
fn what_another_program_packed_is_unpacked() {
    for stream in STREAMS {
        assert_eq!(decode(stream, PLENTY), good(PLAIN));
    }
    // The least stream there is, and an old one of the reference's own tests, of a few letters in many copies.
    assert_eq!(decode(&[0x06], PLENTY), good(b""));
    let letters = [
        0x1b, 0x76, 0x00, 0x00, 0x14, 0x4a, 0xac, 0x9b, 0x7a, 0xbd, 0xe1, 0x97, 0x9d, 0x7f, 0x8e,
        0xc2, 0x82, 0x36, 0x0e, 0x9c, 0xe0, 0x90, 0x03, 0xf7, 0x8b, 0x9e, 0x38, 0xe6, 0xb6, 0x00,
        0xab, 0xc3, 0xca, 0xa0, 0xc2, 0xda, 0x66, 0x36, 0xdc, 0xcd, 0x80, 0x8d, 0x2e, 0x21, 0xd7,
        0x6e, 0xe3, 0xea, 0x4c, 0xb8, 0xf0, 0xd2, 0xb8, 0xc7, 0xc2, 0x70, 0x4d, 0x3a, 0xf0, 0x69,
        0x7e, 0xa1, 0xb8, 0x45, 0x73, 0xab, 0xc4, 0x57, 0x1e,
    ];
    let words =
        b"ukko nooa, ukko nooa oli kunnon mies, kun han meni saunaan, pisti laukun naulaan, ";
    let out = decode(&letters, PLENTY);
    assert_eq!((out.problem, out.data.len()), (None, 119));
    assert!(out.data.starts_with(words));
}

#[test]
#[expect(clippy::disallowed_methods, reason = "a test reads the committed fuzz seeds")]
fn every_fuzz_seed_decodes_cleanly() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/brotli");
    let mut count = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let out = decode(&std::fs::read(&path).unwrap(), PLENTY);
        assert!(
            out.problem.is_none() && out.data.len() > 1000,
            "{}: {:?}",
            path.display(),
            out.problem
        );
        count += 1;
    }
    assert!(count >= 6, "{count}");
}

#[test]
fn a_stream_cut_anywhere_gives_the_beginning() {
    for stream in STREAMS {
        for end in
            (0..stream.len()).step_by(101).chain(stream.len().saturating_sub(9)..stream.len())
        {
            let out = decode(&stream[..end], PLENTY);
            assert_eq!(out.problem, Some(Error::Truncated), "{end}");
            assert!(PLAIN.starts_with(&out.data), "{end}");
        }
        // Nearly all of it is there before the last bytes are.
        assert!(decode(&stream[..stream.len() - 1], PLENTY).data.len() > PLAIN.len() - 64);
        // What follows the end is not looked at.
        let mut longer = stream.to_vec();
        longer.extend_from_slice(b"\nendstream");
        assert_eq!(decode(&longer, PLENTY), good(PLAIN));
    }
}

#[test]
fn the_limit_is_the_most_that_is_written() {
    for stream in STREAMS {
        for limit in [0, 1, 2, 63, 64, 4095, 4096, 4097, PLAIN.len() - 1] {
            let out = decode(stream, limit);
            assert_eq!(out.problem, Some(Error::OutputLimit { limit }));
            assert_eq!(out.data, PLAIN[..limit]);
        }
        assert_eq!(decode(stream, PLAIN.len()), good(PLAIN));
    }
}

#[test]
fn work_stops_at_what_is_allowed_and_is_told() {
    for stream in STREAMS {
        let mut whole = 0;
        assert_eq!(decode_metered(stream, PLENTY, u64::MAX, &mut whole).problem, None);
        assert!(whole > 1000, "{whole}");
        let mut again = 5;
        assert_eq!(decode_metered(stream, PLENTY, whole, &mut again), good(PLAIN));
        assert_eq!(again, whole + 5, "added to what was there");
        for max in [0, 63, whole / 2, whole - 1] {
            let mut work = 0;
            let out = decode_metered(stream, PLENTY, max, &mut work);
            assert_eq!(out.problem, Some(Error::WorkLimit));
            assert!(work <= max && PLAIN.starts_with(&out.data));
        }
    }
}

#[test]
fn what_is_charged_is_what_is_done() {
    let work = |stream: &[u8]| {
        let mut work = 0;
        let _out = decode_metered(stream, PLENTY, u64::MAX, &mut work);
        work
    };
    // The one block that ends the stream, and one of nothing before it.
    assert_eq!(work(&Writer::new().last().finish()), 16);
    assert_eq!(work(&Writer::new().metadata(b"").last().finish()), 32);
    // Two blocks; maps of 64 contexts and of 4; three codes of a symbol or two; and a command.
    let copy = 32 + (64 + 4) * 8 + 3 * 128 + 24;
    assert_eq!(work(&one_command(8, 2, 6, 1).last().finish()), copy);
    // A word of the dictionary besides; and a code whose lengths are listed.
    assert_eq!(work(&one_command(8, 2, 6, 3).last().finish()), copy + 64);
    let mut w = Writer::new();
    w.header(1).even_code().code(704, &[command(1, 2)]).code(64, &[16]).bits(0, 8).last();
    assert_eq!(work(&w.finish()), copy + 2048 - 128);
}

// Streams by hand.

#[test]
fn every_size_of_window_is_read_and_a_large_one_refused() {
    // The patterns of section 9.1, from the lowest bit on.
    for (bits, width) in
        [(0b0, 1), (0b000_0001, 7), (0b0011, 4), (0b1111, 4), (0b010_0001, 7), (0b111_0001, 7)]
    {
        let mut w = Writer::default();
        w.bits(bits, width).bits(0b11, 2);
        assert_eq!(decode(&w.finish(), PLENTY), good(b""), "{bits:b}");
    }
    let mut w = Writer::default();
    w.bits(0b001_0001, 7).bits(0b11, 2);
    assert_eq!(decode(&w.finish(), PLENTY).problem, Some(Error::BadWindow));
}

#[test]
fn stored_and_empty_blocks_are_read() {
    let mut w = Writer::new();
    w.stored(b"stored, ")
        .metadata(b"not shown")
        .metadata(b"")
        .metadata(b"1")
        .stored(b"twice")
        .last();
    assert_eq!(decode(&w.finish(), PLENTY), good(b"stored, twice"));
    // Cut off within what is stored, and within what is not shown.
    let mut w = Writer::new();
    w.stored(b"abcdef");
    let bytes = w.finish();
    let out = decode(&bytes[..bytes.len() - 2], PLENTY);
    assert_eq!((out.data.as_slice(), out.problem), (&b"abcd"[..], Some(Error::Truncated)));
    let mut w = Writer::new();
    w.metadata(b"abcdef");
    let bytes = w.finish();
    assert_eq!(decode(&bytes[..bytes.len() - 2], PLENTY).problem, Some(Error::Truncated));
}

#[test]
fn every_error_has_a_message() {
    let errors = [
        Error::Truncated,
        Error::BadWindow,
        Error::BadLength,
        Error::BadPadding,
        Error::BadCode,
        Error::BadContextMap,
        Error::BadDistance,
        Error::BadWord,
        Error::TooLong,
        Error::OutputLimit { limit: 5 },
        Error::AllocationFailed,
        Error::WorkLimit,
    ];
    let messages: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len());
}

#[test]
fn numbers_not_in_their_shortest_form_are_refused() {
    let problem = |write: &dyn Fn(&mut Writer)| {
        let mut w = Writer::new();
        write(&mut w);
        // Enough for anything that would be read on.
        w.bits(0, 64).bits(0, 64);
        decode(&w.finish(), PLENTY).problem
    };
    // A length of five nibbles, the last of them 0; and so of two bytes that are not shown.
    assert_eq!(
        problem(&|w| _ = w.bits(0, 1).bits(1, 2).bits(0x0_1234, 20)),
        Some(Error::BadLength)
    );
    assert_eq!(
        problem(&|w| _ = w.bits(0, 1).bits(3, 2).bits(0, 1).bits(2, 2).bits(0x0012, 16)),
        Some(Error::BadLength)
    );
    // The reserved bit.
    assert_eq!(problem(&|w| _ = w.bits(0, 1).bits(3, 2).bits(1, 1)), Some(Error::BadLength));
    // Bits that fill a byte: before what is stored (whose length here ends within a byte), and after the end.
    assert_eq!(
        problem(&|w| _ = w.bits(0, 1).bits(1, 2).bits(0x1_0000, 20).bits(1, 1).bits(0b0100, 4)),
        Some(Error::BadPadding)
    );
    let mut w = Writer::new();
    w.bits(0b11, 2).bits(1, 1);
    assert_eq!(decode(&w.finish(), PLENTY).problem, Some(Error::BadPadding));
}

/// A meta-block of `length` bytes whose only command is `insert` of the letters a and b, by turns, and a copy.
fn one_command(length: usize, insert: u32, copy: u32, far: u32) -> Writer {
    let (symbol, bits, width) = distance(far);
    let mut w = Writer::new();
    w.header(length).code(256, &[97, 98]).code(704, &[command(insert, copy)]).code(64, &[symbol]);
    for i in 0..insert {
        w.bits(u64::from(i % 2), 1);
    }
    w.bits(bits, width);
    w
}

#[test]
fn a_copy_repeats_what_it_writes() {
    for (far, want) in [(1, b"abbbbbbb"), (2, b"abababab")] {
        assert_eq!(decode(&one_command(8, 2, 6, far).last().finish(), PLENTY), good(want));
    }
}

#[test]
fn a_command_ends_with_its_block() {
    // The insert fills it: the copy is ignored, and no distance follows.
    let mut w = Writer::new();
    w.header(2)
        .code(256, &[97, 98])
        .code(704, &[command(2, 6)])
        .code(64, &[16])
        .bits(0b10, 2)
        .last();
    assert_eq!(decode(&w.finish(), PLENTY), good(b"ab"));
    // A copy, a word or an insert that is longer than what is left.
    let ends = |length, insert, far| {
        let out = decode(&one_command(length, insert, 6, far).last().finish(), PLENTY);
        (out.data, out.problem)
    };
    assert_eq!(ends(7, 2, 1), (b"ab".to_vec(), Some(Error::TooLong)));
    assert_eq!(ends(7, 2, 3), (b"ab".to_vec(), Some(Error::TooLong)));
    assert_eq!(ends(1, 2, 1), (b"".to_vec(), Some(Error::TooLong)));
}

#[test]
fn distances_near_the_last_ones_are_told_from_them() {
    // "ab", then six bytes from one back; "ab" again, and a distance by `symbol`: the last one is 1, and the one
    // before it 4, as every stream begins.
    let second = |symbol: u32| {
        let mut w = Writer::new();
        let mut symbols = [symbol, 16];
        symbols.sort_unstable();
        w.header(16).code(256, &[97, 98]).code(704, &[command(2, 6)]).code(64, &symbols);
        w.bits(0b10, 2).bits(1, 1).bits(0, 1).bits(0b10, 2).bits(0, 1).last();
        let out = decode(&w.finish(), PLENTY);
        out.problem.map_or_else(|| Ok(String::from_utf8(out.data).unwrap()), Err)
    };
    let of = |far: usize| {
        let mut want = b"abbbbbbbab".to_vec();
        for _ in 0..6 {
            want.push(want[want.len() - far]);
        }
        Ok(String::from_utf8(want).unwrap())
    };
    assert_eq!(second(0), of(1));
    assert_eq!(second(1), of(4));
    for (symbol, far) in
        [(5, 2), (7, 3), (9, 4), (10, 3), (11, 5), (12, 2), (13, 6), (14, 1), (15, 7)]
    {
        assert_eq!(second(symbol), of(far), "{symbol}");
    }
    // The last one less 1, 2 and 3 is none.
    for symbol in [4, 6, 8] {
        assert_eq!(second(symbol), Err(Error::BadDistance), "{symbol}");
    }
}

/// The word that a copy of `length` bytes from `number` words before the beginning stands for, and "." after it.
fn word(length: u32, number: u32) -> Result<Vec<u8>, Error> {
    // How long it is nobody says: the block that holds just that and the "." is the one that is read to its end.
    let (symbol, bits, width) = distance(number + 1);
    let mut problem = Error::TooLong;
    for size in usize::try_from(length).unwrap_or(0).saturating_sub(9).max(1)..45 {
        let mut w = Writer::new();
        let copy = if length < 10 { (command(0, length), 0, 0) } else { long_copy(length) };
        w.header(size).code(256, &[46]).code(704, &[copy.0]).code(64, &[symbol]);
        w.bits(copy.1, copy.2).bits(bits, width).last();
        let out = decode(&w.finish(), PLENTY);
        match out.problem {
            None => return Ok(out.data),
            Some(why) => problem = why,
        }
        if problem != Error::TooLong {
            break;
        }
    }
    Err(problem)
}

/// The symbol of no insert and a copy of 10 to 29, and the bits that follow.
fn long_copy(length: u32) -> (u32, u64, u32) {
    let (code, least, width) = match length {
        10..=11 => (0, 10, 1),
        12..=13 => (1, 12, 1),
        14..=17 => (2, 14, 2),
        18..=21 => (3, 18, 2),
        _ => (4, 22, 3),
    };
    (192 + code, u64::from(length - least), width)
}

#[test]
fn a_word_of_the_dictionary_is_shaped_as_its_number_says() {
    // The first word of four letters is "time", of 1024; each next 1024 are the same in another shape.
    for (shape, want) in [
        (0, "time"),
        (1, "time "),
        (2, " time "),
        (3, "ime"),
        (4, "Time "),
        (12, "tim"),
        (30, " Time"),
        (44, "TIME"),
        (72, ".com/time"),
        (102, "\u{a0}time"),
        (120, " Time='"),
    ] {
        assert_eq!(word(4, 1024 * shape), Ok(want.as_bytes().to_vec()), "{shape}");
    }
    assert_eq!(word(4, 1), Ok(b"down".to_vec()));
    assert_eq!(word(24, 0).unwrap().len(), 24);
    // Past the last shape, and of lengths that have none.
    assert_eq!(word(4, 1024 * 121), Err(Error::BadWord));
    for length in [2, 3, 25, 29] {
        assert_eq!(word(length, 0), Err(Error::BadWord), "{length}");
    }
}

#[test]
fn a_limit_within_a_word_cuts_it_as_it_is() {
    // " TIME" would be " TIme", were it cut before it is shaped. (Found by fuzzing.)
    let (symbol, bits, width) = distance(1024 * 85 + 1);
    let mut w = Writer::new();
    w.header(5)
        .code(256, &[0])
        .code(704, &[command(0, 4)])
        .code(64, &[symbol])
        .bits(bits, width)
        .last();
    let stream = w.finish();
    assert_eq!(decode(&stream, PLENTY), good(b" TIME"));
    for limit in 0..5 {
        let out = decode(&stream, limit);
        assert_eq!(out.data, b" TIME"[..limit]);
        assert_eq!(out.problem, Some(Error::OutputLimit { limit }));
    }
}

#[test]
fn words_of_every_length_in_every_shape_are_as_the_reference_has_them() {
    // Every 397th, which meets all lengths and all shapes; the sum is what google/brotli 1.2.0 made of the same
    // streams (FNV-1a over each word and a zero byte).
    const NUMBERS: [u32; 25] =
        [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];
    let mut sum = 0xcbf2_9ce4_8422_2325u64;
    let mut words = 0;
    for (length, bits) in (0u32..).zip(NUMBERS).skip(4) {
        for number in (0..121u32 << bits).step_by(397) {
            // Some shapes leave nothing of a short word: no block ends there.
            for byte in word(length, number).unwrap_or_default().into_iter().chain([0]) {
                sum = (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            words += 1;
        }
    }
    assert_eq!((words, sum), (4_133, 0x7f31_8a44_6bca_a4c3));
}

#[test]
fn a_broken_code_is_refused() {
    let problem = |write: &dyn Fn(&mut Writer)| {
        let mut w = Writer::new();
        w.header(8);
        write(&mut w);
        w.bits(0, 64).bits(0, 64);
        decode(&w.finish(), PLENTY).problem
    };
    // A symbol twice; one that the alphabet has not, alone and among others.
    assert_eq!(problem(&|w| _ = w.code(256, &[7, 7])), Some(Error::BadCode));
    assert_eq!(problem(&|w| _ = w.code(256, &[7]).code(704, &[704])), Some(Error::BadCode));
    assert_eq!(problem(&|w| _ = w.code(256, &[7]).code(704, &[1, 2, 704])), Some(Error::BadCode));
    // Lengths of code lengths: 32 parts to give away, and none given, or too many; four bits say 1 or 5.
    assert_eq!(problem(&|w| _ = w.bits(0, 2)), Some(Error::BadCode));
    assert_eq!(problem(&|w| _ = w.bits(0, 2).bits(0b0111_0111_0111, 12)), Some(Error::BadCode));
}

#[test]
fn the_code_of_code_lengths_has_to_be_whole() {
    // For all 256 bytes the length 8, in a code of two bits, of which only two of the four are given: 8 and 9. Read
    // on regardless, the zeros that follow would be 256 times 8, and a good code.
    let mut w = Writer::new();
    w.header(8).bits(0, 2).bits(0, 2 * 10).bits(0b011, 3).bits(0b011, 3).bits(0, 2 * 6);
    w.bits(0, 2 * 256).code(704, &[command(5, 3)]).code(64, &[16]).bits(0, 64).last();
    assert_eq!(decode(&w.finish(), PLENTY).problem, Some(Error::BadCode));
}

#[test]
fn a_code_may_be_told_by_a_symbol_that_takes_no_bits() {
    // Eight bits for each byte, the highest first: "ab" is 0x61 and 0x62.
    let mut w = Writer::new();
    w.header(2).even_code().code(704, &[command(2, 2)]).code(64, &[16]);
    for byte in b"ab" {
        w.bits(u64::from(byte.reverse_bits()), 8);
    }
    assert_eq!(decode(&w.last().finish(), PLENTY), good(b"ab"));
}

#[test]
fn a_context_map_goes_no_further_than_its_contexts() {
    // Two codes for literals; runs of zeros up to 2^16 and more, and such a run is all there is.
    let mut w = Writer::new();
    w.bits(0b000, 3).bits(7, 16).bits(0, 1).bits(0b000, 3).bits(0, 6).bits(0, 2);
    w.bits(1, 1).bits(0, 3).bits(1, 1).bits(15, 4).code(18, &[16]).bits(0, 16);
    assert_eq!(decode(&w.finish(), PLENTY).problem, Some(Error::BadContextMap));
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_damaged_stream_never_panics_and_keeps_to_its_limits(
        which in 0usize..5,
        flips in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
        limit in 0usize..60_000,
        max in 0u64..2_000_000,
    ) {
        let mut stream = STREAMS[which].to_vec();
        for (at, with) in flips {
            let at = at.index(stream.len());
            stream[at] ^= with;
        }
        let mut work = 0;
        let out = decode_metered(&stream, limit, max, &mut work);
        prop_assert!(out.data.len() <= limit && work <= max);
        prop_assert_eq!(decode_metered(&stream, limit, max, &mut 0), out);
    }

    #[test]
    fn noise_never_panics(stream in proptest::collection::vec(any::<u8>(), 0..300)) {
        let mut work = 0;
        let out = decode_metered(&stream, 1 << 16, 1 << 20, &mut work);
        prop_assert!(out.data.len() <= 1 << 16 && work <= 1 << 20);
    }
}
