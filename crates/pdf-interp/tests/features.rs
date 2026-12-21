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
fn an_unsupported_space_is_grey_by_its_mean_tint() {
    // Two tints of 0.25: mean 0.25, so grey 0.75.
    let device_n = spaces("/N0 [/DeviceN [/A /B] /DeviceRGB 5 0 R]");
    let (colour, features) = square("/N0 cs 0.25 0.25 sc", &device_n, &[stream("", b"{}")]);
    assert!(colour.iter().all(|c| (191..=192).contains(c)), "{colour:?}");
    assert!(features.contains(Feature::SpecialColour));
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
fn a_pattern_colour_is_reported_not_set() {
    let r = page("/Pattern cs 0.5 scn", "<< >>", &[]);
    assert!(r.features.contains(Feature::Pattern), "{}", r.features);
}

// Reported features.

#[test]
fn features_print_by_name() {
    let mut features = Features::default();
    assert!(features.is_empty());
    assert_eq!(features.to_string(), "-");
    features.add(Feature::Text);
    features.add(Feature::BlendMode);
    assert!(!features.is_empty());
    assert_eq!(features.to_string(), "text,blend-mode");
}

#[test]
fn optional_content_is_reported_only_for_optional_content() {
    let marked = page("/OC /L0 BDC 0 0 1 1 re f EMC", "<< >>", &[]);
    assert!(marked.features.contains(Feature::OptionalContent));
    let span = page("/Span << /ActualText (x) >> BDC EMC", "<< >>", &[]);
    assert!(span.features.is_empty(), "{}", span.features);
}

/// The features a graphics state dictionary holding `entries` raises.
fn state_features(entries: &str) -> Features {
    page("/G0 gs", &format!("<< /ExtGState << /G0 << {entries} >> >> >>"), &[]).features
}

#[test]
fn graphics_state_entries_that_change_pixels_are_reported() {
    let none = Features::default();
    let cases: [(&str, Option<Feature>); 13] = [
        ("/SMask /None", None),
        ("/SMask << /S /Luminosity /G 5 0 R >>", Some(Feature::SoftMask)),
        ("/SMask /Other", Some(Feature::SoftMask)),
        ("/BM /Normal", None),
        ("/BM /Compatible", None),
        ("/BM [/Normal /Multiply]", None),
        ("/BM /Multiply", Some(Feature::BlendMode)),
        ("/BM [/Multiply /Normal]", Some(Feature::BlendMode)),
        ("/TR /Identity", Some(Feature::TransferFunction)),
        ("/TR2 /Default", None),
        ("/TR2 /Identity", Some(Feature::TransferFunction)),
        ("/AIS true", Some(Feature::TransferFunction)),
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

/// The features a form with `group` in its dictionary raises when drawn after `setup`.
fn group_features(group: &str, setup: &str) -> Features {
    let form = stream(&format!("/Subtype /Form /BBox [0 0 10 10] {group}"), b"0 0 1 1 re f");
    let resources =
        "<< /XObject << /X 5 0 R >> /ExtGState << /A << /ca 0.5 >> /B << /CA 0.5 >> >> >>";
    page(&format!("{setup} /X Do"), resources, &[form]).features
}

#[test]
fn a_transparency_group_is_reported_when_it_would_look_different() {
    let group = |entries: &str| format!("/Group << /S /Transparency {entries} >>");
    let reported =
        |g: &str, setup: &str| group_features(g, setup).contains(Feature::TransparencyGroup);
    assert!(!reported(&group(""), ""), "drawn directly, a plain group looks the same");
    assert!(reported(&group("/K true"), ""), "knockout");
    assert!(reported(&group("/I true"), ""), "isolated");
    assert!(reported(&group(""), "/A gs"), "under a fill opacity");
    assert!(reported(&group(""), "/B gs"), "under a stroke opacity");
    assert!(!reported("/Group << /S /Other /K true >>", ""), "not a transparency group");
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
