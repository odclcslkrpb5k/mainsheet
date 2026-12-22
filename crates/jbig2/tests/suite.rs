//! The JBIG2 suite of the `SerenityOS` project (tests/data/PROVENANCE): one picture, coded through
//! each feature of the standard in turn. Every file must give it, bit for bit. Then what those
//! files do when they are cut, damaged, or given less than they need.

mod support;

use mainsheet_jbig2::{Error, Limits, decode_metered, standard_tables_are_complete};
use proptest::prelude::*;
use support::{LIMITS, SIDES, decode, picture, read, suite};

fn pixels_differing(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(a, b)| (a ^ b).count_ones()).sum()
}

#[test]
fn every_file_gives_the_same_picture() {
    let picture = picture();
    let mut wrong = Vec::new();
    let files = suite();
    for (name, data) in &files {
        match decode(data) {
            Err(e) => wrong.push(format!("{name}: {e}")),
            Ok(image) if !image.complete => wrong.push(format!("{name}: not complete")),
            Ok(image) => {
                let differ = pixels_differing(&image.data, &picture);
                if differ > 0 || image.data.len() != picture.len() {
                    wrong.push(format!("{name}: {differ} pixels differ"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), files.len(), wrong.join("\n"));
    assert!(files.len() >= 116, "only {} files", files.len());
}

#[test]
fn the_standard_tables_are_complete_codes() {
    assert!(standard_tables_are_complete());
}

/// The length of `data`'s first segments, up to and with the page's information.
#[expect(clippy::indexing_slicing, reason = "a test helper over a known file")]
fn to_page(data: &[u8]) -> usize {
    let mut at = 0;
    loop {
        let (header, body) = support::header(data, at);
        let kind = data[at + 4] & 0x3F;
        at += header + body;
        if kind == 48 {
            return at;
        }
    }
}

#[test]
fn a_file_cut_short_shows_what_it_has() {
    // The plain generic region: its rows come in order.
    let (_, data) = suite().into_iter().find(|(name, _)| name == "bitmap.jbig2").unwrap();
    let whole = picture();
    let cut = decode(&data[..data.len() / 2]).unwrap();
    assert!(!cut.complete);
    let rows = whole.len() / 4;
    assert_eq!(pixels_differing(&cut.data[..rows], &whole[..rows]), 0);
    // Below, white: what was not there is not noise.
    assert!(cut.data[rows * 3..].iter().all(|&b| b == 0));
    // Nothing but the page's information is a blank page; less than that is none.
    let page = to_page(&data);
    assert!(decode(&data[..page]).unwrap().data.iter().all(|&b| b == 0));
    assert!(matches!(decode(&data[..page - 4]), Err(Error::Corrupt(_))));
    assert!(matches!(decode(&[]), Err(Error::Corrupt(_))));
}

#[test]
fn a_damaged_segment_costs_only_itself() {
    // The file whose picture comes in stripes, a region each: the first one's coding destroyed.
    let (_, mut data) =
        suite().into_iter().find(|(name, _)| name == "bitmap-stripe.jbig2").unwrap();
    let page = to_page(&data);
    let (header, _) = support::header(&data, page);
    // Past the region's information and flags, its adaptive pixels and coded data.
    data[page + header + 30..page + header + 60].fill(0);
    let image = decode(&data).unwrap();
    let whole = picture();
    let rows = whole.len() / 4;
    assert!(pixels_differing(&image.data[..rows], &whole[..rows]) > 0);
    assert_eq!(pixels_differing(&image.data[rows * 3..], &whole[rows * 3..]), 0);
}

#[test]
fn limits_are_kept_before_anything_is_made() {
    let (_, data) = suite().into_iter().find(|(name, _)| name == "bitmap-symbol.jbig2").unwrap();
    let run =
        |limits: Limits, work: &mut u64| decode_metered(&[], &data, SIDES.0, SIDES.1, limits, work);
    let mut needed = 0;
    run(LIMITS, &mut needed).unwrap();
    let mut spent = 0;
    let half = Limits { max_work: needed / 2, ..LIMITS };
    assert_eq!(run(half, &mut spent), Err(Error::WorkLimit));
    assert!(spent > needed / 4 && spent < needed, "{spent} of {needed}");
    let few = Limits { max_pixels: 1000, ..LIMITS };
    assert_eq!(run(few, &mut 0), Err(Error::TooLarge));
    // The page alone takes 20 000 bytes.
    let small = Limits { max_bytes: 21_000, ..LIMITS };
    assert_eq!(run(small, &mut 0), Err(Error::TooLarge));
}

#[test]
fn symbols_are_counted_however_small() {
    // The dictionary of 2^18 symbols, nearly all of them tiny: what holds them is most of what
    // they take.
    let (_, data) =
        suite().into_iter().find(|(name, _)| name == "bitmap-symbol-manysyms.jbig2").unwrap();
    let few = Limits { max_bytes: 8 << 20, ..LIMITS };
    assert_eq!(decode_metered(&[], &data, SIDES.0, SIDES.1, few, &mut 0), Err(Error::TooLarge));
}

#[test]
fn what_dictionaries_leave_is_counted() {
    // Dictionaries of no symbols, each of whose 29 bytes ask for its contexts to be kept: 64 KiB.
    let mut data = Vec::new();
    for number in 1..=200u32 {
        data.extend(number.to_be_bytes());
        // A symbol dictionary, of no other segment, on page 1, of 18 bytes.
        data.extend([0, 0, 1, 0, 0, 0, 18]);
        // Contexts retained; four adaptive pixels; none exported, none new.
        data.extend([2, 0, 3, 255, 253, 255, 2, 254, 254, 254, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    let few = Limits { max_bytes: 8 << 20, ..LIMITS };
    assert_eq!(decode_metered(&[], &data, 8, 8, few, &mut 0), Err(Error::TooLarge));
    // With room for them, all that is wrong is that there is no page.
    let enough = Limits { max_bytes: 16 << 20, ..LIMITS };
    let outcome = decode_metered(&[], &data, 8, 8, enough, &mut 0);
    assert!(matches!(outcome, Err(Error::Corrupt(_))), "{outcome:?}");
}

/// A segment of `kind` on page 1, referring to those of `refers`.
fn segment(number: u32, kind: u8, refers: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend([kind, u8::try_from(refers.len()).unwrap_or(7) << 5]);
    out.extend(refers);
    out.push(1);
    out.extend(u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    out.extend(data);
    out
}

#[test]
fn a_side_of_nothing_makes_the_other_no_cheaper() {
    let page = segment(0, 48, &[], &[0; 19]);
    let run = |segments: &[Vec<u8>]| {
        let data = [page.clone(), segments.concat()].concat();
        let limits = Limits { max_work: 1 << 23, ..LIMITS };
        decode_metered(&[], &data, 8, 8, limits, &mut 0)
    };
    // 2.4 billion pixels across and no rows (found by fuzzing): three working rows as wide.
    let wide = [0x90, 0, 0, 0, 0, 0, 0, 0];
    let region = [&wide[..], &[0; 9]].concat();
    let generic = [&region[..], &[0, 3, 255, 253, 255, 2, 254, 254, 254], &[0; 20]].concat();
    assert_eq!(run(&[segment(1, 38, &[], &generic)]), Err(Error::TooLarge));
    let fax = [&region[..], &[1], &[0; 20]].concat();
    assert_eq!(run(&[segment(1, 38, &[], &fax)]), Err(Error::TooLarge));
    let refined = [&region[..], &[1], &[0; 20]].concat();
    assert_eq!(run(&[segment(1, 42, &[], &refined)]), Err(Error::TooLarge));
    // One pattern, on a grid of no columns and 4 billion rows.
    let patterns = segment(1, 16, &[], &[&[0u8, 8, 8, 0, 0, 0, 0][..], &[0; 40]].concat());
    let small = [0, 0, 0, 8, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let tall = [0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let halftone = [&small[..], &[0], &tall, &[0; 20]].concat();
    assert_eq!(run(&[patterns, segment(2, 22, &[1], &halftone)]), Err(Error::WorkLimit));
}

#[test]
fn a_page_of_any_size_is_drawn_on_the_size_asked_for() {
    let (_, data) = suite().into_iter().find(|(name, _)| name == "bitmap.jbig2").unwrap();
    let whole = picture();
    let small = decode_metered(&[], &data, 80, 10, LIMITS, &mut 0).unwrap();
    assert_eq!((small.stride, small.data.len()), (10, 100));
    for (row, full) in small.data.chunks(10).zip(whole.chunks(50)) {
        assert_eq!(row, &full[..10]);
    }
    let none = decode_metered(&[], &data, 0, 0, LIMITS, &mut 0).unwrap();
    assert_eq!(none.data, []);
}

#[test]
fn shared_segments_can_come_apart() {
    // Everything before the page's information in the shared stream, as PDF has it.
    let (_, data) =
        suite().into_iter().find(|(name, _)| name == "bitmap-symbol-global.jbig2").unwrap();
    let (header, body) = support::header(&data, 0);
    let (globals, rest) = data.split_at(header + body);
    assert_eq!(globals[4] & 0x3F, 0, "a symbol dictionary comes first");
    let image = decode_metered(globals, rest, SIDES.0, SIDES.1, LIMITS, &mut 0).unwrap();
    assert!(image.complete && image.data == picture());
    // Without it the text has no symbols, and the page is still there.
    assert!(!decode(rest).unwrap().complete);
}

#[test]
fn every_error_has_a_message() {
    let errors = [
        Error::Corrupt("a"),
        Error::Unsupported("b"),
        Error::TooLarge,
        Error::WorkLimit,
        Error::OutOfMemory,
    ];
    let messages: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len());
}

#[test]
fn every_fuzz_seed_decodes() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/jbig2");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        // As the fuzz target reads them: the image's size, then how much is shared.
        let [w, h, g0, g1, rest @ ..] = &data[..] else { panic!("{}", path.display()) };
        let (globals, page) = rest.split_at(usize::from(u16::from_be_bytes([*g0, *g1])));
        let image =
            decode_metered(globals, page, u32::from(*w), u32::from(*h), LIMITS, &mut 0).unwrap();
        assert!(image.complete, "{}", path.display());
        count += 1;
    }
    assert!(count >= 12, "only {count} seeds in {}", dir.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn damage_anywhere_is_safe(
        file in 0usize..116,
        spots in proptest::collection::vec((any::<proptest::sample::Index>(), any::<u8>()), 1..6),
        cut in any::<Option<proptest::sample::Index>>(),
    ) {
        thread_local! {
            static SUITE: Vec<(String, Vec<u8>)> = suite();
        }
        let mut data = SUITE.with(|s| s[file % s.len()].1.clone());
        for (at, value) in spots {
            let at = at.index(data.len());
            data[at] = value;
        }
        if let Some(cut) = cut {
            data.truncate(cut.index(data.len()));
        }
        // Ten times what the largest file but one needs.
        let limits = Limits { max_pixels: 1 << 22, max_bytes: 1 << 24, max_work: 1 << 27 };
        let mut work = 0;
        if let Ok(image) = decode_metered(&[], &data, SIDES.0, SIDES.1, limits, &mut work) {
            prop_assert_eq!(image.data.len(), image.stride * 400);
        }
    }
}

/// `read` is what `picture` is made with; kept in use here for the file's own check.
#[test]
fn the_reference_picture_is_the_suites() {
    assert_eq!(read("bitmap.bmp").len(), 20_864);
    // The picture is neither blank nor noise: line art, about a fifteenth of it black.
    let black: u32 = picture().iter().map(|b| b.count_ones()).sum();
    assert!((5_000..20_000).contains(&black), "{black}");
}
