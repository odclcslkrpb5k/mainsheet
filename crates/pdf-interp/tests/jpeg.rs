//! JPEG images (`DCTDecode`, ISO 32000-2 §7.4.8): drawn from paranoid-jpeg's samples at the
//! DCT scale they are drawn at, with PDF's rules for the colour transform, damage, masks and
//! cost.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use paranoid_jpeg::{Limits, Scale, Transform};
use support::{document, render, stream};

static BASELINE: &[u8] = include_bytes!("../../../corpus/raster/jpeg/baseline.jpg");
static PROGRESSIVE: &[u8] = include_bytes!("../../../corpus/raster/jpeg/progressive.jpg");
static GREY: &[u8] = include_bytes!("../../../corpus/raster/jpeg/grey.jpg");
static RGB: &[u8] = include_bytes!("../../../corpus/raster/jpeg/rgb.jpg");
static CMYK: &[u8] = include_bytes!("../../../corpus/raster/jpeg/cmyk.jpg");
static TRUNCATED: &[u8] = include_bytes!("../../../corpus/raster/jpeg/truncated.jpg");
static MASK: &[u8] = include_bytes!("../../../corpus/raster/jpeg/mask.jpg");

/// The frame of the photo fixtures.
const W: u32 = 500;
const H: u32 = 282;

/// A page drawing JPEG object 5 (`data`, with dictionary entries `dict`) over `w × h` points at
/// the page's bottom left, `times` times.
fn page(data: &[u8], dict: &str, w: u32, h: u32, more: &[Vec<u8>], times: usize) -> Rendered {
    let content = format!("q {w} 0 0 {h} 0 0 cm /I Do Q ").repeat(times);
    let mut objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {W} /Height {H} /BitsPerComponent 8 /Filter /DCTDecode {dict}"
        ),
        data,
    )];
    objects.extend(more.iter().cloned());
    render(
        &document(content.as_bytes(), "<< /XObject << /I 5 0 R >> >>", &objects),
        &Options::default(),
    )
}

/// paranoid-jpeg's own decode of `data` at `scale`, as RGB.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn reference(data: &[u8], scale: Scale, transform: Transform) -> (u32, Vec<u8>) {
    let image = paranoid_jpeg::decode(data, scale, transform, false, Limits::default()).unwrap();
    (image.raster.size().width(), image.raster.into_samples())
}

/// The drawn pixel at device `(x, y)`, and the reference's pixel there.
#[expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test helper: a failure is a test failure"
)]
fn pair(r: &Rendered, h: u32, reference: &(u32, Vec<u8>), x: u32, y: u32) -> ([u8; 3], [u8; 3]) {
    let drawn = r.pixmap.pixel(x, 792 - h + y).unwrap().0;
    let at = usize::try_from((y * reference.0 + x) * 3).unwrap();
    (drawn, reference.1[at..at + 3].try_into().unwrap())
}

const SPOTS: [(u32, u32); 5] = [(0, 0), (37, 101), (120, 60), (200, 130), (249, 140)];

