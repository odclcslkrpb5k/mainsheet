//! Sampled images (ISO 32000-2 §8.9), each expectation from the standard: sample layout and
//! bit depths, decode arrays, palettes, stencil, explicit, colour-key and soft masks, the
//! image's placement, how it is drawn smaller than its samples, inline images, and what is
//! refused.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{document, render, stream};

/// A page drawing image object 5 (`dict` and raw `data`) into the square `x, y, size`
/// (points, page origin bottom left), after `setup`.
fn draw(setup: &str, dict: &str, data: &[u8], placement: [f64; 3]) -> Rendered {
    draw_with(setup, dict, data, placement, &[])
}

fn draw_with(
    setup: &str,
    dict: &str,
    data: &[u8],
    [x, y, size]: [f64; 3],
    more: &[Vec<u8>],
) -> Rendered {
    let content = format!("{setup} q {size} 0 0 {size} {x} {y} cm /I Do Q");
    let mut objects = vec![stream(&format!("/Type /XObject /Subtype /Image {dict}"), data)];
    objects.extend(more.iter().cloned());
    render(
        &document(content.as_bytes(), "<< /XObject << /I 5 0 R >> >>", &objects),
        &Options::default(),
    )
}

/// The colour at page point `(x, y)` (72 dpi: one pixel a point, rows from the top).
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 792 - 1 - y).unwrap().0
}

const WHITE: [u8; 3] = [255; 3];

#[test]
fn eight_bit_grey_samples_run_left_to_right_from_the_top_row() {
    // 2 × 2: top row 0, 85; bottom row 170, 255. The image fills 100..300 on both axes.
    let r = draw(
        "",
        "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[0, 85, 170, 255],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 150, 250), [0; 3]);
    assert_eq!(at(&r, 250, 250), [85; 3]);
    assert_eq!(at(&r, 150, 150), [170; 3]);
    assert_eq!(at(&r, 250, 150), [255; 3]);
    assert!(r.features.is_empty(), "{}", r.features);
}

#[test]
fn every_bit_depth_reads_its_samples() {
    // Four samples of the largest value, then zero; each row padded to a byte (§8.9.3).
    for (bpc, data) in [
        (1u8, vec![0b1000_0000u8]),
        (2, vec![0b1100_0000]),
        (4, vec![0b1111_0000]),
        (8, vec![255, 0]),
        (16, vec![255, 255, 0, 0]),
    ] {
        let dict = format!("/Width 2 /Height 1 /BitsPerComponent {bpc} /ColorSpace /DeviceGray");
        let r = draw("", &dict, &data, [100.0, 100.0, 200.0]);
        assert_eq!(at(&r, 150, 200), WHITE, "{bpc} bits");
        assert_eq!(at(&r, 250, 200), [0; 3], "{bpc} bits");
    }
}

#[test]
fn rows_start_on_a_byte_boundary() {
    // Three 1-bit samples a row: each row takes a byte, its last five bits unused.
    let r = draw(
        "",
        "/Width 3 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray",
        &[0b0101_1111, 0b1010_0000],
        [0.0, 0.0, 300.0],
    );
    assert_eq!(at(&r, 50, 250), [0; 3]);
    assert_eq!(at(&r, 150, 250), WHITE);
    assert_eq!(at(&r, 50, 50), WHITE);
    assert_eq!(at(&r, 150, 50), [0; 3]);
}

#[test]
fn a_decode_array_maps_samples_into_its_range() {
    let r = draw(
        "",
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Decode [1 0 0 1 0.5 0.5]",
        &[0, 0, 0, 255, 255, 255],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 150, 200), [255, 0, 128]);
    assert_eq!(at(&r, 250, 200), [0, 255, 128]);
}

#[test]
fn an_indexed_image_draws_its_palette_and_clamps_indices() {
    // Two colours; index 3 lies beyond hival and takes the last colour.
    let r = draw(
        "",
        "/Width 3 /Height 1 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB 1 <ff0000 0000ff>]",
        &[0, 1, 3],
        [0.0, 100.0, 300.0],
    );
    assert_eq!(at(&r, 50, 200), [255, 0, 0]);
    assert_eq!(at(&r, 150, 200), [0, 0, 255]);
    assert_eq!(at(&r, 250, 200), [0, 0, 255]);
}

