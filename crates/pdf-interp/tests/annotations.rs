//! Annotations: which appearance is drawn, where it goes, what is left out, and what is said of it.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{document_from, render, stream};

/// An appearance 10 units square, all of it `colour` (an `rg` operand list).
fn square(colour: &str) -> Vec<u8> {
    stream("/Subtype /Form /BBox [0 0 10 10]", format!("{colour} rg 0 0 10 10 re f").as_bytes())
}

/// A Letter page with `page` in its dictionary, showing `content`, with `annots` on it. Objects 5, 6
/// and 7 are a red, a green and a blue appearance; `more` come after.
fn annotated(page: &str, content: &str, annots: &str, more: &[Vec<u8>]) -> Rendered {
    let mut objects =
        vec![stream("", content.as_bytes()), square("1 0 0"), square("0 1 0"), square("0 0 1")];
    objects.extend(more.iter().cloned());
    let page = format!("/MediaBox [0 0 612 792] /Contents 4 0 R /Annots [{annots}] {page}");
    render(&document_from(&page, &objects), &Options::default())
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const PAPER: [u8; 3] = [255; 3];

/// The colour at `(x, y)` in points from the lower left of the page as shown.
fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, r.pixmap.height() - 1 - y).unwrap().0
}

#[test]
fn an_appearance_fills_its_rectangle_over_the_page() {
    // 10 units square, onto 100 by 50 points; the page's own blue fill lies beneath, and the clip,
    // the transform and the save the content leaves behind do not touch it.
    let r = annotated(
        "",
        "0 0 1 rg 0 0 612 792 re f q 0.1 0 0 0.1 0 0 cm 0 0 5 5 re W n",
        "<< /Subtype /Square /Rect [200 150 100 100] /AP << /N 5 0 R >> >>",
        &[],
    );
    assert_eq!([at(&r, 101, 101), at(&r, 198, 148)], [RED; 2], "all of it");
    assert_eq!([at(&r, 98, 101), at(&r, 101, 152), at(&r, 202, 148)], [BLUE; 3], "and no more");
    assert!(r.features.is_empty(), "{}", r.features);
}

#[test]
fn an_appearance_blends_with_the_paper_and_the_page_with_itself_only() {
    let form = stream(
        "/Subtype /Form /BBox [0 0 10 10] /Resources << /ExtGState << /D << /BM /Difference >> >> >>",
        b"/D gs 1 1 0 rg 0 0 10 10 re f",
    );
    let r = annotated(
        "/Resources << /ExtGState << /D << /BM /Difference >> >> >>",
        "/D gs 1 1 0 rg 300 300 100 100 re f",
        "<< /Subtype /Square /Rect [100 100 200 200] /AP << /N 8 0 R >> >>",
        &[form],
    );
    assert_eq!(at(&r, 150, 150), BLUE, "white less yellow");
    assert_eq!(at(&r, 350, 350), [255, 255, 0], "nothing less yellow");
    assert_eq!(at(&r, 50, 50), PAPER);
}

#[test]
fn the_appearances_matrix_is_undone_by_the_fit() {
    // Turned a quarter and moved far off: its box still lands on the rectangle, turned. The upper
    // half is green.
    let turned = stream(
        "/Subtype /Form /BBox [0 0 10 20] /Matrix [0 1 -1 0 500 500]",
        b"1 0 0 rg 0 0 10 20 re f 0 1 0 rg 0 10 10 10 re f",
    );
    let r = annotated(
        "",
        "",
        "<< /Subtype /Stamp /Rect [100 100 140 120] /AP << /N 8 0 R >> >>",
        &[turned],
    );
    assert_eq!([at(&r, 105, 110), at(&r, 135, 110)], [GREEN, RED]);
}

#[test]
fn the_state_shown_is_the_named_one() {
    let states = "/AP << /N << /On 5 0 R /Off 6 0 R /Else 7 0 R >> /D 7 0 R >>";
    for (entries, want) in [
        ("/AS /On", RED),
        ("/AS /Off", GREEN),
        ("", GREEN),
        ("/V /On", RED),
        ("/V /Nobody", GREEN),
        ("/Parent << /V /Else >>", BLUE),
        ("/AS /On /V /Else", RED),
    ] {
        let r = annotated(
            "",
            "",
            &format!(
                "<< /Subtype /Widget /FT /Btn /T (a) /Rect [100 100 120 120] {states} {entries} >>"
            ),
            &[],
        );
        assert_eq!(at(&r, 110, 110), want, "{entries}");
    }
}

