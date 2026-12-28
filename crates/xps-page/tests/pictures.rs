//! Pictures as they are drawn: their size by the resolution they state, their colours, and what is refused.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::{crc32, file};
use common::{MS, Parts, page};
use mainsheet_color::cmyk_bytes_to_rgb;
use mainsheet_color::icc::Profile;
use mainsheet_xps_page::{Document, Error, Features, Rendered, Viewport};

/// The page of `common::page`: 100 wide and 200 high, at one pixel a unit.
const WHOLE: Viewport = Viewport { x: 0, y: 0, width: 100, height: 200 };
const GREY_BOX: [u8; 3] = [0xD0; 3];
const WHITE: [u8; 3] = [255; 3];

static PHOTO: &[u8] = include_bytes!("../../../corpus/raster/jpeg/baseline.jpg");
static CUT_OFF: &[u8] = include_bytes!("../../../corpus/raster/jpeg/truncated.jpg");
/// 16 by 16 pixels of 200 cyan, 60 magenta, 30 yellow and 20 black.
static INK: &[u8] = include_bytes!("../../../corpus/raster/jpeg/cmyk.jpg");

/// A document whose page is painted all over with the picture `source`, one unit of it on each of the page.
fn document(source: &str, parts: &[(&str, &[u8])]) -> Vec<u8> {
    let brush = format!(
        "<ImageBrush ImageSource='{source}' Viewbox='0,0,100,200' Viewport='0,0,100,200' ViewboxUnits='Absolute' ViewportUnits='Absolute'/>"
    );
    let content = page(&format!(
        "<Path Data='M 0,0 H 100 V 200 H 0 z'><Path.Fill>{brush}</Path.Fill></Path>"
    ));
    let mut document = Parts::new(MS, &[&content]);
    document.others.extend(parts.iter().map(|(name, data)| file(name, data)));
    document.write()
}

fn draw(source: &str, parts: &[(&str, &[u8])]) -> Rendered {
    let data = document(source, parts);
    Document::open(&data).unwrap().render(0, 96.0, WHOLE).unwrap()
}

fn shown(name: &str, data: &[u8]) -> Rendered {
    draw(&format!("/{name}"), &[(name, data)])
}

fn colour(drawn: &Rendered, x: u32, y: u32) -> [u8; 3] {
    drawn.pixmap.pixel(x, y).unwrap().0
}

/// How far a picture reaches from the page's corner, and that nothing of it is missing.
fn extent(name: &str, data: &[u8]) -> (u32, u32) {
    let drawn = shown(name, data);
    assert_eq!(drawn.features, Features::default());
    let is_there = |x: u32, y: u32| colour(&drawn, x, y) != WHITE;
    (
        (0..100).take_while(|x| is_there(*x, 0)).count().try_into().unwrap(),
        (0..200).take_while(|y| is_there(0, *y)).count().try_into().unwrap(),
    )
}

fn chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let named = [&kind, data].concat();
    let length = u32::try_from(data.len()).unwrap().to_be_bytes();
    [&length[..], &named, &crc32(&named).to_be_bytes()].concat()
}

/// A PNG of `side` pixels each way, all `pixel`, whose samples of 8 bits are of this colour type.
fn png(side: u32, kind: u8, pixel: &[u8], more: &[Vec<u8>]) -> Vec<u8> {
    let count = usize::try_from(side).unwrap();
    let line = [&[0][..], &pixel.repeat(count)].concat();
    let samples = miniz_oxide::deflate::compress_to_vec_zlib(&line.repeat(count), 6);
    let sides = side.to_be_bytes();
    let header = [&sides[..], &sides, &[8, kind, 0, 0, 0]].concat();
    let front = [&b"\x89PNG\r\n\x1a\n"[..], &chunk(*b"IHDR", &header), &more.concat()].concat();
    [front, chunk(*b"IDAT", &samples), chunk(*b"IEND", &[])].concat()
}

/// The colour types of PNG used here.
const GREY: u8 = 0;
const RGB: u8 = 2;
const RGBA: u8 = 6;

fn density(per_metre: u32, unit: u8) -> Vec<u8> {
    let side = per_metre.to_be_bytes();
    chunk(*b"pHYs", &[&side[..], &side, &[unit]].concat())
}