#[test]
fn a_cmyk_image_converts_as_cmyk_colour_does() {
    let r = draw(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
        &[255, 0, 0, 0],
        [100.0, 100.0, 200.0],
    );
    // Cyan as `PDFium` shows it.
    assert_eq!(at(&r, 200, 200), [0, 174, 239]);
}

#[test]
fn a_stencil_mask_paints_the_fill_colour_where_samples_are_zero() {
    let dict = "/Width 2 /Height 1 /ImageMask true";
    let r = draw("1 0 0 rg", dict, &[0b0100_0000], [100.0, 100.0, 200.0]);
    assert_eq!(at(&r, 150, 200), [255, 0, 0]);
    assert_eq!(at(&r, 250, 200), WHITE);
    // Decode [1 0] paints where samples are one.
    let r =
        draw("0 0 1 rg", &format!("{dict} /Decode [1 0]"), &[0b0100_0000], [100.0, 100.0, 200.0]);
    assert_eq!(at(&r, 150, 200), WHITE);
    assert_eq!(at(&r, 250, 200), [0, 0, 255]);
}

#[test]
fn a_stencil_mask_in_a_pattern_lets_the_pattern_through() {
    // Red left of x = 200 and blue right of it, through a stencil open on its lower half.
    let shading = "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0 1] /N 1 >>] >> >> >>";
    let page = |setup: &str| {
        let content = format!("{setup} q 200 0 0 200 100 100 cm /I Do Q");
        let dict = "/Type /XObject /Subtype /Image /Width 1 /Height 2 /ImageMask true";
        let resources = format!(
            "<< /XObject << /I 5 0 R >> /Pattern << /P {shading} >> /ExtGState << /H << /ca 0 >> >> >>"
        );
        let image = stream(dict, &[0x80, 0]);
        render(&document(content.as_bytes(), &resources, &[image]), &Options::default())
    };
    let r = page("/Pattern cs /P scn");
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 150, 150), [255, 0, 0]);
    assert_eq!(at(&r, 250, 150), [0, 0, 255]);
    assert_eq!(at(&r, 150, 250), WHITE, "the stencil's closed half");
    assert_eq!(at(&r, 50, 150), WHITE, "beside the stencil");
    // Through the clip as well, and at the fill's opacity.
    let r = page("100 100 100 100 re W n /Pattern cs /P scn");
    assert_eq!(at(&r, 150, 150), [255, 0, 0]);
    assert_eq!(at(&r, 250, 150), WHITE, "outside the clip");
    assert_eq!(at(&page("/H gs /Pattern cs /P scn"), 150, 150), WHITE);
    // A pattern space with no pattern selected paints nothing.
    assert_eq!(at(&page("/Pattern cs"), 150, 150), WHITE);
}

#[test]
fn a_colour_key_mask_leaves_matching_samples_unpainted() {
    let r = draw(
        "0 1 0 rg 0 0 612 792 re f",
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [10 20]",
        &[15, 30],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 150, 200), [0, 255, 0]);
    assert_eq!(at(&r, 250, 200), [30; 3]);
}

#[test]
fn an_explicit_mask_finer_than_its_image_keeps_its_detail() {
    // A one-sample black image; its 2 × 1 mask paints only the left half.
    let mask =
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ImageMask true", &[0b0100_0000]);
    let r = draw_with(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask 6 0 R",
        &[0],
        [100.0, 100.0, 200.0],
        &[mask],
    );
    assert_eq!(at(&r, 150, 200), [0; 3]);
    assert_eq!(at(&r, 250, 200), WHITE);
}

#[test]
fn a_soft_mask_gives_each_sample_its_opacity() {
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[255, 128],
    );
    let r = draw_with(
        "",
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R",
        &[0, 0],
        [100.0, 100.0, 200.0],
        &[smask],
    );
    assert_eq!(at(&r, 150, 200), [0; 3]);
    assert_eq!(at(&r, 250, 200), [127; 3]);
}

#[test]
fn a_matte_is_taken_out_of_preblended_colours() {
    // Black pre-blended with a white matte at opacity 128/255 is 127; drawn over white it
    // comes back to 127, not lighter.
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Matte [1]",
        &[128],
    );
    let r = draw_with(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R",
        &[127],
        [100.0, 100.0, 200.0],
        &[smask],
    );
    let [v, ..] = at(&r, 200, 200);
    assert!((126..=128).contains(&v), "{v}");
}

