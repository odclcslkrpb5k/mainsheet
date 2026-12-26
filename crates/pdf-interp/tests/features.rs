//! What the interpreter reads correctly but does not show in pixels alone: colour spaces, the
//! features it reports, the page's device, and the work it charges.

mod support;

use mainsheet_pdf_interp::{
    Feature, Features, Options, RenderError, Rendered, Viewport, page_extent, render_page,
};
use mainsheet_pdf_syntax::{Document, Limits};
use support::{document, document_from, render, stream};

const RED: [u8; 3] = [255, 0, 0];
const BLACK: [u8; 3] = [0, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

/// Renders a Letter page of `content` with `resources` at 72 dpi.
fn page(content: &str, resources: &str, objects: &[Vec<u8>]) -> Rendered {
    render(&document(content.as_bytes(), resources, objects), &Options::default())
}

/// The colour of the 20 pt square `fill` paints at the page's lower left, after `setup`.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn square(setup: &str, resources: &str, objects: &[Vec<u8>]) -> ([u8; 3], Features) {
    let r = page(&format!("{setup} 0 0 20 20 re f"), resources, objects);
    (r.pixmap.pixel(5, 785).unwrap().0, r.features)
}

fn spaces(entries: &str) -> String {
    format!("<< /ColorSpace << {entries} >> >>")
}

// Colour spaces.

#[test]
fn selecting_a_space_starts_from_its_initial_colour() {
    // Black in each: CMYK's initial colour is 0 0 0 1 (§8.6.8), black ink, which `PDFium`'s
    // table shows as (35, 31, 32); an indexed space's is entry 0.
    for space in ["/DeviceGray", "/DeviceRGB"] {
        assert_eq!(square(&format!("1 0 0 rg {space} cs"), "<< >>", &[]).0, BLACK, "{space}");
    }
    assert_eq!(square("1 0 0 rg /DeviceCMYK cs", "<< >>", &[]).0, [35, 31, 32]);
    let indexed = spaces("/I0 [/Indexed /DeviceRGB 1 <FF0000 00FF00>]");
    assert_eq!(square("/I0 cs", &indexed, &[]).0, RED);
}

#[test]
fn an_indexed_lookup_is_read_from_a_string_or_a_stream() {
    let string = spaces("/I0 [/Indexed /DeviceRGB 0 <804000>]");
    assert_eq!(square("/I0 cs 0 sc", &string, &[]).0, [128, 64, 0]);
    let from_stream = spaces("/I0 [/Indexed /DeviceRGB 0 5 0 R]");
    let lookup = stream("", &[0x80, 0x40, 0x00]);
    assert_eq!(square("/I0 cs 0 sc", &from_stream, &[lookup]).0, [128, 64, 0]);
}

#[test]
fn an_indexed_lookup_may_be_of_inks() {
    let ink = "[/Separation /A /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>]";
    let (colour, features) =
        square("/I0 cs 1 sc", &spaces(&format!("/I0 [/Indexed {ink} 1 <00FF>]")), &[]);
    assert_eq!(colour, RED);
    assert!(features.is_empty(), "{features}");
}

#[test]
fn an_unsupported_space_is_grey_by_its_mean_tint() {
    // An indexed space over a special base is not drawn: its one component of 0.25, mean 0.25,
    // is grey 0.75.
    let odd = spaces("/I0 [/Indexed /Pattern 0 <00>]");
    let (colour, features) = square("/I0 cs 0.25 sc", &odd, &[]);
    assert!(colour.iter().all(|c| (191..=192).contains(c)), "{colour:?}");
    assert!(features.contains(Feature::SpecialColour));
}

/// A Lab space with the D65 white point (`PDFium`'s results do not depend on it).
const LAB: &str = "[/Lab << /WhitePoint [0.9505 1 1.089] >>]";