/// An entry of a TIFF directory: tag, type and value. A resolution is so many dots.
#[derive(Clone, Copy)]
enum Entry {
    Short(u16, u16),
    Shorts(u16, [u16; 2]),
    /// Five times the same.
    Five(u16, u16),
    Long(u16, u32),
    Ratio(u16, u32),
}

/// Appends a directory to a TIFF, with `next` the place of the one after it; and says where it is.
fn directory(file: &mut Vec<u8>, entries: &[Entry], next: u32) -> u32 {
    let mut places = Vec::new();
    for entry in entries {
        places.push(u32::try_from(file.len()).unwrap());
        if let Entry::Five(_, value) = entry {
            file.extend(value.to_le_bytes().repeat(5));
        }
        if let Entry::Ratio(_, dots) = entry {
            file.extend(dots.to_le_bytes());
            file.extend(1u32.to_le_bytes());
        }
    }
    let start = u32::try_from(file.len()).unwrap();
    file.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
    for (entry, place) in entries.iter().zip(places) {
        // The types' numbers: 3 is a short, 4 a long, 5 a ratio.
        let (tag, kind, count, value): (_, u16, u32, _) = match *entry {
            Entry::Short(tag, value) => (tag, 3, 1, u32::from(value)),
            Entry::Shorts(tag, [first, second]) => {
                (tag, 3, 2, u32::from(first) | u32::from(second) << 16)
            }
            Entry::Five(tag, _) => (tag, 3, 5, place),
            Entry::Long(tag, value) => (tag, 4, 1, value),
            Entry::Ratio(tag, _) => (tag, 5, 1, place),
        };
        file.extend(tag.to_le_bytes());
        file.extend(kind.to_le_bytes());
        file.extend(count.to_le_bytes());
        file.extend(value.to_le_bytes());
    }
    file.extend(next.to_le_bytes());
    start
}

/// The front of a TIFF, whose first directory's place is still to be written, and then the samples.
fn tiff_front(samples: &[u8]) -> Vec<u8> {
    [b"II*\0\0\0\0\0", samples].concat()
}

/// A TIFF of `side` pixels each way, grey or grey with an opacity.
fn tiff(side: u16, pixel: &[u8], more: &[Entry]) -> Vec<u8> {
    let count = usize::from(side) * usize::from(side);
    let mut file = tiff_front(&pixel.repeat(count));
    let mut entries = grey(side, u16::try_from(pixel.len()).unwrap(), 8);
    entries.extend(more);
    let start = directory(&mut file, &entries, 0);
    file.get_mut(4..8).unwrap().copy_from_slice(&start.to_le_bytes());
    file
}

fn grey(side: u16, channels: u16, at: u32) -> Vec<Entry> {
    let bits = if channels == 1 { Entry::Short(258, 8) } else { Entry::Shorts(258, [8, 8]) };
    vec![
        Entry::Short(256, side),
        Entry::Short(257, side),
        bits,
        Entry::Short(259, 1),
        Entry::Short(262, 1),
        Entry::Long(273, at),
        Entry::Short(277, channels),
        Entry::Short(278, side),
        Entry::Long(279, u32::from(side) * u32::from(side) * u32::from(channels)),
    ]
}

/// Resolution both ways, and its unit.
fn dots(count: u32, unit: Option<u16>) -> Vec<Entry> {
    let mut entries = vec![Entry::Ratio(282, count), Entry::Ratio(283, count)];
    entries.extend(unit.map(|unit| Entry::Short(296, unit)));
    entries
}

/// A JPEG with this segment put at its front.
fn with_segment(jpeg: &[u8], marker: u8, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len() + 2).unwrap().to_be_bytes();
    let (start, rest) = jpeg.split_at(2);
    [start, &[0xFF, marker], &length, data, rest].concat()
}

fn jfif(count: u16, unit: u8) -> Vec<u8> {
    let side = count.to_be_bytes();
    [&b"JFIF\0\x01\x01"[..], &[unit], &side, &side, &[0, 0]].concat()
}