#[test]
fn the_fill_opacity_applies_to_images() {
    let content = "/H gs q 200 0 0 200 100 100 cm /I Do Q";
    let bytes = document(
        content.as_bytes(),
        "<< /XObject << /I 5 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>",
        &[stream(
            "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &[0],
        )],
    );
    let r = render(&bytes, &Options::default());
    assert_eq!(at(&r, 200, 200), [127; 3]);
}

#[test]
fn an_image_is_clipped() {
    let r = draw(
        "0 0 150 792 re W n",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[0],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 120, 200), [0; 3]);
    assert_eq!(at(&r, 200, 200), WHITE);
}

#[test]
fn an_axis_aligned_image_is_fitted_outward_to_whole_pixels() {
    // From 100.3 to 199.6: drawn over pixels 100 to 199 in full, with no anti-aliased edge.
    let content = "q 99.3 0 0 99.3 100.3 100.3 cm /I Do Q";
    let bytes = document(
        content.as_bytes(),
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(
            "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &[0],
        )],
    );
    let r = render(&bytes, &Options::default());
    assert_eq!(r.pixmap.pixel(100, 792 - 200).unwrap().0, [0; 3]);
    assert_eq!(r.pixmap.pixel(199, 792 - 101).unwrap().0, [0; 3]);
    assert_eq!(r.pixmap.pixel(99, 792 - 150).unwrap().0, WHITE);
    assert_eq!(r.pixmap.pixel(200, 792 - 150).unwrap().0, WHITE);
}

#[test]
fn a_mirrored_image_shows_its_samples_mirrored() {
    let content = "q -200 0 0 200 300 100 cm /I Do Q";
    let bytes = document(
        content.as_bytes(),
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(
            "/Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &[0, 255],
        )],
    );
    let r = render(&bytes, &Options::default());
    assert_eq!(at(&r, 150, 200), WHITE);
    assert_eq!(at(&r, 250, 200), [0; 3]);
}

#[test]
fn an_image_drawn_smaller_than_its_samples_averages_them() {
    // A 1-bit checker of 64 × 64 samples drawn over 16 × 16 pixels: each pixel averages a
    // 4 × 4 block, half white.
    let checker: Vec<u8> =
        (0..64).flat_map(|row| [if row % 2 == 0 { 0x55 } else { 0xaa }; 8]).collect();
    let r = draw(
        "",
        "/Width 64 /Height 64 /BitsPerComponent 1 /ColorSpace /DeviceGray",
        &checker,
        [100.0, 100.0, 16.0],
    );
    for (x, y) in [(101, 101), (108, 108), (115, 114)] {
        let [v, ..] = at(&r, x, y);
        assert!((127..=128).contains(&v), "({x}, {y}): {v}");
    }
}

#[test]
fn a_fractional_reduction_weighs_samples_by_overlap() {
    // Three samples over two pixels: the first pixel is sample 0 and half of sample 1.
    let r = draw(
        "",
        "/Width 3 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[0, 255, 90],
        [100.0, 100.0, 2.0],
    );
    let [left, ..] = at(&r, 100, 100);
    let [right, ..] = at(&r, 101, 100);
    assert_eq!(left, 85);
    assert_eq!(right, 145);
}

#[test]
fn short_data_draws_zeros_for_the_rest_and_is_named() {
    let r = draw(
        "",
        "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[255, 255, 255],
        [100.0, 100.0, 200.0],
    );
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!(at(&r, 150, 150), WHITE);
    assert_eq!(at(&r, 250, 150), [0; 3]);
}

#[test]
fn an_image_in_a_format_not_decoded_yet_is_named_not_drawn() {
    let r = draw(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /NoSuchDecode",
        &[0],
        [100.0, 100.0, 200.0],
    );
    assert!(r.features.contains(Feature::Image), "{}", r.features);
    assert_eq!(at(&r, 200, 200), WHITE);
}

