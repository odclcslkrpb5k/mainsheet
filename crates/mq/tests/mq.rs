//! The worked example of T.88 Annex H.2 (T.800's Annex C has the same decoder), and what is given
//! past the end of the data.

use mainsheet_mq::{Context, Decoder};

/// The test sequence as coded, and as it decodes, from H.2.
const CODED: [u8; 30] = [
    0x84, 0xC7, 0x3B, 0xFC, 0xE1, 0xA1, 0x43, 0x04, 0x02, 0x20, 0x00, 0x00, 0x41, 0x0D, 0xBB, 0x86,
    0xF4, 0x31, 0x7F, 0xFF, 0x88, 0xFF, 0x37, 0x47, 0x1A, 0xDB, 0x6A, 0xDF, 0xFF, 0xAC,
];
/// The same, decoded.
const PLAIN: [u8; 32] = [
    0x00, 0x02, 0x00, 0x51, 0x00, 0x00, 0x00, 0xC0, 0x03, 0x52, 0x87, 0x2A, 0xAA, 0xAA, 0xAA, 0xAA,
    0x82, 0xC0, 0x20, 0x00, 0xFC, 0xD7, 0x9E, 0xF6, 0xBF, 0x7F, 0xED, 0x90, 0x4F, 0x46, 0xA3, 0xBF,
];

#[test]
fn the_standards_example_decodes() {
    let (mut decoder, mut context) = (Decoder::new(&CODED), Context::default());
    for (n, &byte) in PLAIN.iter().enumerate() {
        let got = (0..8).fold(0, |b, _| b << 1 | decoder.bit(&mut context));
        assert_eq!(got, byte, "byte {n}");
    }
    assert!(!decoder.exhausted());
}

#[test]
fn it_says_when_the_data_is_over() {
    let (mut decoder, mut contexts) = (Decoder::new(&CODED[..4]), [0; 64]);
    let bits = (0..100_000).position(|n| {
        decoder.bit(&mut contexts[n % 64]);
        decoder.exhausted()
    });
    assert!(bits.is_some_and(|n| n > 32), "{bits:?}");
    // Any context at all, and no data at all.
    let mut decoder = Decoder::new(&[]);
    for state in 0..=255 {
        assert!(decoder.bit(&mut { state }) <= 1);
    }
}
