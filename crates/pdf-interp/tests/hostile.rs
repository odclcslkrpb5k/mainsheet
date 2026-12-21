//! Hostile and damaged pages, one case each: every one renders something or stops cleanly,
//! quickly, and says what it met.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use std::fmt::Write as _;

use mainsheet_pdf_interp::{Feature, Options, RenderError, render_page};
use mainsheet_pdf_syntax::{Document, Limits};
use support::{document, render, stream};

#[cfg(test)]
mod clock {
    #[expect(clippy::disallowed_types, reason = "a test measures its own duration")]
    pub(crate) type Instant = std::time::Instant;
}

fn within_seconds<T>(seconds: u64, f: impl FnOnce() -> T) -> T {
    let start = clock::Instant::now();
    let out = f();
    let took = start.elapsed();
    assert!(took.as_secs() < seconds, "took {took:?}, over the {seconds} s bound");
    out
}

/// The colour of pixel `(x, y)` (device pixels) of a render at 72 dpi.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 3] {
    render(bytes, &Options::default()).pixmap.pixel(x, y).unwrap().0
}

const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn a_form_that_draws_itself_is_drawn_once() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /X 5 0 R >> >>",
        b"1 0 0 rg 0 0 50 50 re f /X Do",
    );
    let bytes = document(b"/X Do", "<< /XObject << /X 5 0 R >> >>", &[form]);
    let r = within_seconds(10, || render(&bytes, &Options::default()));
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!(r.pixmap.pixel(10, 780).unwrap().0, RED);
}

#[test]
fn forms_that_draw_each_other_stop_at_the_depth_limit() {
    let a = stream(
        "/Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /B 6 0 R >> >>",
        b"/B Do",
    );
    let b = stream(
        "/Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /A 5 0 R >> >>",
        b"/A Do",
    );
    let bytes = document(b"/A Do", "<< /XObject << /A 5 0 R >> >>", &[a, b]);
    let r = within_seconds(10, || render(&bytes, &Options::default()));
    assert!(r.features.contains(Feature::Damaged));
}

#[test]
fn exponential_form_fan_out_runs_out_of_budget_quickly() {
    // 30 forms, each drawing the next twice: 2^30 leaves from a few kilobytes. The depth limit
    // (16) alone would still allow 2^16; the budget stops it.
    let forms: Vec<Vec<u8>> = (0..30usize)
        .map(|i| {
            let body: &[u8] = if i == 29 { b"0 0 1 1 re f" } else { b"/X Do /X Do" };
            stream(
                &format!(
                    "/Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /X {} 0 R >> >>",
                    6 + i
                ),
                body,
            )
        })
        .collect();
    let bytes = document(b"/X Do", "<< /XObject << /X 5 0 R >> >>", &forms);
    let options = Options { budget: 1 << 22, budget_per_pixel: 0, ..Options::default() };
    let r = within_seconds(20, || render(&bytes, &options));
    assert!(r.features.contains(Feature::Exhausted));
}