#[test]
fn dictionaries_that_describe_no_image_are_damaged() {
    for dict in [
        "/Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        "/Width 0 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        "/Width 2000000 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        "/Width 1 /Height 1 /BitsPerComponent 3 /ColorSpace /DeviceGray",
        "/Width 1 /Height 1 /BitsPerComponent 8",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /Pattern",
        "/Width 1 /Height 1 /BitsPerComponent 16 /ColorSpace [/Indexed /DeviceRGB 0 <000000>]",
    ] {
        let r = draw("", dict, &[0, 0], [100.0, 100.0, 200.0]);
        assert!(r.features.contains(Feature::Damaged), "{dict}: {}", r.features);
        assert_eq!(at(&r, 200, 200), WHITE, "{dict}");
    }
}

#[test]
fn a_huge_image_drawn_small_is_subsampled_within_its_budget() {
    // 2^40 samples over a page: each pixel reads at most 4 × 4 of them.
    let r = draw(
        "",
        "/Width 1048576 /Height 1048576 /BitsPerComponent 1 /ColorSpace /DeviceGray",
        b"",
        [0.0, 0.0, 612.0],
    );
    assert!(!r.features.contains(Feature::Exhausted), "{}", r.features);
    assert!(r.work < 1 << 26, "{}", r.work);
    assert_eq!(at(&r, 300, 300), [0; 3]);
}

#[test]
fn a_sheared_image_builds_a_tile_no_larger_than_the_page_allows() {
    // A thin sheared sliver whose visible part bounds the whole of a 2^30-sample image.
    let content = "q 65536 65536 65536 65537 0 0 cm /I Do Q";
    let bytes = document(
        content.as_bytes(),
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(
            "/Subtype /Image /Width 32768 /Height 32768 /BitsPerComponent 1 /ColorSpace /DeviceGray",
            b"",
        )],
    );
    let r = render(&bytes, &Options::default());
    assert!(!r.features.contains(Feature::Exhausted), "{}", r.features);
}

#[test]
fn a_singular_transform_draws_nothing() {
    let content = "q 0 0 0 0 100 100 cm /I Do Q";
    let bytes = document(
        content.as_bytes(),
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(
            "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &[0],
        )],
    );
    let r = render(&bytes, &Options::default());
    assert_eq!(at(&r, 100, 100), WHITE);
}

#[test]
fn an_inline_image_may_not_refer_to_objects() {
    // Content streams cannot hold references (§8.9.7): a mask or palette named by one would
    // otherwise be decoded again for every inline image.
    let bytes = document(
        b"q 100 0 0 100 100 100 cm BI /W 1 /H 1 /BPC 8 /CS /G /SMask 5 0 R ID \x00 EI Q",
        "<< >>",
        &[stream(
            "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            &[0],
        )],
    );
    let r = render(&bytes, &Options::default());
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert_eq!(at(&r, 150, 150), WHITE);
}

#[test]
fn an_image_xobject_names_no_resources() {
    // The image is cached and drawn from any resources: a named space would mean different
    // things in different forms.
    let r = draw(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /Pal",
        &[0],
        [100.0, 100.0, 200.0],
    );
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
}

#[test]
fn a_short_soft_mask_reads_zeros_for_the_rest() {
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        &[255],
    );
    let r = draw_with(
        "",
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R",
        &[0, 0],
        [100.0, 100.0, 200.0],
        &[smask],
    );
    assert_eq!(at(&r, 150, 200), [0; 3]);
    assert_eq!(at(&r, 250, 200), WHITE);
}

#[test]
fn a_matte_is_taken_out_in_the_image_colour_space() {
    // CMYK black (k = 1) pre-blended with a matte of no ink at opacity 128/255 is k = 128/255;
    // recovered in CMYK it is full black again ((35, 31, 32) in `PDFium`'s table), drawn at that
    // opacity over white: 35 · 128/255 + 255 · 127/255 ≈ 145.
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Matte [0 0 0 0]",
        &[128],
    );
    let r = draw_with(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 6 0 R",
        &[0, 0, 0, 128],
        [100.0, 100.0, 200.0],
        &[smask],
    );
    let [v, ..] = at(&r, 200, 200);
    assert!((143..=146).contains(&v), "{v}");
}

#[test]
fn only_the_part_that_shows_is_converted() {
    // A 4000 × 4000 image magnified so that one sample covers more than the page: building
    // the visible part reads a few samples, not sixteen million.
    let r = draw(
        "",
        "/Width 4000 /Height 4000 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"",
        [0.0, 0.0, 4_000_000.0],
    );
    assert!(!r.features.contains(Feature::Exhausted));
    assert!(r.work < 1 << 24, "{}", r.work);
}