#[test]
fn lab_and_cal_rgb_are_drawn_as_pdfium_draws_them() {
    // The colour probe's patches (M5 stage 3): the colours PDFium drew.
    let lab = spaces(&format!("/L0 {LAB}"));
    let (colour, features) = square("/L0 cs 50 60 0 sc", &lab, &[]);
    assert_eq!(colour, [208, 63, 121]);
    assert!(features.is_empty(), "{features}");
    assert_eq!(square("/L0 cs 30 20 -50 sc", &lab, &[]).0, [32, 64, 149]);
    // Selected, Lab starts at L* 0: black.
    assert_eq!(square("1 0 0 rg /L0 cs", &lab, &[]).0, BLACK);
    let cal = spaces("/C0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>]");
    assert_eq!(square("/C0 cs 0.5 0.5 0.5 sc", &cal, &[]).0, [204, 183, 180]);
    // Through an Indexed lookup, and as a Separation's alternate.
    // The probe's Indexed is over a Lab with ranges -128 to 127: each byte is scaled into them.
    let wide = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
    let indexed = spaces(&format!("/I0 [/Indexed {wide} 2 <FF8080 80C0A0 4060FF>]"));
    assert_eq!(square("/I0 cs 1 sc", &indexed, &[]).0, [222, 53, 69]);
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 30] /N 1 >>";
    let sep = spaces(&format!("/S0 [/Separation /Spot {LAB} 5 0 R]"));
    assert_eq!(square("/S0 cs 0.5 sc", &sep, &[tint.as_bytes().to_vec()]).0, [247, 162, 159]);
}

#[test]
fn cie_spaces_need_a_valid_white_point() {
    // Y must be exactly 1, and X and Z above zero; otherwise PDFium does not load the space.
    for space in ["/CalGray", "/CalRGB", "/Lab"] {
        let bad = spaces(&format!("/C0 [{space} << /WhitePoint [0.95 0.9 1.08] >>]"));
        assert!(square("/C0 cs", &bad, &[]).1.contains(Feature::Damaged), "{space}");
    }
    // CalGray is drawn as DeviceGray: its gamma is not used (both oracles agree).
    let gray = spaces("/G0 [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]");
    assert_eq!(square("/G0 cs 0.5 sc", &gray, &[]).0, [128, 128, 128]);
}

/// A type 2 function into RGB: white at 0, (0.2, 0.4, 0.8) at 1, with exponent 2.
const TINT_RGB: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.4 0.8] /N 2 >>";

#[test]
fn a_separation_is_drawn_through_its_tint_transform() {
    // The colour probe's patch (M5 stage 3): `PDFium` drew 204 217 242 at a tint of 0.5.
    let sep = spaces("/S0 [/Separation /Spot /DeviceRGB 5 0 R]");
    let (colour, features) = square("/S0 cs 0.5 sc", &sep, &[TINT_RGB.as_bytes().to_vec()]);
    assert_eq!(colour, [204, 217, 242]);
    assert!(features.is_empty(), "{features}");
    // Selected, it starts at full ink: the function's value at 1.
    assert_eq!(square("/S0 cs", &sep, &[TINT_RGB.as_bytes().to_vec()]).0, [51, 102, 204]);
}

#[test]
fn device_n_is_drawn_through_its_tint_transform() {
    // The probe's DeviceN: three colorants, { 0.5 mul 0 } into CMYK, so (0.2, 0.4, 0.6) is CMYK
    // (0.2, 0.4, 0.3, 0), which `PDFium` drew as 203 158 158.
    let n = spaces("/N0 [/DeviceN [/Cyan /Magenta /Spot] /DeviceCMYK 5 0 R]");
    let f =
        stream("/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ 0.5 mul 0 }");
    assert_eq!(square("/N0 cs 0.2 0.4 0.6 sc", &n, &[f]).0, [203, 158, 158]);
}

#[test]
fn the_colorant_none_and_a_failing_transform_paint_nothing() {
    let none = spaces("/S0 [/Separation /None /DeviceRGB 5 0 R]");
    let (colour, _) = square("1 0 0 rg /S0 cs 1 sc", &none, &[TINT_RGB.as_bytes().to_vec()]);
    assert_eq!(colour, WHITE);
    // An inverted domain: PDFium's call fails, and nothing is painted.
    let inverted = "<< /FunctionType 2 /Domain [1 0] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>";
    let sep = spaces("/S0 [/Separation /Spot /DeviceRGB 5 0 R]");
    assert_eq!(square("/S0 cs 0.5 sc", &sep, &[inverted.as_bytes().to_vec()]).0, WHITE);
}

#[test]
fn a_separation_without_a_usable_transform_uses_its_tint_in_every_component() {
    // A name for a transform (or one with too few outputs) is replaced by the tint itself in
    // each of the alternate's components, as PDFium does: 0.25 in DeviceRGB is grey 64.
    let named = spaces("/S0 [/Separation /Spot /DeviceRGB /Identity]");
    assert_eq!(square("/S0 cs 0.25 sc", &named, &[]).0, [64, 64, 64]);
    let short = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
    let sep = spaces("/S0 [/Separation /Spot /DeviceRGB 5 0 R]");
    assert_eq!(square("/S0 cs 0.25 sc", &sep, &[short.as_bytes().to_vec()]).0, [64, 64, 64]);
}