#[test]
fn hidden_ones_and_popups_are_left_out_and_not_missed() {
    let shown = |entries: &str| {
        let r = annotated(
            "",
            "",
            &format!("<< /Rect [100 100 120 120] /AP << /N 5 0 R >> {entries} >>"),
            &[],
        );
        assert!(r.features.is_empty(), "{entries}: {}", r.features);
        at(&r, 110, 110)
    };
    assert_eq!(shown("/Subtype /Stamp /F 4"), RED);
    assert_eq!(shown("/Subtype /Stamp /F 2"), PAPER, "hidden");
    assert_eq!(shown("/Subtype /Stamp /F 32"), PAPER, "not on a screen");
    assert_eq!(shown("/Subtype /Popup"), PAPER, "a note's window");
}

#[test]
fn form_fields_are_drawn_over_the_other_annotations() {
    let r = annotated(
        "",
        "",
        "<< /Subtype /Widget /FT /Btn /T (a) /Rect [100 100 120 120] /AP << /N 5 0 R >> >> \
         << /Subtype /Stamp /Rect [100 100 120 120] /AP << /N 6 0 R >> >> \
         << /Subtype /Stamp /Rect [115 100 140 120] /AP << /N 7 0 R >> >>",
        &[],
    );
    assert_eq!([at(&r, 110, 110), at(&r, 130, 110)], [RED, BLUE]);
}

#[test]
fn one_that_does_not_turn_with_the_page_stands_upright() {
    // Page turned a quarter clockwise: (100, 200) of the page shows at (200, 612 - 100). The
    // rectangle keeps its upper left corner, (100, 240), and runs right and down from there on the
    // turned page: 20 wide, 40 high.
    let show = |flags: u32| {
        annotated(
            "/Rotate 90",
            "",
            &format!("<< /Subtype /Text /F {flags} /Rect [100 200 120 240] /AP << /N 5 0 R >> >>"),
            &[],
        )
    };
    let (turned, upright) = (show(0), show(16));
    // Turned with the page it covers x 200 to 240 and y 492 to 512.
    assert_eq!([at(&turned, 202, 495), at(&turned, 238, 510)], [RED; 2]);
    assert_eq!([at(&upright, 242, 510), at(&upright, 258, 474)], [RED; 2]);
    assert_eq!([at(&upright, 238, 510), at(&upright, 262, 500)], [PAPER; 2]);
}

#[test]
fn what_carries_no_appearance_is_named_unless_nothing_is_missing() {
    let named = |entries: &str| {
        let r = annotated("", "", &format!("<< /Rect [100 100 120 120] {entries} >>"), &[]);
        assert_eq!(at(&r, 110, 110), PAPER);
        r.features.contains(Feature::Annotations)
    };
    assert!(named("/Subtype /FreeText /Contents (text)"));
    assert!(named("/Subtype /Ink"));
    assert!(named("/Subtype /Widget /FT /Tx /T (a) /V (text)"));
    assert!(named("/Subtype /Widget /T (a) /Parent << /FT /Tx /V (text) >>"));
    assert!(named("/Subtype /Widget /FT /Tx /T (a) /MK << /BC [0] >>"));
    assert!(!named("/Subtype /Widget /FT /Tx /T (a) /V ()"));
    assert!(!named("/Subtype /Widget /FT /Tx /T (a)"));
    assert!(!named("/Subtype /Link"));
}

#[test]
fn broken_ones_are_reported_and_the_rest_drawn() {
    // No rectangle, a box that is not one, an appearance that shows itself; then a good one.
    let itself = stream(
        "/Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /X 8 0 R >> >>",
        b"0 0 1 rg 0 0 10 10 re f /X Do",
    );
    let r = annotated(
        "",
        "",
        "<< /Subtype /Stamp /AP << /N 5 0 R >> >> \
         << /Subtype /Stamp /Rect [0 0 1] /AP << /N 5 0 R >> >> \
         << /Subtype /Stamp /Rect [200 200 220 220] /AP << /N 8 0 R >> >> \
         << /Subtype /Stamp /Rect [300 300 320 320] /AP << /N 9 0 R >> >> 17 \
         << /Subtype /Stamp /Rect [100 100 120 120] /AP << /N 5 0 R >> >>",
        &[itself, stream("/Subtype /Form", b"0 0 10 10 re f")],
    );
    assert!(r.features.contains(Feature::Damaged));
    assert_eq!([at(&r, 210, 210), at(&r, 310, 310), at(&r, 110, 110)], [BLUE, PAPER, RED]);
}