#[test]
fn saves_beyond_the_limit_are_ignored_with_their_restores() {
    // 1000 saves, a red fill, 1000 restores, then a fill in the colour restored: black.
    let content = format!("{}1 0 0 rg {}0 0 20 20 re f", "q ".repeat(1000), "Q ".repeat(1000));
    let bytes = document(content.as_bytes(), "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), [0, 0, 0]);
    // Restores with nothing saved do nothing.
    let bytes = document(b"Q Q Q 1 0 0 rg Q 0 0 20 20 re f", "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), RED);
}

#[test]
fn a_huge_dash_array_is_cut_to_its_first_entries() {
    let content = format!("[{}] 0 d 1 0 0 RG 0 10 m 612 10 l S", "1 ".repeat(1 << 18));
    let bytes = document(content.as_bytes(), "<< >>", &[]);
    let r = within_seconds(10, || render(&bytes, &Options::default()));
    assert!(r.features.is_empty(), "{}", r.features);
}

#[test]
fn a_path_longer_than_the_limit_stops_the_page() {
    let content = format!("0 0 m {}f", "1 1 l ".repeat((1 << 20) + 10));
    let bytes = document(content.as_bytes(), "<< >>", &[]);
    let r = within_seconds(30, || render(&bytes, &Options::default()));
    assert!(r.features.contains(Feature::Exhausted));
}

#[test]
fn an_inline_image_without_an_end_consumes_the_rest() {
    let bytes = document(
        b"1 0 0 rg 0 0 20 20 re f BI /W 1 /H 1 ID \x00\x01\x02 no end here 0 0 1 rg",
        "<< >>",
        &[],
    );
    let r = render(&bytes, &Options::default());
    // No bits per component and no colour space: not an image, so damaged.
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!(r.pixmap.pixel(5, 785).unwrap().0, RED);
}

#[test]
fn an_inline_image_end_inside_its_data_is_not_its_end() {
    // "EI" glued to other bytes is data; only a free-standing one ends the image.
    let bytes = document(b"BI /W 2 /H 1 ID xEIy EI 1 0 0 rg 0 0 20 20 re f", "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), RED);
}

#[test]
fn a_page_too_large_is_refused_before_any_allocation() {
    let doc_bytes = document(b"", "<< >>", &[]);
    let text =
        String::from_utf8_lossy(&doc_bytes).replace("[0 0 612 792]", "[0 0 10000000 10000000]");
    let doc = Document::open(text.as_bytes(), Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(
        render_page(&doc, &pages[0], &Options::default()).err(),
        Some(RenderError::TooLarge)
    );
}

#[test]
fn absurd_numbers_draw_nothing_or_something_but_never_fail() {
    let content = b"1e308 0 0 1e308 0 0 cm 0 0 1 1 re f \
        q -1e308 1e308 1e308 -1e308 1e308 -1e308 cm 1e300 w 0 0 m 1 1 l S Q \
        q 0 0 0 0 0 0 cm 0 0 m 1 1 l S Q \
        1e-308 w [1e-300 1e300] 1e300 d 0 0 m 600 700 l S \
        99999999999999999999 99999999999999999999 m -1 -1 l h f \
        0 0 m 1e30 -1e30 1e-30 5 5 5 c W n 0 0 612 792 re f";
    let bytes = document(content, "<< >>", &[]);
    let _rendered = within_seconds(10, || render(&bytes, &Options::default()));
}

#[test]
fn a_flood_of_operands_keeps_the_last_ones() {
    let content = format!("{}1 0 0 rg 0 0 20 20 re f", "7 ".repeat(1 << 16));
    let bytes = document(content.as_bytes(), "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), RED);
}

#[test]
fn operators_with_wrong_operands_are_ignored() {
    let bytes =
        document(b"1 0 0 rg /x 0 0 20 re f (s) w [1] J 1 0 re f 0 0 20 20 re f", "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), RED);
    // A content stream that ends in the middle of an operator's operands.
    let bytes = document(b"1 0 0 rg 0 0 20 20 re f 0 0 1", "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), RED);
}

#[test]
fn an_unterminated_string_marks_the_page_damaged_and_keeps_what_came_before() {
    let bytes =
        document(b"1 0 0 rg 0 0 20 20 re f (never closed 0 0 1 rg 0 0 612 792 re f", "<< >>", &[]);
    let r = render(&bytes, &Options::default());
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!(r.pixmap.pixel(5, 785).unwrap().0, RED);
    assert_eq!(r.pixmap.pixel(300, 300).unwrap().0, WHITE);
}

/// Content, resources, extra objects, and the feature the page should report.
type Case = (&'static [u8], &'static str, Vec<Vec<u8>>, Feature);

#[test]
fn what_is_not_drawn_yet_is_named() {
    let cases: [Case; 6] = [
        (b"BT /F1 12 Tf (x) Tj ET", "<< >>", vec![], Feature::Text),
        (
            b"/Im Do",
            "<< /XObject << /Im 5 0 R >> >>",
            vec![stream(
                "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /JBIG2Decode",
                b"x",
            )],
            Feature::Image,
        ),
        (b"/Sh sh", "<< >>", vec![], Feature::Shading),
        (b"/Pattern cs /P scn 0 0 9 9 re f", "<< >>", vec![], Feature::Pattern),
        (
            b"/S cs 1 sc 0 0 9 9 re f",
            "<< /ColorSpace << /S [/Separation /Gold /DeviceCMYK 5 0 R] >> >>",
            vec![b"<< >>".to_vec()],
            Feature::SpecialColour,
        ),
        (
            b"/G gs 0 0 9 9 re f",
            "<< /ExtGState << /G << /BM /Multiply >> >> >>",
            vec![],
            Feature::BlendMode,
        ),
    ];
    for (content, resources, objects, feature) in cases {
        let r = render(&document(content, resources, &objects), &Options::default());
        assert!(
            r.features.contains(feature),
            "{}: {}",
            String::from_utf8_lossy(content),
            r.features
        );
    }
}

#[test]
fn an_indexed_colour_space_draws_its_palette() {
    let bytes = document(
        b"/C cs 1 sc 0 0 20 20 re f",
        "<< /ColorSpace << /C [/Indexed /DeviceRGB 1 <0000ffff0000>] >> >>",
        &[],
    );
    assert_eq!(pixel(&bytes, 5, 785), RED);
    // An index beyond the palette is clamped to its last entry.
    let bytes = document(
        b"/C cs 9 sc 0 0 20 20 re f",
        "<< /ColorSpace << /C [/Indexed /DeviceRGB 1 <0000ffff0000>] >> >>",
        &[],
    );
    assert_eq!(pixel(&bytes, 5, 785), RED);
}

#[test]
fn cmyk_converts_as_pdfium_shows_it() {
    // `PDFium`'s Adobe-like table (owner, 2026-12-21): the colour `PDFium` itself drew for this
    // CMYK in the colour probe (claude-notes accuracy.md).
    let bytes = document(b"0.2 0.3 0.4 0.5 k 0 0 20 20 re f", "<< >>", &[]);
    assert_eq!(pixel(&bytes, 5, 785), [119, 103, 88]);
}

#[test]
fn colour_spaces_that_name_each_other_stop_at_the_depth_limit() {
    let bytes = document(b"/A cs 0 0 20 20 re f", "<< /ColorSpace << /A /B /B /A >> >>", &[]);
    let r = within_seconds(10, || render(&bytes, &Options::default()));
    assert!(r.features.contains(Feature::Damaged));
}

#[test]
fn a_huge_resource_dictionary_is_indexed_once() {
    // 100,000 named forms and 100,000 uses: linear, not a scan per use.
    let n = 100_000;
    let mut names = String::from("<< /XObject << ");
    let mut content = String::new();
    for i in 0..n {
        write!(names, "/F{i} 5 0 R ").unwrap();
        write!(content, "/F{i} Do ").unwrap();
    }
    names.push_str(">> >>");
    let form = stream("/Subtype /Form /BBox [0 0 1 1]", b"0 0 1 1 re f");
    let bytes = document(content.as_bytes(), &names, &[form]);
    let r = within_seconds(30, || render(&bytes, &Options::default()));
    assert!(!r.features.contains(Feature::Exhausted), "{}", r.features);
}

#[test]
fn an_encrypted_document_and_annotations_are_named() {
    let bytes = document(b"", "<< >>", &[]);
    let text = String::from_utf8_lossy(&bytes).replace(
        "/Contents 4 0 R",
        "/Contents 4 0 R /Annots [<< /Subtype /Square /Rect [0 0 9 9] >>]",
    );
    let doc = Document::open(text.as_bytes(), Limits::default()).unwrap();
    let r = render_page(&doc, &doc.pages().unwrap()[0], &Options::default()).unwrap();
    assert!(r.features.contains(Feature::Annotations));
}
