//! Inflate and zlib: hand-made edge cases, and a differential property test against `miniz_oxide`
//! (test-only) over random data at every compression level.

use mainsheet_flate::{Error, adler32, inflate, zlib};
use miniz_oxide::deflate::{compress_to_vec, compress_to_vec_zlib};
use proptest::prelude::*;

// An output limit (16 MiB) no test input comes near: the tests here are not about limits.
const BIG: usize = 1 << 24;

#[test]
fn a_stored_block_round_trips() {
    // BFINAL=1, BTYPE=00, then LEN=5, NLEN=!5, then the bytes.
    let stream = [0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o'];
    let out = inflate(&stream, BIG);
    assert_eq!(out.problem, None);
    assert_eq!(out.data, b"hello");
}

#[test]
fn a_stored_block_with_a_bad_complement_is_refused() {
    let stream = [0x01, 0x05, 0x00, 0xfa, 0xfe, b'h', b'e', b'l', b'l', b'o'];
    assert_eq!(inflate(&stream, BIG).problem, Some(Error::StoredLengthMismatch));
}

#[test]
fn block_type_three_is_refused() {
    assert_eq!(inflate(&[0x07], BIG).problem, Some(Error::BadBlockType));
}

#[test]
fn empty_input_is_truncated() {
    let out = inflate(&[], BIG);
    assert_eq!(out.problem, Some(Error::Truncated));
    assert_eq!(out.data, b"");
}

#[test]
fn a_truncated_stream_keeps_what_decoded() {
    let text = b"The quick brown fox jumps over the lazy dog. ".repeat(200);
    let packed = compress_to_vec(&text, 6);
    let cut = &packed[..packed.len() / 2];
    let out = inflate(cut, BIG);
    assert_eq!(out.problem, Some(Error::Truncated));
    assert!(!out.data.is_empty(), "nothing kept from the first half");
    assert_eq!(&text[..out.data.len()], &out.data[..], "what was kept is a prefix");
}

#[test]
fn the_limit_stops_output_exactly_there() {
    let text = vec![b'a'; 100_000];
    let packed = compress_to_vec(&text, 9);
    let out = inflate(&packed, 1000);
    assert_eq!(out.problem, Some(Error::OutputLimit { limit: 1000 }));
    assert_eq!(out.data.len(), 1000);
    assert!(out.data.iter().all(|&b| b == b'a'));
}

#[test]
fn a_bomb_is_stopped_at_the_limit_without_allocating_its_size() {
    // 16 MiB of zeros in about 16 KiB of deflate.
    let zeros = vec![0u8; 1 << 24];
    let packed = compress_to_vec(&zeros, 9);
    assert!(packed.len() < 1 << 16);
    let out = inflate(&packed, 4096);
    assert_eq!(out.problem, Some(Error::OutputLimit { limit: 4096 }));
    assert!(out.data.capacity() <= 4096, "reserved {} bytes", out.data.capacity());
}

#[test]
fn a_reference_before_the_start_is_refused() {
    // Fixed Huffman block: length symbol 257 (3 bytes) at distance 1 with no output yet.
    // BFINAL=1, BTYPE=01: bits 1,1,0. Symbol 257 = 0000001 (7 bits). Distance code 0 = 00000.
    let mut bits: Vec<u8> = vec![1, 1, 0];
    bits.extend([0, 0, 0, 0, 0, 0, 1]);
    bits.extend([0, 0, 0, 0, 0]);
    let out = inflate(&pack_bits(&bits), BIG);
    assert_eq!(out.problem, Some(Error::DistanceTooFar { distance: 1, available: 0 }));
}

/// Packs bits given in the order they are read (LSB-first per byte).
fn pack_bits(bits: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    for (i, &b) in bits.iter().enumerate() {
        if let Some(byte) = out.get_mut(i / 8) {
            *byte |= b << (i % 8);
        }
    }
    out
}

#[test]
fn zlib_checks_the_header_and_the_checksum() {
    let text = b"Mainsheet trims the sail.".repeat(50);
    let packed = compress_to_vec_zlib(&text, 6);
    let out = zlib(&packed, BIG);
    assert_eq!(out.problem, None);
    assert_eq!(out.data, text);

    let mut wrong = packed.clone();
    let n = wrong.len();
    wrong[n - 1] ^= 1;
    let out = zlib(&wrong, BIG);
    assert_eq!(out.data, text, "a checksum mismatch keeps the data");
    assert!(matches!(out.problem, Some(Error::ChecksumMismatch { .. })));

    let mut no_trailer = packed.clone();
    no_trailer.truncate(n - 4);
    assert_eq!(zlib(&no_trailer, BIG).problem, Some(Error::Truncated));
}

#[test]
fn zlib_with_a_preset_dictionary_is_refused() {
    // CMF=0x78, FLG with FDICT set and a valid check: 0x78 0xBB (0x78BB % 31 == 0).
    assert_eq!((0x78u32 * 256 + 0xbb) % 31, 0);
    assert_eq!(zlib(&[0x78, 0xbb, 0, 0, 0, 0], BIG).problem, Some(Error::PresetDictionary));
}

#[test]
fn raw_deflate_without_a_zlib_header_is_accepted() {
    let text = b"no header here".repeat(20);
    let raw = compress_to_vec(&text, 6);
    let out = zlib(&raw, BIG);
    assert_eq!(out.data, text);
    assert_eq!(out.problem, None);
}

#[test]
fn garbage_is_refused_without_panicking() {
    let out = zlib(&[0x12, 0x34, 0x56, 0x78, 0x9a], BIG);
    assert_eq!(out.problem, Some(Error::BadZlibHeader));
}

#[test]
fn adler32_matches_known_values() {
    assert_eq!(adler32(b""), 1);
    assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    assert_eq!(adler32(&vec![0xff; 100_000]), miniz_oxide_adler(&vec![0xff; 100_000]));
}

fn miniz_oxide_adler(data: &[u8]) -> u32 {
    let packed = compress_to_vec_zlib(data, 1);
    packed.last_chunk::<4>().map_or(0, |b| u32::from_be_bytes(*b))
}

fn data() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..4096),
        // Compressible: few distinct bytes, so long matches and every length code appear.
        proptest::collection::vec(0u8..4, 0..20_000),
        // Runs, for long overlapping back-references.
        (any::<u8>(), 0usize..70_000).prop_map(|(b, n)| vec![b; n]),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Whatever miniz_oxide compresses, at any level, inflates back exactly.
    #[test]
    fn inflates_what_miniz_oxide_deflates(data in data(), level in 0u8..=10) {
        let raw = compress_to_vec(&data, level);
        let out = inflate(&raw, BIG);
        prop_assert_eq!(out.problem, None);
        prop_assert_eq!(&out.data, &data);
        let wrapped = compress_to_vec_zlib(&data, level);
        let out = zlib(&wrapped, BIG);
        prop_assert_eq!(out.problem, None);
        prop_assert_eq!(out.data, data);
    }

    /// Arbitrary bytes never panic, never exceed the limit, and a clean result agrees with
    /// miniz_oxide's.
    #[test]
    fn arbitrary_input_is_safe(input in proptest::collection::vec(any::<u8>(), 0..512), limit in 0usize..10_000) {
        let out = inflate(&input, limit);
        prop_assert!(out.data.len() <= limit);
        if out.problem.is_none() {
            let theirs = miniz_oxide::inflate::decompress_to_vec(&input);
            if let Ok(theirs) = theirs {
                prop_assert_eq!(out.data, theirs);
            }
        }
    }
}