#[test]
fn an_image_drawn_many_times_is_decoded_once() {
    let draws = |n: usize| {
        let content = "q 10 0 0 10 0 0 cm /I Do Q ".repeat(n);
        let pixels = vec![7u8; 64 * 64 * 3];
        let bytes = document(
            content.as_bytes(),
            "<< /XObject << /I 5 0 R >> >>",
            &[stream(
                "/Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
                &pixels,
            )],
        );
        render(&bytes, &Options::default()).work
    };
    let (one, two) = (draws(1), draws(2));
    // The second draw costs its tile and pixels; decoding (a unit per 64 bytes) is not repeated.
    assert!(two - one < one, "one {one}, two {two}");
}

#[test]
fn inline_images_take_abbreviated_and_full_names() {
    let content = b"q 100 0 0 100 100 100 cm BI /W 1 /H 1 /BPC 8 /CS /RGB /F /AHx ID ff0000> EI Q \
q 100 0 0 100 300 100 cm BI /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray ID \x00 EI Q \
q 100 0 0 100 100 300 cm BI /W 1 /H 1 /BPC 8 /CS /P ID \x01 EI Q";
    let bytes = document(
        content,
        "<< /ColorSpace << /P [/Indexed /DeviceRGB 1 <000000 00ff00>] >> >>",
        &[],
    );
    let r = render(&bytes, &Options::default());
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 150, 150), [255, 0, 0]);
    assert_eq!(at(&r, 350, 150), [0; 3]);
    assert_eq!(at(&r, 150, 350), [0, 255, 0]);
}

#[test]
fn an_inline_images_short_names_win_over_its_full_ones() {
    let content = b"q 100 0 0 100 100 100 cm BI /W 1 /Width 2 /Height 9 /H 1 /BPC 8 \
/BitsPerComponent 4 /ColorSpace /DeviceGray /CS /RGB /F /AHx /Filter /A85 ID ff0000> EI Q";
    let r = render(&document(content, "<< >>", &[]), &Options::default());
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 150, 150), [255, 0, 0]);
}

#[test]
fn a_filters_parameters_may_be_a_reference_in_a_list() {
    // One row of two pixels, each byte the difference from the one before it (predictor 11, Sub).
    let r = draw_with(
        "",
        "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter [/ASCIIHexDecode /FlateDecode] /DecodeParms [null 6 0 R]",
        // The stored block: 01 ff0000 00ff00, that is a tag, red, and then a row's differences.
        b"7801010700f8ff01ff000001ff00>",
        [100.0, 100.0, 200.0],
        &[b"<< /Predictor 15 /Colors 3 /Columns 2 >>".to_vec()],
    );
    assert_eq!(at(&r, 150, 200), [255, 0, 0]);
    assert_eq!(at(&r, 250, 200), [0, 255, 0]);
}

#[test]
fn an_inline_image_in_a_format_not_decoded_yet_is_named() {
    let bytes = document(b"BI /W 1 /H 1 /BPC 8 /CS /G /F /NoSuchDecode ID \x00 EI", "<< >>", &[]);
    let r = render(&bytes, &Options::default());
    assert!(r.features.contains(Feature::InlineImage), "{}", r.features);
}

#[test]
fn a_mask_not_flagged_as_an_image_mask_gives_opacity() {
    // A 1-bit DeviceGray /Mask without /ImageMask: white shows the image, black hides it (as
    // both oracles draw pdf.js issue 6621), the reverse of an image mask.
    let mask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray",
        &[0b0100_0000],
    );
    let r = draw_with(
        "",
        "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask 6 0 R",
        &[0],
        [100.0, 100.0, 200.0],
        &[mask],
    );
    assert_eq!(at(&r, 150, 200), WHITE);
    assert_eq!(at(&r, 250, 200), [0; 3]);
}

/// One row of the page, `y` points from the bottom, pixels `x0..x1`, as grey levels.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn row(r: &Rendered, y: u32, x0: u32, x1: u32) -> Vec<u8> {
    (x0..x1).map(|x| r.pixmap.pixel(x, 792 - 1 - y).unwrap().0[0]).collect()
}