#[test]
fn an_alternate_that_is_itself_special_is_damage() {
    let nested = spaces("/S0 [/Separation /Spot [/Indexed /DeviceRGB 0 <FF0000>] /Identity]");
    assert!(square("/S0 cs 1 sc", &nested, &[]).1.contains(Feature::Damaged));
    // DeviceN needs a transform.
    let bare = spaces("/N0 [/DeviceN [/A] /DeviceGray /Identity]");
    assert!(square("/N0 cs 1 sc", &bare, &[]).1.contains(Feature::Damaged));
}

#[test]
fn an_icc_space_is_read_as_the_device_space_with_its_component_count() {
    let icc = |dict: &str| stream(dict, b"not a profile");
    let resources = spaces("/C0 [/ICCBased 5 0 R]");
    assert_eq!(square("/C0 cs 0.5 sc", &resources, &[icc("/N 1")]).0, [128, 128, 128]);
    // CMYK cyan as `PDFium` shows it (its Adobe-like table).
    assert_eq!(square("/C0 cs 1 0 0 0 sc", &resources, &[icc("/N 4")]).0, [0, 174, 239]);
    // The count decides even when the alternate says otherwise.
    let rgb = icc("/N 3 /Alternate /DeviceGray");
    assert_eq!(square("/C0 cs 1 0 0 sc", &resources, &[rgb]).0, RED);
}

#[test]
fn named_spaces_resolve_to_a_depth_of_four() {
    // /C0 names /C1, which names /C2, ... : three names then a family is within the limit.
    let near = spaces("/C0 /C1 /C1 /C2 /C2 /C3 /C3 /DeviceRGB");
    let (colour, features) = square("/C0 cs 1 0 0 sc", &near, &[]);
    assert_eq!(colour, RED);
    assert!(features.is_empty(), "{features}");
    let far = spaces("/C0 /C1 /C1 /C2 /C2 /C3 /C3 /C4 /C4 /DeviceRGB");
    assert!(square("/C0 cs 1 0 0 sc", &far, &[]).1.contains(Feature::Damaged));
}

#[test]
fn an_array_space_cannot_name_another_resource() {
    // Only a bare name refers to the resource dictionary; an array's first entry is a family.
    let resources = spaces("/C0 [/C1] /C1 /DeviceRGB");
    assert!(square("/C0 cs", &resources, &[]).1.contains(Feature::Damaged));
}

#[test]
fn a_pattern_that_does_not_exist_paints_nothing_and_is_damage() {
    let r = page("/Pattern cs /P0 scn 0 0 9 9 re f", "<< >>", &[]);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert_eq!(r.pixmap.pixel(5, 785).unwrap().0, WHITE);
}

// Reported features.

#[test]
fn features_print_by_name() {
    let mut features = Features::default();
    assert!(features.is_empty());
    assert_eq!(features.to_string(), "-");
    features.add(Feature::Text);
    features.add(Feature::Annotations);
    assert!(!features.is_empty());
    assert_eq!(features.to_string(), "text,annotations");
}

/// The features a graphics state dictionary holding `entries` raises.
fn state_features(entries: &str) -> Features {
    page("/G0 gs", &format!("<< /ExtGState << /G0 << {entries} >> >> >>"), &[]).features
}

#[test]
fn graphics_state_entries_that_change_pixels_are_reported() {
    let none = Features::default();
    let cases: [(&str, Option<Feature>); 9] = [
        ("/SMask /None", None),
        ("/TR /Identity", None),
        ("/TR << /FunctionType 2 /Domain [0 1] /N 1 >>", None),
        ("/TR2 /Default", None),
        ("/TR2 /Identity", None),
        ("/TR2 << /FunctionType 2 /Domain [0 1] /N 1 >>", None),
        ("/TR << /FunctionType 2 /Domain [0 1] /N 1 >> /TR2 /Default", None),
        ("/AIS true", None),
        ("/AIS false", None),
    ];
    for (entries, want) in cases {
        let got = state_features(entries);
        match want {
            Some(f) => assert!(got.contains(f), "{entries}: {got}"),
            None => assert_eq!(got, none, "{entries}: {got}"),
        }
    }
}

