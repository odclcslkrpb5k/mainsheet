//! The JPEG 2000 suite of the `SerenityOS` project (tests/data/PROVENANCE): one picture, coded by
//! three encoders through the features of the standard. Every file that loses nothing must give it
//! exactly. Then what those files do when they are cut, damaged, or given less than they need.

mod support;

use mainsheet_jpx::{Colour, Error, Limits, decode_metered, probe};
use proptest::prelude::*;
use support::{LIMITS, SIDES, decode, read, side_by_side, suite};

/// The largest difference between two pictures.
fn furthest(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// The reference picture a file should give, and how far from it it may be.
#[expect(clippy::indexing_slicing, reason = "a test helper over four channels")]
fn reference(name: &str) -> Option<(Vec<u8>, u8)> {
    let whole = read("ref.rgba");
    let channels = |which: &[usize]| -> Vec<u8> {
        whole.as_chunks::<4>().0.iter().flat_map(|p| which.iter().map(|&c| p[c])).collect()
    };
    Some(match name {
        // Of other pictures, or in colours the suite has no reference in: the tests below.
        n if n.contains("small") || n.contains("buggie") || n.contains("solid-alpha") => {
            return None;
        }
        n if n.contains("-lab-") || n.contains("cmyk") || n.contains("indexed") => return None,
        n if n.contains("rgba-u4") => return None,
        n if n.contains("lossy") => (whole, 3),
        n if n.contains("bgra") => (channels(&[2, 1, 0, 3]), 0),
        n if n.contains("gray-alpha") => (read("ref.la"), 0),
        n if n.contains("gray") => (read("ref.la").into_iter().step_by(2).collect(), 0),
        // Without opacity: over a background, as the suite has it.
        n if n.contains("rgb-u8") => (read("ref.rgb"), 0),
        _ => (whole, 0),
    })
}

#[test]
fn every_file_gives_the_same_picture() {
    let (mut wrong, mut compared) = (Vec::new(), 0);
    for (name, data) in suite() {
        let image = match decode(&data, 0) {
            Ok(image) => image,
            Err(e) => {
                wrong.push(format!("{name}: {e}"));
                continue;
            }
        };
        if !image.complete {
            wrong.push(format!("{name}: not complete"));
        }
        let Some((picture, allowed)) = reference(&name) else { continue };
        compared += 1;
        assert_eq!((image.width, image.height), SIDES, "{name}");
        let off = furthest(&side_by_side(&image.components), &picture);
        if off > allowed {
            wrong.push(format!("{name}: a sample is {off} off"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(compared >= 37, "only {compared} files compared");
}

#[test]
fn colours_palettes_and_channels_are_read() {
    let cmyk = decode(&read("kakadu-lossless-cmyk-u8-prog1-layers1-res6.jp2"), 0).unwrap();
    assert_eq!(cmyk.colour, Colour::Cmyk);
    // The encoder was given the last three pixels inverted: PDFium sees them so too.
    let (ours, theirs) = (side_by_side(&cmyk.components), read("ref.cmyk"));
    let end = ours.len() - 12;
    assert_eq!(furthest(&ours[..end], &theirs[..end]), 0);
    assert!(ours[end..].iter().zip(&theirs[end..]).all(|(a, b)| *a == 255 - b));
    let icc = decode(&read("kakadu-lossless-gray-u8-prog1-layers1-res6-icc.jp2"), 0).unwrap();
    assert_eq!(icc.colour, Colour::Icc(1));
    let rgba = decode(&read("kakadu-lossless-rgba-u8-prog1-layers1-res6-mct.jp2"), 0).unwrap();
    assert_eq!(rgba.colour, Colour::Srgb);
    let opacity: Vec<u16> =
        rgba.channels.iter().filter(|c| c.kind == 1).map(|c| c.number).collect();
    assert_eq!(opacity, [3]);
    // The palette's own colours, looked up here.
    let indexed = decode(&read("openjpeg-lossless-indexed-u8-rgb-u8.jp2"), 0).unwrap();
    let palette = indexed.palette.unwrap();
    assert_eq!((palette.precisions.as_slice(), palette.map.len()), (&[8, 8, 8][..], 3));
    let colours: Vec<u8> = indexed.components[0]
        .samples
        .iter()
        .flat_map(|&n| palette.values.chunks(3).nth(n.into()).unwrap())
        .map(|&v| u8::try_from(v).unwrap())
        .collect();
    assert_eq!(furthest(&colours, &read("ref-indexed.rgb")), 0);
    // Four bits a sample are given as they are.
    let four = decode(&read("openjpeg-lossless-rgba-u4.jp2"), 0).unwrap();
    assert!(four.components.iter().all(|c| c.precision == 4 && c.samples.iter().all(|&v| v < 16)));
}

#[test]
fn a_reduced_image_is_the_whole_one_made_small() {
    let data = read("kakadu-lossless-rgb-u8-prog1-layers1-res6-mct.jp2");
    let info = probe(&data).unwrap();
    assert_eq!((info.width, info.height, info.components, info.reductions), (119, 101, 3, 5));
    let whole = decode(&data, 0).unwrap();
    let mut before = u64::MAX;
    for reduce in 1..=3u8 {
        let mut work = 0;
        let small = decode_metered(&data, reduce, LIMITS, &mut work).unwrap();
        let scale = 1u32 << reduce;
        assert_eq!((small.width, small.height), (119u32.div_ceil(scale), 101u32.div_ceil(scale)));
        assert!(small.complete && work < before, "{work} after {before}");
        before = work;
        // About as light over all, whatever was left out.
        let mean = |samples: &[u16]| {
            samples.iter().map(|&s| u64::from(s)).sum::<u64>()
                / u64::try_from(samples.len()).unwrap()
        };
        for (a, b) in small.components.iter().zip(&whole.components) {
            assert!(mean(&a.samples).abs_diff(mean(&b.samples)) < 12, "halved {reduce} times");
        }
    }
    assert!(matches!(decode(&data, 6), Err(Error::Unsupported(_))));
}

#[test]
fn a_file_cut_short_shows_what_it_has() {
    // By resolutions, so that half a file is a blurred picture; and by tiles.
    let data = read("kakadu-lossless-rgba-u8-prog1-layers1-res6-mct.jp2");
    let whole = side_by_side(&decode(&data, 0).unwrap().components);
    let cut = decode(&data[..data.len() / 2], 0).unwrap();
    assert!(!cut.complete);
    let mean_off = |a: &[u8], b: &[u8]| {
        let off: u64 = a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        off / u64::try_from(a.len()).unwrap()
    };
    let off = mean_off(&side_by_side(&cut.components), &whole);
    assert!(off < 20, "{off}");
    assert!(furthest(&side_by_side(&cut.components), &whole) > 0);
    let tiled = read("jasper-tile4x2-res5.jp2");
    let whole = side_by_side(&decode(&tiled, 0).unwrap().components);
    let cut = decode(&tiled[..tiled.len() * 3 / 4], 0).unwrap();
    assert!(!cut.complete);
    let first_row = &side_by_side(&cut.components)[..119 * 4];
    assert_eq!(furthest(first_row, &whole[..119 * 4]), 0);
    // Headers alone are no image.
    let start = data.windows(2).position(|w| w == [0xFF, 0x90]).unwrap();
    assert!(matches!(decode(&data[..start], 0), Err(Error::Corrupt(_))));
    assert!(!decode(&data[..start + 200], 0).unwrap().complete);
    assert!(matches!(decode(&data[..100], 0), Err(Error::Corrupt(_))));
    assert!(matches!(decode(&[], 0), Err(Error::Corrupt(_))));
}

#[test]
fn a_bare_codestream_and_one_in_odd_boxes_are_found() {
    let file = read("openjpeg-lossless-rgba-u8-TLM.jp2");
    let at = file.windows(4).position(|w| w == [0xFF, 0x4F, 0xFF, 0x51]).unwrap();
    let whole = decode(&file, 0).unwrap();
    let bare = decode(&file[at..], 0).unwrap();
    assert_eq!((bare.colour, &bare.components), (Colour::Unknown, &whole.components));
    let odd = [&b"\0\0\0\x05junk and more"[..], &file[at..]].concat();
    assert_eq!(decode(&odd, 0).unwrap().components, whole.components);
}

#[test]
fn limits_are_kept_before_anything_is_made() {
    let data = read("openjpeg-lossless-rgba-u8-TLM.jp2");
    let run = |limits: Limits, work: &mut u64| decode_metered(&data, 0, limits, work);
    let mut needed = 0;
    run(LIMITS, &mut needed).unwrap();
    let mut spent = 0;
    let half = Limits { max_work: needed / 2, ..LIMITS };
    assert_eq!(run(half, &mut spent), Err(Error::WorkLimit));
    assert!(spent > needed / 4 && spent < needed, "{spent} of {needed}");
    let few = Limits { max_samples: 119 * 101 * 4 - 1, ..LIMITS };
    assert_eq!(run(few, &mut 0), Err(Error::TooLarge));
    let small = Limits { max_bytes: 119 * 101 * 4 * 2, ..LIMITS };
    assert_eq!(run(small, &mut 0), Err(Error::TooLarge));
}

/// A codestream's main header, for an image of these sides with precincts and blocks as small as
/// they come, and then `body`.
fn tiny_precincts(width: u32, height: u32, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51, 0, 41, 0, 0];
    for n in [width, height, 0, 0, width, height, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    out.extend([0, 1, 7, 1, 1]);
    // One layer, no levels, blocks of 4 × 4, the 5-3 wavelet, precincts of one sample.
    out.extend([0xFF, 0x52, 0, 13, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0x00]);
    out.extend([0xFF, 0x5C, 0, 4, 0x40, 0x40]);
    out.extend([0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF, 0x93]);
    out.extend(body);
    out
}

#[test]
fn what_is_known_of_precincts_is_counted() {
    // A precinct for every sample, each with its own block and trees: a hundred bytes of file
    // that would have gigabytes laid out.
    let data = tiny_precincts(8000, 8000, &[0; 16]);
    let limits = Limits { max_bytes: 1 << 28, ..LIMITS };
    assert_eq!(decode_metered(&data, 0, limits, &mut 0), Err(Error::TooLarge));
    let small = decode(&tiny_precincts(16, 16, &[0; 256]), 0).unwrap();
    assert!(small.complete && small.components[0].samples.iter().all(|&s| s == 128));
}

#[test]
fn an_image_of_one_long_side_is_as_large_as_it_is() {
    for (w, h) in [(u32::MAX, 1), (1, u32::MAX), (u32::MAX, u32::MAX)] {
        assert_eq!(decode(&tiny_precincts(w, h, &[]), 0), Err(Error::TooLarge), "{w} x {h}");
    }
    assert!(matches!(decode(&tiny_precincts(0, 5, &[]), 0), Err(Error::Corrupt(_))));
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
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/jpx");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        // As the fuzz target reads them: how often to halve, then the file.
        let image = decode(&data[1..], data[0]).unwrap();
        assert!(image.complete, "{}", path.display());
        count += 1;
    }
    assert!(count >= 12, "only {count} seeds in {}", dir.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn damage_anywhere_is_safe(
        file in 0usize..50,
        spots in proptest::collection::vec((any::<proptest::sample::Index>(), any::<u8>()), 1..6),
        cut in any::<Option<proptest::sample::Index>>(),
        reduce in 0u8..4,
    ) {
        thread_local! {
            static SUITE: Vec<(String, Vec<u8>)> = suite();
        }
        let mut data = SUITE.with(|s| s[file % s.len()].1.clone());
        for (at, value) in spots {
            // Half of them among the headers, which are little of a file.
            let within = if value % 2 == 0 { data.len() } else { data.len().min(300) };
            data[at.index(within)] = value;
        }
        if let Some(cut) = cut {
            data.truncate(cut.index(data.len()));
        }
        // Several times what the largest file needs.
        let limits = Limits { max_samples: 1 << 20, max_bytes: 1 << 24, max_work: 1 << 26 };
        if let Ok(image) = decode_metered(&data, reduce, limits, &mut 0) {
            for c in &image.components {
                let count = usize::try_from(u64::from(c.width) * u64::from(c.height)).unwrap();
                prop_assert_eq!(c.samples.len(), count);
                prop_assert!(c.samples.iter().all(|&s| u32::from(s) < 1 << c.precision));
            }
        }
    }
}