#[test]
fn an_image_enlarged_up_to_twice_is_smoothed_as_mupdf_smooths() {
    // Black then white (two rows of it, so both axes are enlarged alike), drawn 4 pixels wide: MuPDF's bilinear blend (positions half a sample
    // back, 14-bit fixed point, truncated) gives 0, 63, 191, 255. PDFium agrees.
    let dict = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let r = draw("", dict, &[0, 255, 0, 255], [100.0, 100.0, 4.0]);
    assert_eq!(row(&r, 101, 100, 104), [0, 63, 191, 255]);
    // Enlarged 2.5 times: drawn as blocks, as both oracles do (the middle pixel's centre lies
    // exactly between the samples: the tie goes to the first).
    let r = draw("", dict, &[0, 255, 0, 255], [100.0, 100.0, 5.0]);
    assert_eq!(row(&r, 101, 100, 105), [0, 0, 0, 255, 255]);
    // Unless it asks for interpolation.
    let r = draw("", &format!("{dict} /Interpolate true"), &[0, 255, 0, 255], [100.0, 100.0, 5.0]);
    let smooth = row(&r, 101, 100, 105);
    assert!(smooth.iter().any(|&v| v != 0 && v != 255), "{smooth:?}");
}

#[test]
fn lab_and_cal_rgb_images_convert_as_pdfium_converts_image_lines() {
    // A CalRGB image's samples are RGB itself (PDFium's ReverseRGB), whatever its matrix.
    let cal = "/ColorSpace [/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let r = draw(
        "",
        &format!("/Width 1 /Height 1 /BitsPerComponent 8 {cal}"),
        &[128, 64, 0],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 200, 200), [128, 64, 0]);
    // A Lab image's bytes are L* · 255 / 100, a* + 128, b* + 128: (255, 128, 128) is L* 100,
    // a neutral white, truncated to bytes.
    let lab = "/ColorSpace [/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    let r = draw(
        "",
        &format!("/Width 1 /Height 1 /BitsPerComponent 8 {lab}"),
        &[255, 128, 128],
        [100.0, 100.0, 200.0],
    );
    assert!(at(&r, 200, 200).iter().all(|&c| c >= 250), "{:?}", at(&r, 200, 200));
    // (0, 128, 128) is L* 0: black.
    let r = draw(
        "",
        &format!("/Width 1 /Height 1 /BitsPerComponent 8 {lab}"),
        &[0, 128, 128],
        [100.0, 100.0, 200.0],
    );
    assert_eq!(at(&r, 200, 200), [0, 0, 0]);
}

// Fax images.

const G4: &str = include_str!("../../../corpus/raster/fax/g4.hex");

/// The 163 × 120 drawing as a Group 4 image over `width × height` samples, a point each, at the
/// page's lower left.
fn fax(entries: &str, parms: &str, height: u32) -> Rendered {
    let dict = format!(
        "/Subtype /Image /Width 163 /Height {height} {entries} /Filter [/AHx /CCF] /DecodeParms [null << /K -1 /Columns 163 {parms} >>]"
    );
    let content = format!("0 0 1 rg q 163 0 0 {height} 0 0 cm /I Do Q");
    let data = format!("{}>", G4.trim_end());
    render(
        &document(
            content.as_bytes(),
            "<< /XObject << /I 5 0 R >> >>",
            &[stream(&dict, data.as_bytes())],
        ),
        &Options::default(),
    )
}

/// The colour of the sample `x` from the left and `y` from the top of an image `height` high.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn sample(r: &Rendered, height: u32, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 792 - height + y).unwrap().0
}

#[test]
fn a_fax_image_is_drawn_in_its_own_polarity() {
    let grey = "/ColorSpace /DeviceGray /BitsPerComponent 1";
    // In the ring, and in the hole of it.
    let r = fax(grey, "", 120);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!((sample(&r, 120, 14, 39), sample(&r, 120, 39, 39)), ([0; 3], [255; 3]));
    let r = fax(grey, "/BlackIs1 true", 120);
    assert_eq!((sample(&r, 120, 14, 39), sample(&r, 120, 39, 39)), ([255; 3], [0; 3]));
    // As a stencil its black is painted, and its white is not.
    let r = fax("/ImageMask true", "", 120);
    assert_eq!((sample(&r, 120, 14, 39), sample(&r, 120, 39, 39)), ([0, 0, 255], [255; 3]));
}