/// The colours at the middle of a red-orange square, of the same square stroked, and of an image
/// of one such pixel, under a graphics state with `entries`.
fn transferred(entries: &str) -> [[u8; 3]; 3] {
    let image = stream(
        "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
        &[204, 102, 0],
    );
    let content = "/G0 gs 0.8 0.4 0 rg 0.8 0.4 0 RG 0 0 40 40 re f 40 w 100 20 m 140 20 l S \
        q 40 0 0 40 200 0 cm /I Do Q";
    let resources = format!("<< /ExtGState << /G0 << {entries} >> >> /XObject << /I 5 0 R >> >>");
    let r = page(content, &resources, &[image]);
    assert!(r.features.is_empty(), "{entries}: {}", r.features);
    [20, 120, 220].map(|x| r.pixmap.pixel(x, 771).map_or([1; 3], |p| p.0))
}

#[test]
fn a_transfer_function_changes_fills_strokes_and_images() {
    let invert = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let keep = "<< /FunctionType 2 /Domain [0 1] /N 1 >>";
    let plain = [[204, 102, 0]; 3];
    let inverted = [[51, 153, 255]; 3];
    for (entries, want) in [
        (format!("/TR {invert}"), inverted),
        (format!("/TR2 {invert}"), inverted),
        // /TR2 stands before /TR.
        (format!("/TR {invert} /TR2 /Default"), plain),
        (format!("/TR {keep} /TR2 {invert}"), inverted),
        // One for each colour; the fourth is grey's.
        (format!("/TR [{invert} {keep} {keep} {invert}]"), [[51, 102, 0]; 3]),
        // Too few, or a name: nothing changes.
        (format!("/TR [{invert} {invert}]"), plain),
        ("/TR /Identity".to_owned(), plain),
    ] {
        assert_eq!(transferred(&entries), want, "{entries}");
    }
}

#[test]
fn reading_a_transfer_function_is_charged() {
    // 256 levels through a program of `n` operators: each more costs something for every level.
    let work = |n: usize| {
        let program = format!("{{ {} }}", "1 mul ".repeat(n));
        let function = stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", program.as_bytes());
        let state = "<< /ExtGState << /G0 << /TR 5 0 R >> >> >>";
        page("/G0 gs", state, &[function]).work
    };
    let per_operator = (work(80) - work(40)) / 40;
    assert!(per_operator >= 256, "{per_operator} units an operator, for 256 levels");
}

#[test]
fn a_transfer_function_goes_with_the_state_and_a_name_takes_it_away() {
    let invert = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let resources =
        format!("<< /ExtGState << /On << /TR {invert} >> /Off << /TR /Identity >> >> >>");
    let r = page(
        "q /On gs 0 0 40 40 re f Q 100 0 40 40 re f /On gs /Off gs 200 0 40 40 re f",
        &resources,
        &[],
    );
    let at = |x| r.pixmap.pixel(x, 771).map_or([1; 3], |p| p.0);
    assert_eq!([at(20), at(120), at(220)], [[255; 3], [0; 3], [0; 3]]);
}

#[test]
fn forms_nested_deeper_than_sixteen_stop() {
    // Twenty distinct forms, each drawing the next; the last paints red, past the limit.
    let forms: Vec<Vec<u8>> = (0..20usize)
        .map(|i| {
            if i == 19 {
                stream("/Subtype /Form /BBox [0 0 612 792]", b"1 0 0 rg 0 0 20 20 re f")
            } else {
                stream(
                    &format!(
                        "/Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /X {} 0 R >> >>",
                        6 + i
                    ),
                    b"/X Do",
                )
            }
        })
        .collect();
    let r = page("/X Do", "<< /XObject << /X 5 0 R >> >>", &forms);
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!(r.pixmap.pixel(5, 785).unwrap().0, WHITE);
}

#[test]
fn a_save_beyond_the_limit_is_ignored() {
    // 256 saves fill the stack; the red state's save is dropped, so the restore after it
    // returns to the black state saved before.
    let content = format!("{}1 0 0 rg q Q", "q ".repeat(256));
    assert_eq!(square(&content, "<< >>", &[]).0, BLACK);
}

// The device.

#[test]
fn a_user_unit_scales_the_page() {
    let bytes =
        document_from("/MediaBox [0 0 100 50] /UserUnit 2 /Contents 4 0 R", &[stream("", b"")]);
    let r = render(&bytes, &Options::default());
    assert_eq!((r.pixmap.width(), r.pixmap.height()), (200, 100));
}