#[test]
fn a_widget_is_drawn_as_part_of_a_field_with_a_type_and_a_name() {
    let shown = |entries: &str, more: &[Vec<u8>]| {
        let widget = "/Subtype /Widget /Rect [100 100 120 120] /AP << /N 5 0 R >>";
        let r = annotated("", "", &format!("<< {widget} {entries} >>"), more);
        assert!(r.features.is_empty(), "{entries}: {}", r.features);
        at(&r, 110, 110)
    };
    assert_eq!(shown("/FT /Btn /T (a)", &[]), RED);
    assert_eq!(shown("/FT /Btn", &[]), PAPER);
    assert_eq!(shown("/T (a)", &[]), PAPER);
    // Inherited, from as far up as they are; and a tree that is a circle ends.
    let named = b"<< /T (form) /Parent 9 0 R >>".to_vec();
    let typed = b"<< /FT /Tx /Parent 8 0 R >>".to_vec();
    assert_eq!(shown("/Parent 8 0 R", &[named.clone(), typed]), RED);
    assert_eq!(shown("/Parent 8 0 R", &[named, b"<< /Parent 8 0 R >>".to_vec()]), PAPER);
}

#[test]
fn a_form_that_wants_its_fields_made_anew_is_named() {
    let asks = |entry: &str| {
        let widget = "/Subtype /Widget /FT /Tx /T (a) /Rect [100 100 120 120] /AP << /N 5 0 R >>";
        let page = format!("/MediaBox [0 0 612 792] /Contents 4 0 R /Annots [<< {widget} >>]");
        let bytes = document_from(&page, &[stream("", b""), square("1 0 0")]);
        // The catalog is the first object: its new entry leaves the table of offsets wrong, which
        // the reader repairs.
        let text = String::from_utf8(bytes).unwrap();
        let text = text.replacen("/Catalog", &format!("/Catalog /AcroForm << {entry} >>"), 1);
        let r = render(text.as_bytes(), &Options::default());
        assert_eq!(at(&r, 110, 110), RED, "drawn as it is all the same");
        r.features.contains(Feature::Annotations)
    };
    assert!(asks("/NeedAppearances true"));
    assert!(!asks("/NeedAppearances false"));
    assert!(!asks(""));
}

#[test]
fn lines_and_marks_without_an_appearance_are_given_one() {
    let look = |entries: &str| {
        let r = annotated("", "0.5 1 1 rg 0 0 612 792 re f", &format!("<< {entries} >>"), &[]);
        assert!(r.features.is_empty(), "{entries}: {}", r.features);
        r
    };
    let page = [128, 255, 255];
    // A red line 10 wide within the rectangle, around blue.
    let r = look("/Subtype /Square /Rect [100 100 200 200] /C [1 0 0] /IC [0 0 1] /BS << /W 10 >>");
    assert_eq!([at(&r, 99, 150), at(&r, 105, 150), at(&r, 150, 150)], [page, RED, BLUE]);
    // A circle leaves the corners; no colour for the line, none for the inside.
    let r = look("/Subtype /Circle /Rect [100 100 200 200] /C [] /IC [0 1 0]");
    assert_eq!([at(&r, 150, 150), at(&r, 105, 105), at(&r, 103, 150)], [GREEN, page, GREEN]);
    let r = look("/Subtype /Circle /Rect [100 100 200 200]");
    assert_eq!(at(&r, 150, 150), page);
    assert!(at(&r, 100, 150)[1] < 10, "a black line, but for its smooth edge");
    // Ink reaches half its width past the rectangle around its points.
    let r = look(
        "/Subtype /Ink /Rect [100 100 200 100] /C [1 0 0] /Border [0 0 8] /InkList [[100 100 200 100] [5]]",
    );
    assert_eq!([at(&r, 150, 102), at(&r, 150, 97), at(&r, 150, 105)], [RED, RED, page]);
    // Marks on two pieces of text: a highlight lets the page through, as Multiply does.
    let quads = "/QuadPoints [100 120 200 120 100 100 200 100 100 90 150 90 100 70 150 70]";
    let r = look(&format!("/Subtype /Highlight {quads}"));
    assert_eq!(
        [at(&r, 190, 110), at(&r, 140, 80), at(&r, 190, 80)],
        [[128, 255, 0], [128, 255, 0], page]
    );
    let r = look(&format!("/Subtype /StrikeOut {quads} /C [1 0 0]"));
    assert_eq!([at(&r, 150, 115), at(&r, 190, 80)], [page; 2]);
    assert!(at(&r, 150, 110) != page && at(&r, 120, 80) != page);
}

#[test]
fn waves_across_an_endless_line_end() {
    let quad = "0 9000000000 9000000000 9000000000 0 0 9000000000 0 ".repeat(200);
    let r = annotated("", "", &format!("<< /Subtype /Squiggly /QuadPoints [{quad}] >>"), &[]);
    assert!(r.work < 1 << 27);
}
