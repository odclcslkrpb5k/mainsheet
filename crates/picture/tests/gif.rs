//! GIF pictures: the first image of a file, in its place.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_picture::{Error, gif, size};
use mainsheet_raster::Budget;

/// More work than any of these pictures takes.
const PLENTY: u64 = 1 << 30;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

/// An image block of these colours (0 red, 1 blue) at a place, packed without packing anything.
fn image((left, top, width, height): (u8, u8, u8, u8), colours: &[u8]) -> Vec<u8> {
    // Codes of 3 bits: two colours that do not exist, 4 begins anew, 5 ends. After two colours the codes would grow longer.
    let mut codes = vec![];
    for two in colours.chunks(2) {
        codes.push(4);
        codes.extend(two);
    }
    codes.push(5);
    let bits: Vec<u8> = codes.iter().flat_map(|code| (0..3).map(move |n| code >> n & 1)).collect();
    let bytes: Vec<u8> =
        bits.chunks(8).map(|byte| byte.iter().rev().fold(0, |all, bit| all << 1 | bit)).collect();
    let mut out = vec![b',', left, 0, top, 0, width, 0, height, 0, 0, 2];
    out.push(u8::try_from(bytes.len()).unwrap());
    out.extend(bytes);
    out.push(0);
    out
}

/// A file of a screen of this size, with what is in it behind its two colours.
fn file((width, height): (u8, u8), blocks: &[Vec<u8>]) -> Vec<u8> {
    // (0x80: two colours for all images.)
    let head = [&b"GIF89a"[..], &[width, 0, height, 0, 0x80, 0, 0], &[255, 0, 0, 0, 0, 255]];
    [head.concat(), blocks.concat(), vec![b';']].concat()
}

fn pixels(data: &[u8]) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let decoded = gif(data, &mut Budget::new(PLENTY)).unwrap()?;
    assert_eq!((decoded.channels, decoded.has_opacity), (4, true));
    Some((decoded.width, decoded.height, decoded.data.as_chunks::<4>().0.to_vec()))
}

#[test]
fn the_first_image_is_shown_in_its_place() {
    let all = file((2, 2), &[image((0, 0, 2, 2), &[0, 1, 1, 0]), image((0, 0, 2, 2), &[0; 4])]);
    assert_eq!(pixels(&all), Some((2, 2, vec![RED, BLUE, BLUE, RED])));
    assert_eq!(size(&all, &mut Budget::new(PLENTY)), Ok(Some((2, 2))));
    let small = file((3, 2), &[image((1, 1, 1, 1), &[1])]);
    assert_eq!(pixels(&small), Some((3, 2, vec![CLEAR, CLEAR, CLEAR, CLEAR, BLUE, CLEAR])));
    // What lies beside the ground is cut off, or all of it.
    let over = file((2, 2), &[image((1, 1, 2, 2), &[0, 1, 1, 1])]);
    assert_eq!(pixels(&over), Some((2, 2, vec![CLEAR, CLEAR, CLEAR, RED])));
    let beside = file((1, 1), &[image((5, 0, 1, 1), &[0])]);
    assert_eq!(pixels(&beside), Some((1, 1, vec![CLEAR])));
}

#[test]
fn what_is_not_there_is_clear_or_nothing() {
    // (Two of its four pixels; the rest were never said.)
    let short = file((2, 2), &[image((0, 0, 2, 2), &[0, 1])]);
    assert_eq!(pixels(&short), Some((2, 2, vec![RED, BLUE, CLEAR, CLEAR])));
    for none in [file((2, 2), &[]), b"GIF89a".to_vec(), file((2, 2), &[image((0, 0, 0, 2), &[])])] {
        assert_eq!(pixels(&none), None);
    }
}

#[test]
fn decoding_is_paid_for() {
    let data = file((20, 20), &[image((0, 0, 20, 20), &[0; 100])]);
    let mut budget = Budget::new(PLENTY);
    gif(&data, &mut budget).unwrap();
    let cost = PLENTY - budget.remaining();
    assert!(cost > 400, "{cost}");
    assert_eq!(gif(&data, &mut Budget::new(cost / 2)).unwrap_err(), Error::Exhausted);
    // One on a large ground pays for that.
    let mut budget = Budget::new(PLENTY);
    gif(&file((250, 250), &[image((0, 0, 1, 1), &[0])]), &mut budget).unwrap();
    assert!(PLENTY - budget.remaining() > 250 * 250 * 4);
}