#[test]
fn the_pixel_limit_admits_a_page_of_exactly_that_many() {
    let bytes = document(b"", "<< >>", &[]);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    let at = |max_pixels: u64| {
        render_page(&doc, &pages[0], &Options { max_pixels, ..Options::default() })
    };
    assert!(at(612 * 792).is_ok());
    assert_eq!(at(612 * 792 - 1).err(), Some(RenderError::TooLarge));
    assert_eq!(RenderError::TooLarge.to_string(), "the page is larger than the pixel limit");
}

#[test]
fn page_contents_in_parts_form_one_stream() {
    // The fill operator is in the second part, its path in the first (§7.8.2).
    let parts = [stream("", b"1 0 0 rg 0 0 20 20 re"), stream("", b"f")];
    let bytes = document_from("/MediaBox [0 0 612 792] /Contents [4 0 R 5 0 R]", &parts);
    let r = render(&bytes, &Options::default());
    assert_eq!(r.pixmap.pixel(5, 785).unwrap().0, RED);
}

// Work.

#[test]
fn content_costs_a_unit_a_byte_read_and_one_per_64_decoded() {
    // 6400 more bytes of whitespace: 6400 units to read them, 100 to decode them. The same
    // holds for a form's content.
    let padded = |n: usize| format!("0 0 1 1 re f{}", " ".repeat(n));
    let on_page = |n: usize| page(&padded(n), "<< >>", &[]).work;
    assert_eq!(on_page(12_800) - on_page(6400), 6500);
    let in_form = |n: usize| {
        let form = stream("/Subtype /Form /BBox [0 0 10 10]", padded(n).as_bytes());
        page("/X Do", "<< /XObject << /X 5 0 R >> >>", &[form]).work
    };
    assert_eq!(in_form(12_800) - in_form(6400), 6500);
}

#[test]
fn a_form_is_read_once_however_often_it_is_drawn() {
    let form = || stream("/Subtype /Form /BBox [0 0 10 10]", b"0 0 1 1 re f");
    let resources = "<< /XObject << /X 5 0 R /Y 6 0 R >> >>";
    let twice = page("/X Do /X Do", resources, &[form(), form()]).work;
    let each_once = page("/X Do /Y Do", resources, &[form(), form()]).work;
    assert!(twice < each_once, "{twice} against {each_once}");
}

#[test]
fn a_colour_space_is_read_once_per_name() {
    let lookup = || stream("", &[0u8; 768]);
    let resources =
        spaces("/I0 [/Indexed /DeviceRGB 255 5 0 R] /I1 [/Indexed /DeviceRGB 255 6 0 R]");
    let twice = page("/I0 cs /I0 cs", &resources, &[lookup(), lookup()]).work;
    let each_once = page("/I0 cs /I1 cs", &resources, &[lookup(), lookup()]).work;
    // The second read: one unit, and one per 64 bytes of lookup decoded.
    assert_eq!(each_once - twice, 1 + 768 / 64);
}

#[test]
fn a_viewport_is_exactly_that_part_of_the_whole_page() {
    // A circle and a diagonal stroke across the viewport's edges, at 150 dpi.
    let content = format!(
        "1 0 0 rg {} f 0 0 1 RG 9 w 0 0 m 612 792 l S",
        support::circle(300.0, 400.0, 120.0)
    );
    let bytes = document(content.as_bytes(), "<< >>", &[]);
    let at = |viewport| Options { dpi: 150.0, viewport, ..Options::default() };
    let whole = render(&bytes, &at(None)).pixmap;
    let v = Viewport { x: 401, y: 517, width: 300, height: 200 };
    let part = render(&bytes, &at(Some(v))).pixmap;
    assert_eq!((part.width(), part.height()), (300, 200));
    let mut differ = 0;
    for y in 0..200 {
        for x in 0..300 {
            let (a, b) = (part.pixel(x, y).unwrap().0, whole.pixel(x + 401, y + 517).unwrap().0);
            if a.iter().zip(b).any(|(p, q)| p.abs_diff(q) > 1) {
                differ += 1;
            }
        }
    }
    assert_eq!(differ, 0);
    // Past the page's edge, the viewport is cut to it.
    let beyond =
        render(&bytes, &at(Some(Viewport { x: 1200, y: 0, width: 500, height: 10 }))).pixmap;
    assert_eq!((beyond.width(), beyond.height()), (1275 - 1200, 10));
}