/// Replays the committed fuzz seeds (fuzz/seeds/inflate) as the fuzz target does.
#[test]
fn every_fuzz_seed_agrees_with_miniz_oxide() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/inflate");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        let ours = inflate(&data, BIG);
        let theirs = miniz_oxide::inflate::decompress_to_vec(&data).unwrap();
        assert_eq!(ours.problem, None, "{}", path.display());
        assert_eq!(ours.data, theirs, "{}", path.display());
        count += 1;
    }
    assert!(count >= 3, "only {count} seeds in {}", dir.display());
}

// --- edges found by mutation testing -------------------------------------------------------

#[test]
fn literals_stop_at_the_limit_too() {
    // Incompressible data is all literals, so the cap must hold for literals, not only for copies.
    let mut x = 7u32;
    let data: Vec<u8> = (0..20_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            // Sixteen symbols: Huffman-coded literals with few matches (random bytes would be
            // stored, and stored blocks have their own limit check).
            x.to_le_bytes()[0] >> 4
        })
        .collect();
    let packed = compress_to_vec(&data, 1);
    assert!(packed.len() < data.len(), "compressed, not stored");
    let out = inflate(&packed, 777);
    assert_eq!(out.problem, Some(Error::OutputLimit { limit: 777 }));
    assert_eq!(out.data, &data[..777]);
}