#[test]
fn a_fax_image_has_the_rows_its_height_asks_for() {
    let grey = "/ColorSpace /DeviceGray /BitsPerComponent 1";
    // Rows below the height is passed over, as both oracles do.
    let r = fax(grey, "/Rows 20", 120);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(sample(&r, 120, 14, 39), [0; 3]);
    // Rows that are not there read as zeros: black, and named.
    let r = fax(grey, "", 200);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert_eq!((sample(&r, 200, 39, 39), sample(&r, 200, 39, 150)), ([255; 3], [0; 3]));
}

// JBIG2 images.

/// The standard's own example (corpus/raster/jbig2/PROVENANCE), 64 × 56, a point a sample at the
/// page's lower left, with its shared symbols if `shared`.
fn jbig2(entries: &str, shared: bool) -> Rendered {
    let globals = include_str!("../../../corpus/raster/jbig2/annex-h-globals.hex");
    let page = include_str!("../../../corpus/raster/jbig2/annex-h.hex");
    let parms = if shared { "[null << /JBIG2Globals 6 0 R >>]" } else { "null" };
    let dict = format!(
        "/Subtype /Image /Width 64 /Height 56 {entries} /Filter [/ASCIIHexDecode /JBIG2Decode] /DecodeParms {parms}"
    );
    render(
        &document(
            b"0 0 1 rg q 64 0 0 56 0 0 cm /I Do Q",
            "<< /XObject << /I 5 0 R >> >>",
            &[
                stream(&dict, format!("{}>", page.trim_end()).as_bytes()),
                stream("/Filter /ASCIIHexDecode", format!("{}>", globals.trim_end()).as_bytes()),
            ],
        ),
        &Options::default(),
    )
}

/// How many of the image's pixels are `colour`.
fn count(r: &Rendered, colour: [u8; 3]) -> usize {
    (0..56)
        .flat_map(|y| (0..64).map(move |x| (x, y)))
        .filter(|&(x, y)| sample(r, 56, x, y) == colour)
        .count()
}

#[test]
fn a_jbig2_image_is_drawn_in_its_own_polarity() {
    let grey = jbig2("/ColorSpace /DeviceGray /BitsPerComponent 1", true);
    assert!(grey.features.is_empty(), "{}", grey.features);
    let (black, white) = (count(&grey, [0; 3]), count(&grey, [255; 3]));
    assert_eq!(black + white, 64 * 56);
    assert!(black > 400 && black < white, "{black} black, {white} white");
    // As a stencil its black is painted, and only that.
    let stencil = jbig2("/ImageMask true", true);
    assert_eq!(count(&stencil, [0, 0, 255]), black);
}

#[test]
fn a_jbig2_image_without_its_shared_symbols_shows_the_rest() {
    let grey = "/ColorSpace /DeviceGray /BitsPerComponent 1";
    let (whole, without) = (jbig2(grey, true), jbig2(grey, false));
    assert!(without.features.contains(Feature::Damaged), "{}", without.features);
    let black = count(&without, [0; 3]);
    assert!(black > 0 && black < count(&whole, [0; 3]), "{black}");
}

// JPEG 2000 images.

/// An image of the suite's (crates/jpx/tests/data), 119 × 101, a point a sample at the page's lower
/// left over green.
fn jpx(entries: &str, data: &[u8], options: &Options) -> Rendered {
    let dict = format!("/Subtype /Image /Width 119 /Height 101 {entries} /Filter /JPXDecode");
    render(
        &document(
            b"0 1 0 rg 0 0 200 200 re f q 119 0 0 101 0 0 cm /I Do Q",
            "<< /XObject << /I 5 0 R >> >>",
            &[stream(&dict, data)],
        ),
        options,
    )
}

const JPX_RGBA: &[u8] =
    include_bytes!("../../jpx/tests/data/kakadu-lossless-rgba-u8-prog1-layers1-res6-mct.jp2");
const JPX_INDEXED: &[u8] =
    include_bytes!("../../jpx/tests/data/openjpeg-lossless-indexed-u8-rgb-u8.jp2");