/// A profile whose lights are sRGB's or, `wide`, those of Adobe's larger space, with a plain power of 2.2 as its curve.
fn profile(is_wide: bool) -> Vec<u8> {
    let fixed = |v: f64| {
        // Numbers in 65536ths, all below 1.
        let whole = (0..=65_536i32).min_by_key(|n| (f64::from(*n) / 65_536.0 - v).abs().to_bits());
        whole.unwrap().to_be_bytes()
    };
    let xyz =
        |[x, y, z]: [f64; 3]| [&b"XYZ \0\0\0\0"[..], &fixed(x), &fixed(y), &fixed(z)].concat();
    let lights = if is_wide {
        [[0.6097, 0.3111, 0.0195], [0.2053, 0.6257, 0.0609], [0.1492, 0.0632, 0.7446]]
    } else {
        [[0.4361, 0.2225, 0.0139], [0.3851, 0.7169, 0.0971], [0.1431, 0.0606, 0.7142]]
    };
    // 2.2 in 256ths.
    let curve = [&b"curv\0\0\0\0\0\0\0\x01"[..], &563u16.to_be_bytes(), &[0, 0]].concat();
    let names = [b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC"];
    let bodies: Vec<Vec<u8>> =
        lights.into_iter().map(xyz).chain([curve.clone(), curve.clone(), curve]).collect();
    let mut table = u32::try_from(names.len()).unwrap().to_be_bytes().to_vec();
    let mut at = 128 + 4 + 12 * names.len();
    for (name, body) in names.iter().zip(&bodies) {
        table.extend(*name);
        table.extend(u32::try_from(at).unwrap().to_be_bytes());
        table.extend(u32::try_from(body.len()).unwrap().to_be_bytes());
        at += body.len();
    }
    let mut header = u32::try_from(at).unwrap().to_be_bytes().to_vec();
    header.extend(b"\0\0\0\0\x02\0\0\0mntrRGB XYZ ");
    header.resize(36, 0);
    header.extend(b"acsp");
    header.resize(128, 0);
    [header, table, bodies.concat()].concat()
}

/// `profile` as PNG packs it.
fn embedded(profile: &[u8]) -> Vec<u8> {
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(profile, 6);
    chunk(*b"iCCP", &[&b"p\0\0"[..], &packed].concat())
}

#[test]
fn a_picture_is_as_large_as_its_resolution_says() {
    let of = |more: &[Vec<u8>]| extent("i.png", &png(40, GREY, &[90], more));
    assert_eq!(of(&[]), (40, 40));
    // 7559 to the metre are 192 to the inch: twice as many as there are units.
    assert_eq!(of(&[density(7559, 1)]), (20, 20));
    // Without a unit it says how wide a pixel is for its height, and no more.
    assert_eq!(of(&[density(7559, 0)]), (40, 40));

    let of = |more: &[Entry]| extent("i.tif", &tiff(40, &[90], more));
    assert_eq!(of(&[]), (40, 40));
    assert_eq!(of(&dots(192, Some(2))), (20, 20));
    assert_eq!(of(&dots(192, None)), (20, 20));
    // No unit counts as inches (M2.26).
    assert_eq!(of(&dots(192, Some(1))), (20, 20));
    // 48 to the centimetre are 121.92 to the inch.
    let (wide, high) = of(&dots(48, Some(3)));
    assert!((31..=32).contains(&wide) && wide == high, "{wide} {high}");
}

#[test]
fn of_two_resolutions_exif_counts() {
    let of = |jpeg: &[u8]| extent("i.jpg", jpeg);
    assert_eq!(of(INK), (16, 16));
    let plain = with_segment(INK, 0xE0, &jfif(48, 1));
    assert_eq!(of(&plain), (32, 32));
    assert_eq!(of(&with_segment(INK, 0xE0, &jfif(48, 0))), (16, 16));
    // 48 dots to the centimetre.
    let (wide, _) = of(&with_segment(INK, 0xE0, &jfif(48, 2)));
    assert!((12..=13).contains(&wide), "{wide}");
    let exif = |entries: &[Entry]| {
        let mut file = tiff_front(&[]);
        let start = directory(&mut file, entries, 0);
        file.get_mut(4..8).unwrap().copy_from_slice(&start.to_le_bytes());
        [&b"Exif\0\0"[..], &file].concat()
    };
    assert_eq!(of(&with_segment(&plain, 0xE1, &exif(&dots(24, Some(2))))), (64, 64));
    // One that says nothing of it leaves it to the other.
    assert_eq!(of(&with_segment(&plain, 0xE1, &exif(&[Entry::Short(274, 1)]))), (32, 32));
}

#[test]
fn samples_of_every_kind_are_shown() {
    let of = |name: &str, data: &[u8]| {
        let drawn = shown(name, data);
        assert_eq!(drawn.features, Features::default());
        colour(&drawn, 5, 5)
    };
    assert_eq!(of("i.png", &png(9, GREY, &[90], &[])), [90; 3]);
    assert_eq!(of("i.png", &png(9, RGB, &[1, 2, 3], &[])), [1, 2, 3]);
    // A fifth of black on white.
    assert_eq!(of("i.png", &png(9, RGBA, &[0, 0, 0, 51], &[])), [204; 3]);
    assert_eq!(of("i.tif", &tiff(9, &[90], &[])), [90; 3]);
    // The opacity is given with the colours not multiplied by it (2), or multiplied (1), or is something else (0).
    let half = |extra: u16| of("i.tif", &tiff(9, &[102, 51], &[Entry::Short(338, extra)]));
    assert_eq!(half(2), [224; 3]);
    assert_eq!(of("i.tif", &tiff(9, &[20, 51], &[Entry::Short(338, 1)])), [224; 3]);
    assert_eq!(half(0), [102; 3]);
    // And where the file does not say what it is, it is none (S2.11).
    assert_eq!(of("i.tif", &tiff(9, &[102, 51], &[])), [102; 3]);
    // Ink with an opacity beside it: a fifth of black.
    let ink_with = |extra: Option<u16>| {
        let mut file = tiff_front(&[0, 0, 0, 255, 51].repeat(81));
        let mut entries: Vec<Entry> = grey(9, 5, 8)
            .into_iter()
            .map(|entry| match entry {
                Entry::Shorts(tag, _) => Entry::Five(tag, 8),
                // What its samples are: ink.
                Entry::Short(262, _) => Entry::Short(262, 5),
                Entry::Short(..) | Entry::Five(..) | Entry::Long(..) | Entry::Ratio(..) => entry,
            })
            .collect();
        entries.extend(extra.map(|extra| Entry::Short(338, extra)));
        let start = directory(&mut file, &entries, 0);
        file.get_mut(4..8).unwrap().copy_from_slice(&start.to_le_bytes());
        of("i.tif", &file)
    };
    let black = cmyk_bytes_to_rgb(0, 0, 0, 255);
    assert_eq!(ink_with(None), black);
    assert_eq!(ink_with(Some(0)), black);
    let seen = black.map(|v| 204 + (v + 2) / 5);
    let found = ink_with(Some(2));
    assert!(found.iter().zip(seen).all(|(a, b)| a.abs_diff(b) <= 1), "{found:?} {seen:?}");
    // Ink, written the other way round, as Adobe's mark says.
    let ink = of("i.jpg", INK);
    let told = cmyk_bytes_to_rgb(200, 60, 30, 20);
    assert!(ink.iter().zip(told).all(|(a, b)| a.abs_diff(b) <= 4), "{ink:?} {told:?}");
}

#[test]
fn colours_go_by_the_profile_beside_a_picture_and_then_by_the_one_within() {
    let pixel = [200, 100, 50];
    let (wide, usual) = (profile(true), profile(false));
    let by = |profile: &[u8]| Profile::parse(profile).unwrap().to_srgb(&pixel);
    let near = |drawn: &Rendered, wanted: [u8; 3]| {
        let found = colour(drawn, 5, 5);
        assert!(found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1), "{found:?} {wanted:?}");
    };
    assert!(by(&wide).iter().zip(by(&usual)).any(|(a, b)| a.abs_diff(b) > 8));
    let within = png(9, RGB, &pixel, &[embedded(&wide)]);
    let drawn = shown("i.png", &within);
    near(&drawn, by(&wide));
    assert!(!drawn.features.special_colour);
    // The one beside it goes first.
    let source = "{ColorConvertedBitmap /i.png /p.icc}";
    let drawn = draw(source, &[("i.png", &within), ("p.icc", &usual)]);
    near(&drawn, by(&usual));
    assert!(!drawn.features.special_colour);
    // One that cannot be used, or is not there, leaves it to the one within, and that is told.
    for parts in [&[("i.png", &within[..]), ("p.icc", b"no profile")][..], &[("i.png", &within)]] {
        let drawn = draw(source, parts);
        near(&drawn, by(&wide));
        assert!(drawn.features.special_colour);
    }
    // Nor can one whose type says that it is something else.
    let drawn =
        draw("{ColorConvertedBitmap /i.png /p.wdp}", &[("i.png", &within), ("p.wdp", &usual)]);
    near(&drawn, by(&wide));
    assert!(drawn.features.special_colour);
    // With none that can be used the colours are taken as they are.
    let drawn = shown("i.png", &png(9, RGB, &pixel, &[embedded(b"no profile")]));
    near(&drawn, pixel);
    assert!(drawn.features.special_colour);
    // One for colours is none for greys.
    let drawn = shown("i.png", &png(9, GREY, &[90], &[embedded(&wide)]));
    near(&drawn, [90; 3]);
    assert!(drawn.features.special_colour);
}