#[test]
fn stored_blocks_respect_the_limit_and_report_truncation() {
    let stream = [0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o'];
    let out = inflate(&stream, 3);
    assert_eq!(out.problem, Some(Error::OutputLimit { limit: 3 }));
    assert_eq!(out.data, b"hel");
    let out = inflate(&stream[..8], BIG);
    assert_eq!(out.problem, Some(Error::Truncated));
    assert_eq!(out.data, b"hel");
}

#[test]
fn an_unused_code_is_a_bad_symbol_not_truncation() {
    // Fixed block: length symbol 257, then distance code 30, which the fixed code never assigns,
    // followed by enough input that the lookahead is complete.
    let mut bits: Vec<u8> = vec![1, 1, 0];
    bits.extend([0, 0, 0, 0, 0, 0, 1]);
    bits.extend([1, 1, 1, 1, 0]);
    bits.extend([0; 32]);
    assert_eq!(inflate(&pack_bits(&bits), BIG).problem, Some(Error::BadSymbol));
}

#[test]
fn dynamic_headers_with_too_many_codes_are_refused() {
    // BFINAL=1, BTYPE=10, then HLIT, HDIST, HCLEN (5, 5, 4 bits, LSB first).
    let header = |hlit: u8, hdist: u8| {
        let mut bits: Vec<u8> = vec![1, 0, 1];
        bits.extend((0..5).map(|i| (hlit >> i) & 1));
        bits.extend((0..5).map(|i| (hdist >> i) & 1));
        bits.extend([0; 4]);
        bits.extend([0; 64]);
        pack_bits(&bits)
    };
    assert_eq!(
        inflate(&header(30, 0), BIG).problem,
        Some(Error::BadCodeLengths),
        "287 literal codes"
    );
    assert_eq!(
        inflate(&header(0, 30), BIG).problem,
        Some(Error::BadCodeLengths),
        "31 distance codes"
    );
    assert_ne!(
        inflate(&header(29, 29), BIG).problem,
        Some(Error::BadCodeLengths),
        "286 and 30 are allowed"
    );
}

#[test]
fn zlib_headers_need_every_check_to_pass() {
    let body = compress_to_vec(b"payload payload payload", 6);
    let with = |cmf: u8, flg: u8| {
        let mut v = vec![cmf, flg];
        v.extend_from_slice(&body);
        v
    };
    // A valid header: method 8, window 7, check bits right.
    assert_eq!(
        zlib(&with(0x78, 0x9c), BIG).problem,
        Some(Error::Truncated),
        "no checksum, but zlib"
    );
    // Method 8 but the check bits wrong: not a zlib header, so the raw attempt fails.
    assert_eq!(zlib(&with(0x78, 0x9d), BIG).problem, Some(Error::BadZlibHeader));
    // Check bits right but window 8 (CINFO > 7): not zlib.
    let cmf = 0x88u8;
    let flg = (0..=255u8)
        .find(|f| (u16::from(cmf) * 256 + u16::from(*f)) % 31 == 0 && f & 0x20 == 0)
        .unwrap();
    assert_eq!(zlib(&with(cmf, flg), BIG).problem, Some(Error::BadZlibHeader));
}

#[test]
fn every_error_has_a_message() {
    let errors = [
        Error::Truncated,
        Error::BadBlockType,
        Error::StoredLengthMismatch,
        Error::BadCodeLengths,
        Error::BadSymbol,
        Error::DistanceTooFar { distance: 9, available: 2 },
        Error::OutputLimit { limit: 5 },
        Error::AllocationFailed,
        Error::BadZlibHeader,
        Error::PresetDictionary,
        Error::ChecksumMismatch { expected: 1, computed: 2 },
    ];
    let messages: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len(), "each error says something different");
    assert!(messages.iter().all(|m| !m.is_empty()));
    assert!(Error::DistanceTooFar { distance: 9, available: 2 }.to_string().contains('9'));
}