#[test]
fn a_jpeg_drawn_at_its_size_shows_its_samples() {
    let r = page(BASELINE, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert!(r.features.is_empty(), "{}", r.features);
    let full = reference(BASELINE, Scale::Full, Transform::Auto);
    for (x, y) in SPOTS.iter().map(|&(x, y)| (x * 2, y * 2)) {
        let (drawn, expected) = pair(&r, H, &full, x, y);
        assert_eq!(drawn, expected, "({x}, {y})");
    }
}

#[test]
fn a_jpeg_drawn_at_half_its_size_is_decoded_at_half_scale() {
    for data in [BASELINE, PROGRESSIVE] {
        let r = page(data, "/ColorSpace /DeviceRGB", W / 2, H / 2, &[], 1);
        let half = reference(data, Scale::Half, Transform::Auto);
        for &(x, y) in &SPOTS {
            let (drawn, expected) = pair(&r, H / 2, &half, x, y);
            assert_eq!(drawn, expected, "({x}, {y})");
        }
    }
}

#[test]
fn colour_transform_zero_shows_the_components_as_coded() {
    let r =
        page(BASELINE, "/ColorSpace /DeviceRGB /DecodeParms << /ColorTransform 0 >>", W, H, &[], 1);
    let raw = reference(BASELINE, Scale::Full, Transform::None);
    let (drawn, expected) = pair(&r, H, &raw, 200, 100);
    assert_eq!(drawn, expected);
}

#[test]
fn an_adobe_marker_decides_the_transform_over_colour_transform() {
    // RGB data marked by Adobe as untransformed: /ColorTransform 1 does not override it
    // (ISO 32000-2 §7.4.8, as MuPDF reads it).
    let r = page(RGB, "/ColorSpace /DeviceRGB /DecodeParms << /ColorTransform 1 >>", W, H, &[], 1);
    let raw = reference(RGB, Scale::Full, Transform::None);
    let (drawn, expected) = pair(&r, H, &raw, 200, 100);
    assert_eq!(drawn, expected);
}

#[test]
fn an_adobe_marker_decides_for_four_colours_and_for_a_transform_too() {
    // Three components marked as untransformed are RGB by a rule of their own: these two only the marker decides.
    let marker =
        |flag: u8| [b"\xff\xee\x00\x0eAdobe\x00\x64\x00\x00\x00\x00", [flag].as_slice()].concat();
    let shown = |data: &[u8], dict: &str| {
        let r = page(data, &format!("/ColorSpace {dict}"), W, H, &[], 1);
        SPOTS.map(|(x, y)| r.pixmap.pixel(x, 792 - H + y).unwrap().0)
    };
    let no = "/DecodeParms << /ColorTransform 0 >>";
    let yes = "/DecodeParms << /ColorTransform 1 >>";
    let at = CMYK.windows(2).position(|w| w == [0xff, 0xee]).unwrap();
    assert_eq!(CMYK[at..at + 16], marker(0));
    let mut transformed = CMYK.to_vec();
    transformed[at + 15] = 2;
    let four = shown(CMYK, "/DeviceCMYK");
    assert_eq!(shown(CMYK, &format!("/DeviceCMYK {yes}")), four);
    let other = shown(&transformed, "/DeviceCMYK");
    assert_ne!(other, four);
    assert_eq!(shown(&transformed, &format!("/DeviceCMYK {no}")), other);
    // The photo, which is transformed, marked so after its first two bytes.
    let (start, rest) = BASELINE.split_at(2);
    let photo = [start, &marker(1), rest].concat();
    let whole = shown(BASELINE, "/DeviceRGB");
    assert_eq!(shown(&photo, &format!("/DeviceRGB {no}")), whole);
    assert_ne!(shown(BASELINE, &format!("/DeviceRGB {no}")), whole);
}

#[test]
fn components_called_r_g_and_b_are_that_without_a_marker() {
    // The Adobe segment goes (its marker, and its length), and the components get their names: in the
    // frame after its six bytes, three bytes each; in the scan after its count, two bytes each.
    let find = |data: &[u8], marker: u8| data.windows(2).position(|w| w == [0xff, marker]).unwrap();
    let mut data = RGB.to_vec();
    let adobe = find(&data, 0xee);
    let len = usize::from(u16::from_be_bytes([data[adobe + 2], data[adobe + 3]]));
    data.drain(adobe..adobe + 2 + len);
    let (frame, scan) = (find(&data, 0xc0), find(&data, 0xda));
    for (i, name) in b"RGB".iter().enumerate() {
        data[frame + 10 + 3 * i] = *name;
        data[scan + 5 + 2 * i] = *name;
    }
    let raw = reference(RGB, Scale::Full, Transform::None);
    for dict in ["", "/DecodeParms << /ColorTransform 1 >>"] {
        let r = page(&data, &format!("/ColorSpace /DeviceRGB {dict}"), W, H, &[], 1);
        let (drawn, expected) = pair(&r, H, &raw, 200, 100);
        assert_eq!(drawn, expected, "{dict}");
    }
}

#[test]
fn a_viewport_of_a_page_with_a_jpeg_is_exactly_that_part_of_the_whole() {
    // Drawn 2.08 times enlarged: sample positions step in MuPDF's fixed point, so where the
    // stepping starts must not depend on what is visible.
    let mut objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {W} /Height {H} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode"
        ),
        BASELINE,
    )];
    objects.truncate(1);
    let bytes =
        document(b"q 1041 0 0 587 10.4 20.6 cm /I Do Q", "<< /XObject << /I 5 0 R >> >>", &objects);
    let doc = mainsheet_pdf_syntax::Document::open(&bytes, mainsheet_pdf_syntax::Limits::default())
        .unwrap();
    let pages = doc.pages().unwrap();
    let whole = mainsheet_pdf_interp::render_page(&doc, &pages[0], &Options::default()).unwrap();
    let viewport = mainsheet_pdf_interp::Viewport { x: 333, y: 377, width: 211, height: 97 };
    let part = mainsheet_pdf_interp::render_page(
        &doc,
        &pages[0],
        &Options { viewport: Some(viewport), ..Options::default() },
    )
    .unwrap();
    for y in 0..viewport.height {
        for x in 0..viewport.width {
            assert_eq!(
                part.pixmap.pixel(x, y).unwrap(),
                whole.pixmap.pixel(viewport.x + x, viewport.y + y).unwrap(),
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn a_progressive_jpeg_too_large_to_hold_is_refused_before_allocating() {
    // The progressive photo claiming 8192 × 8192: its coefficients alone would be 384 MiB at
    // any scale. Refused, named as an image not drawn, and quickly (nothing was decoded).
    let mut huge = PROGRESSIVE.to_vec();
    let sof = (2..huge.len() - 1).find(|&i| huge[i] == 0xFF && huge[i + 1] == 0xC2).unwrap();
    huge[sof + 5..sof + 9].copy_from_slice(&[0x20, 0x00, 0x20, 0x00]);
    let r = page(&huge, "/ColorSpace /DeviceRGB", 300, 300, &[], 1);
    assert!(r.features.contains(Feature::Image), "{}", r.features);
    assert!(r.work < 1 << 22, "{}", r.work);
}

#[test]
fn a_truncated_jpeg_draws_what_it_has_and_is_named() {
    let r = page(TRUNCATED, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    let full = reference(BASELINE, Scale::Full, Transform::Auto);
    let (drawn, expected) = pair(&r, H, &full, 10, 10);
    assert_eq!(drawn, expected);
}

#[test]
fn a_jpeg_corrupted_partway_draws_what_decodes_and_is_named() {
    // Runs of ones, which no Huffman table codes, halfway through the scan's data.
    let mut broken = BASELINE.to_vec();
    let half = broken.len() / 2;
    broken[half..half + 16].fill(0xFE);
    let r = page(&broken, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    let full = reference(BASELINE, Scale::Full, Transform::Auto);
    let (drawn, expected) = pair(&r, H, &full, 10, 10);
    assert_eq!(drawn, expected);
}

#[test]
fn the_jpegs_components_win_over_a_colour_space_that_disagrees() {
    let r = page(GREY, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    let [red, green, blue] = r.pixmap.pixel(100, 792 - 100).unwrap().0;
    assert!(red == green && green == blue);
}

#[test]
fn a_jpeg_soft_mask_gives_the_image_its_opacity() {
    let mask = stream(
        "/Type /XObject /Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /DCTDecode",
        MASK,
    );
    let r = page(BASELINE, "/ColorSpace /DeviceRGB /SMask 6 0 R", W, H, &[mask], 1);
    assert!(r.features.is_empty(), "{}", r.features);
    let opaque = page(BASELINE, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert_ne!(r.pixmap.data(), opaque.pixmap.data());
}

#[test]
fn a_jpeg_drawn_again_at_the_same_scale_is_decoded_once() {
    let once = page(BASELINE, "/ColorSpace /DeviceRGB", W, H, &[], 1).work;
    let twice = page(BASELINE, "/ColorSpace /DeviceRGB", W, H, &[], 2).work;
    let decode = u64::try_from(BASELINE.len()).unwrap() * 8;
    assert!(twice - once < once - decode, "once {once}, twice {twice}");
}

#[test]
fn scans_repeated_to_waste_time_are_paid_for() {
    // The progressive photo with its first scan repeated 20 000 times: each repeat visits every
    // block for a few bytes. The page's budget pays for the visits; the render stays within it.
    let start = (2..PROGRESSIVE.len() - 1)
        .find(|&i| PROGRESSIVE[i] == 0xFF && PROGRESSIVE[i + 1] == 0xDA)
        .unwrap();
    let header = usize::from(u16::from_be_bytes([PROGRESSIVE[start + 2], PROGRESSIVE[start + 3]]));
    let mut end = start + 2 + header;
    while !(PROGRESSIVE[end] == 0xFF
        && PROGRESSIVE[end + 1] != 0
        && !(0xD0..=0xD7).contains(&PROGRESSIVE[end + 1]))
    {
        end += 1;
    }
    let mut hostile = PROGRESSIVE[..end].to_vec();
    for _ in 0..20_000 {
        hostile.extend_from_slice(&PROGRESSIVE[start..end]);
    }
    hostile.extend_from_slice(&PROGRESSIVE[end..]);
    let options = Options::default();
    let r = page(&hostile, "/ColorSpace /DeviceRGB", W, H, &[], 1);
    let budget = options.budget + 612 * 792 * options.budget_per_pixel;
    assert!(r.work <= budget, "{} > {budget}", r.work);
    assert!(
        r.features.contains(Feature::Damaged) || r.features.contains(Feature::Exhausted),
        "{}",
        r.features
    );
}

/// The progressive photo's frame and tables, then `n` AC scans of the luma component, each
/// 13 bytes: an end-of-band run of 32 767 blocks (one symbol, EOB14, from a table added for
/// it) that visits every one of its 2268 blocks.
#[expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "a test helper over a known fixture"
)]
fn eob_scans(n: usize) -> Vec<u8> {
    let first_scan = (2..PROGRESSIVE.len() - 1)
        .find(|&i| PROGRESSIVE[i] == 0xFF && PROGRESSIVE[i + 1] == 0xDA)
        .unwrap();
    let mut out = PROGRESSIVE[..first_scan].to_vec();
    // AC table 3: one code, "0", for symbol 0xE0 (EOB14: a run of 2^14 plus 14 more bits).
    out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x13, 1]);
    out.extend_from_slice(&[0; 15]);
    out.push(0xE0);
    for _ in 0..n {
        // SOS: one component (1), DC table 0 and AC table 3, coefficients 1 to 63, first pass.
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x03, 0x01, 0x3F, 0x00]);
        // "0", then fourteen ones: a run of 32 767 blocks; 0xFF stuffed with 0x00.
        out.extend_from_slice(&[0x7F, 0xFF, 0x00]);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

#[test]
fn a_decode_stops_at_what_the_page_has_left() {
    // 100 000 scans of 13 bytes, each visiting 2268 blocks: about 3.6 × 10^9 units of work
    // against a page budget of 2^23, enough to read the file's 1.3 MB (a unit a byte, several
    // times over) and reach the decoder. The decoder is allowed only what the page has left,
    // so it stops within it, in milliseconds, rather than doing it all (seconds, tens of them
    // unoptimised) and only then finding that the page cannot pay.
    let hostile = eob_scans(100_000);
    let bytes = document(
        b"q 500 0 0 282 0 0 cm /I Do Q",
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {W} /Height {H} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode"
            ),
            &hostile,
        )],
    );
    let options = Options { budget: 1 << 23, budget_per_pixel: 0, ..Options::default() };
    let began = clock::Instant::now();
    let r = render(&bytes, &options);
    let took = began.elapsed();
    assert!(r.features.contains(Feature::Exhausted), "{}", r.features);
    assert!(took.as_millis() < 1000, "{took:?}");
    // The decoder was reached: far more was spent than reading the file costs.
    let reading = u64::try_from(hostile.len()).unwrap() * 4;
    assert!(r.work > reading, "{} spent, reading costs {reading}", r.work);
}

#[test]
fn end_of_band_scans_decode_as_a_valid_image() {
    // The attack's scans are valid: with budget enough, the image decodes (AC all zero).
    let r = page(&eob_scans(3), "/ColorSpace /DeviceRGB", W, H, &[], 1);
    assert!(!r.features.contains(Feature::Exhausted), "{}", r.features);
}

#[cfg(test)]
mod clock {
    #[expect(clippy::disallowed_types, reason = "a test measures its own duration")]
    pub(crate) type Instant = std::time::Instant;
}

#[test]
fn an_inline_jpeg_is_drawn() {
    let mut content = b"q 64 0 0 64 0 0 cm BI /W 64 /H 64 /BPC 8 /CS /G /F /DCT ID ".to_vec();
    content.extend_from_slice(MASK);
    content.extend_from_slice(b" EI Q");
    let r = render(&document(&content, "<< >>", &[]), &Options::default());
    assert!(r.features.is_empty(), "{}", r.features);
    let full = reference(MASK, Scale::Full, Transform::Auto);
    let drawn = r.pixmap.pixel(10, 792 - 64 + 20).unwrap().0;
    let expected = full.1[20 * 64 + 10];
    assert_eq!(drawn, [expected; 3]);
}