#[test]
fn the_extent_is_the_page_as_shown() {
    let extent = |keys: &str| {
        let bytes = document_from(&format!("{keys} /Contents 4 0 R"), &[stream("", b"")]);
        let doc = Document::open(&bytes, Limits::default()).unwrap();
        page_extent(&doc.pages().unwrap()[0])
    };
    assert_eq!(extent("/MediaBox [0 0 612 792]"), Some((612.0, 792.0)));
    assert_eq!(extent("/MediaBox [0 0 612 792] /Rotate 90"), Some((792.0, 612.0)));
    assert_eq!(extent("/MediaBox [0 0 100 50] /UserUnit 2"), Some((200.0, 100.0)));
}

/// A minimal ICC v2 display profile (M5 stage 3's colour probe): RGB with Adobe RGB (1998)
/// colorants adapted to D50 and gamma-2.2 curves, or grey with a linear curve.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a fixed-point encoding of small known values"
)]
fn matrix_profile(rgb: bool) -> Vec<u8> {
    let fixed = |v: f64| {
        let scaled = (v * 65536.0).round();
        i32::try_from(scaled as i64).unwrap_or(0).to_be_bytes()
    };
    let xyz =
        |x: f64, y: f64, z: f64| [&b"XYZ \0\0\0\0"[..], &fixed(x), &fixed(y), &fixed(z)].concat();
    let curv = |gamma_256: u16| {
        [&b"curv\0\0\0\0"[..], &1u32.to_be_bytes(), &gamma_256.to_be_bytes(), &[0, 0]].concat()
    };
    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![(*b"wtpt", xyz(0.9642, 1.0, 0.8249))];
    if rgb {
        tags.push((*b"rXYZ", xyz(0.6097, 0.3111, 0.0195)));
        tags.push((*b"gXYZ", xyz(0.2053, 0.6257, 0.0609)));
        tags.push((*b"bXYZ", xyz(0.1492, 0.0632, 0.7446)));
        // Gamma 2.2 in u8Fixed8: 563/256.
        for sig in [*b"rTRC", *b"gTRC", *b"bTRC"] {
            tags.push((sig, curv(563)));
        }
    } else {
        tags.push((*b"kTRC", curv(256)));
    }
    let count = tags.len();
    let mut table = u32::try_from(count).unwrap_or(0).to_be_bytes().to_vec();
    let mut body: Vec<u8> = Vec::new();
    let start = 128 + 4 + 12 * count;
    for (sig, data) in &tags {
        while !(start + body.len()).is_multiple_of(4) {
            body.push(0);
        }
        table.extend_from_slice(sig);
        table.extend_from_slice(&u32::try_from(start + body.len()).unwrap_or(0).to_be_bytes());
        table.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        body.extend_from_slice(data);
    }
    let size = 128 + table.len() + body.len();
    let mut header = vec![0u8; 128];
    header.splice(0..4, u32::try_from(size).unwrap_or(0).to_be_bytes());
    header.splice(8..9, [2]);
    header.splice(12..16, *b"mntr");
    header.splice(16..20, if rgb { *b"RGB " } else { *b"GRAY" });
    header.splice(20..24, *b"XYZ ");
    header.splice(36..40, *b"acsp");
    [header, table, body].concat()
}

#[test]
fn an_icc_space_with_a_matrix_profile_is_drawn_through_it() {
    // The colour probe's Adobe-RGB-like profile: PDFium drew 0.5 0.5 0.5 as 128 128 128, and
    // 0.2 0.6 0.9 as 0 154 232 (lcms2 in fixed point; ours within a level).
    let resources = spaces("/C0 [/ICCBased 5 0 R]");
    let profile = stream("/N 3 /Alternate /DeviceRGB", &matrix_profile(true));
    let (colour, features) =
        square("/C0 cs 0.5 0.5 0.5 sc", &resources, std::slice::from_ref(&profile));
    assert_eq!(colour, [128, 128, 128]);
    assert!(features.is_empty(), "{features}");
    let colour = square("/C0 cs 0.2 0.6 0.9 sc", &resources, std::slice::from_ref(&profile)).0;
    assert!(colour.iter().zip([0u8, 154, 232]).all(|(c, p)| c.abs_diff(p) <= 1), "{colour:?}");
    // A linear grey profile: 0.5 is lighter than DeviceGray's 128.
    let grey = stream("/N 1", &matrix_profile(false));
    assert_eq!(square("/C0 cs 0.5 sc", &resources, &[grey]).0, [187, 187, 187]);
    // A profile disagreeing with /N is drawn as /N's device space.
    let mismatched = stream("/N 1", &matrix_profile(true));
    assert_eq!(square("/C0 cs 0.5 sc", &resources, &[mismatched]).0, [128, 128, 128]);
}