/// The suite's picture, four bytes a pixel.
fn jpx_pixel(x: u32, y: u32) -> [u8; 4] {
    let all = include_bytes!("../../jpx/tests/data/ref.rgba");
    let at = usize::try_from(y * 119 + x).unwrap_or(usize::MAX);
    all.as_chunks::<4>().0.get(at).copied().unwrap_or_default()
}

#[test]
fn a_jpeg_2000_image_shows_its_own_colours() {
    let r = jpx("", JPX_RGBA, &Options::default());
    assert!(r.features.is_empty(), "{}", r.features);
    let blended = jpx("/ColorSpace /DeviceRGB /SMaskInData 1", JPX_RGBA, &Options::default());
    let mut see_through = 0;
    for (x, y) in (0..101).step_by(7).flat_map(|y| (0..119).step_by(7).map(move |x| (x, y))) {
        let [red, green, blue, opacity] = jpx_pixel(x, y);
        // Opacity in the file counts only when it is asked for.
        assert_eq!(sample(&r, 101, x, y), [red, green, blue], "at {x}, {y}");
        let over = |c: u8, under: u16| {
            let sum = u16::from(c) * u16::from(opacity) + under * (255 - u16::from(opacity));
            u8::try_from((sum + 127) / 255).unwrap()
        };
        let wanted = [over(red, 0), over(green, 255), over(blue, 0)];
        let got = sample(&blended, 101, x, y);
        assert!(got.iter().zip(&wanted).all(|(a, b)| a.abs_diff(*b) <= 1), "{got:?} {wanted:?}");
        see_through += usize::from(opacity < 255);
    }
    assert!(see_through > 10, "{see_through}");
}

#[test]
fn a_jpeg_2000_palette_gives_way_to_the_dictionarys() {
    let reference = include_bytes!("../../jpx/tests/data/ref-indexed.rgb");
    let own = jpx("", JPX_INDEXED, &Options::default());
    let theirs =
        jpx("/ColorSpace [/Indexed /DeviceRGB 255 5 0 R]", JPX_INDEXED, &Options::default());
    for (x, y) in [(10u32, 10u32), (60, 50), (100, 90)] {
        let at = usize::try_from(y * 119 + x).unwrap();
        let wanted = reference.as_chunks::<3>().0.get(at).copied().unwrap();
        assert_eq!(sample(&own, 101, x, y), wanted, "at {x}, {y}");
        // The dictionary's palette, here the image's own data, is not the file's.
        assert_ne!(sample(&theirs, 101, x, y), wanted, "at {x}, {y}");
    }
}

#[test]
fn a_jpeg_2000_image_too_costly_is_left_out_and_the_page_goes_on() {
    let options = Options { codec_budget: 1 << 20, ..Options::default() };
    let r = jpx("", JPX_RGBA, &options);
    assert!(r.features.contains(Feature::Image) && !r.features.contains(Feature::Exhausted));
    assert_eq!(sample(&r, 101, 50, 50), [0, 255, 0]);
}

#[test]
fn a_jpeg_2000_image_drawn_small_is_decoded_small() {
    // Drawn at a quarter of its size, it takes what the reduced picture costs: an allowance that
    // does not suffice for the whole.
    let draw = |points: &str, codec_budget: u64| {
        let dict = "/Subtype /Image /Width 119 /Height 101 /Filter /JPXDecode";
        let content = format!("q {points} 0 0 cm /I Do Q");
        let bytes = document(
            content.as_bytes(),
            "<< /XObject << /I 5 0 R >> >>",
            &[stream(dict, JPX_RGBA)],
        );
        render(&bytes, &Options { codec_budget, ..Options::default() })
    };
    assert!(draw("29 0 0 25", 1 << 20).features.is_empty());
    assert!(draw("119 0 0 101", 1 << 20).features.contains(Feature::Image));
}

#[test]
fn a_jpeg_2000_of_the_high_throughput_kind_is_named_not_drawn() {
    // The capabilities of its SIZ marker segment say that part 15 is needed.
    let mut data = JPX_RGBA.to_vec();
    let siz = data.windows(4).position(|w| w == [0xFF, 0x4F, 0xFF, 0x51]).unwrap();
    data[siz + 6] |= 0x40;
    let r = jpx("", &data, &Options::default());
    assert!(r.features.contains(Feature::Image) && !r.features.contains(Feature::Damaged));
}