#[test]
fn of_a_tiff_only_the_first_directory_counts() {
    // The first says that it is a small copy of another, and the second is the other: most readers of TIFF show that.
    let (small, large) = ([90u8; 81], [10u8; 81]);
    let mut file = tiff_front(&[small, large].concat());
    let second = directory(&mut file, &grey(9, 1, 8 + 81), 0);
    let mut entries = vec![Entry::Long(254, 1)];
    entries.extend(grey(9, 1, 8));
    let first = directory(&mut file, &entries, second);
    file.get_mut(4..8).unwrap().copy_from_slice(&first.to_le_bytes());
    assert_eq!(colour(&shown("i.tif", &file), 5, 5), [90; 3]);
}

#[test]
fn a_picture_that_cannot_be_shown_is_a_grey_box_and_is_named() {
    let small = png(9, GREY, &[90], &[]);
    let is_box = |drawn: &Rendered| {
        // All that it would have painted is grey, for nobody knows how large it is.
        assert_eq!(colour(drawn, 99, 199), GREY_BOX);
        assert_eq!(colour(drawn, 0, 0), GREY_BOX);
    };
    let broken = Features { image: true, ..Features::default() };
    // A kind that is not what the package says: another reader may go by either. Then one cut off, none, and none at all.
    for (name, data) in [
        ("i.jpg", &small[..]),
        ("i.tif", &small),
        ("i.png", PHOTO),
        ("i.jpg", CUT_OFF),
        ("i.png", b"\x89PNG\r\n\x1a\n"),
        ("i.tif", b"II*\0\xFF\xFF\xFF\xFF"),
        ("i.icc", &small),
    ] {
        let drawn = shown(name, data);
        is_box(&drawn);
        assert_eq!(drawn.features, broken, "{name}");
    }
    let drawn = draw("/nothing.png", &[]);
    is_box(&drawn);
    assert_eq!(drawn.features, broken);
    // JPEG XR is known, and not read.
    let drawn = shown("i.wdp", b"II\xBC\x01");
    is_box(&drawn);
    assert_eq!(drawn.features, Features { jpeg_xr: true, ..Features::default() });
}

#[test]
fn a_photo_first_seen_small_is_sharp_when_it_is_seen_large() {
    let data = document("/i.jpg", &[("i.jpg", PHOTO)]);
    let at = |document: &Document<'_>, dpi: f64| {
        document.render(0, dpi, WHOLE).unwrap().pixmap.data().to_vec()
    };
    let large = at(&Document::open(&data).unwrap(), 96.0);
    let both = Document::open(&data).unwrap();
    // At a tenth of its size it is decoded at two eighths of it.
    assert_ne!(at(&both, 9.6), large);
    assert_eq!(at(&both, 96.0), large);
    // And small once more: from what is known.
    assert_eq!(at(&both, 96.0), large);
}

#[test]
fn decoding_is_paid_for() {
    // Four million pixels in four thousand bytes.
    let data = document("/i.png", &[("i.png", &png(2000, GREY, &[90], &[]))]);
    let little = Viewport { x: 0, y: 0, width: 10, height: 10 };
    let within = |work| Document::open(&data).unwrap().render_within(0, 96.0, little, work);
    assert_eq!(within(1 << 16).map(|drawn| drawn.work), Err(Error::Exhausted));
    assert!(within(1 << 26).unwrap().work > 4_000_000);
}
