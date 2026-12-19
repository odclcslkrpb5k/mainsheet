//! Text: what is drawn, where the pen moves, what is reported, and that hostile text stays
//! bounded.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{document, render, stream};

const HELVETICA: &[u8] =
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

/// A Letter page showing `content` with /F1 as Helvetica (substituted) and `/F2` as `extra`.
fn page(content: &str, extra: &[u8]) -> Rendered {
    let mut objects = vec![HELVETICA.to_vec()];
    if !extra.is_empty() {
        objects.push(extra.to_vec());
    }
    render(
        &document(content.as_bytes(), "<< /Font << /F1 5 0 R /F2 6 0 R >> >>", &objects),
        &Options::default(),
    )
}

/// Ink (darkness, summed over red) in the page's pixel rectangle `x0..x1 × y0..y1`.
fn ink(r: &Rendered, x0: u32, y0: u32, x1: u32, y1: u32) -> u64 {
    let mut sum = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += u64::from(255 - r.pixmap.pixel(x, y).unwrap().0[0]);
        }
    }
    sum
}

/// The leftmost column with ink in rows `y0..y1`.
fn left_edge(r: &Rendered, y0: u32, y1: u32) -> Option<u32> {
    (0..r.pixmap.width()).find(|&x| ink(r, x, y0, x + 1, y1) > 0)
}

// Page y is 792 at the top; text at y = 100 sits around pixel row 692.
const ROWS: (u32, u32) = (660, 700);

#[test]
fn a_substituted_font_draws_and_says_so() {
    let r = page("BT /F1 24 Tf 10 100 Td (Hello) Tj ET", b"");
    assert!(ink(&r, 0, ROWS.0, 200, ROWS.1) > 10_000);
    assert!(r.features.contains(Feature::FontSubstituted), "{}", r.features);
    assert!(!r.features.contains(Feature::Text));
}

#[test]
fn symbol_has_no_substitute() {
    let symbol = b"<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>";
    let r = page("BT /F2 24 Tf 10 100 Td (abc) Tj ET", symbol);
    assert_eq!(ink(&r, 0, ROWS.0, 200, ROWS.1), 0);
    assert!(r.features.contains(Feature::FontMissing));
}

/// The column where the visible part of `show` begins, after `setup`, at x = 0, y = 100: text
/// shown before the measured glyph uses mode 3 (invisible), so the edge found is where the pen
/// had moved to.
fn pen(setup: &str, show: &str, extra: &[u8]) -> u32 {
    let r = page(&format!("BT {setup} 0 100 Td {show} ET"), extra);
    left_edge(&r, ROWS.0, ROWS.1).unwrap()
}

#[test]
fn widths_from_the_dictionary_move_the_pen() {
    let zero = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 65 /Widths [0] >>";
    // A width of 0: the visible x starts where the hidden A did.
    assert_eq!(pen("/F2 20 Tf", "3 Tr (A) Tj 0 Tr (x) Tj", zero), pen("/F2 20 Tf", "(x) Tj", zero));
    // Helvetica's own width for A, 667: 13.34 pt further at 20 pt.
    let moved = pen("/F1 20 Tf", "3 Tr (A) Tj 0 Tr (x) Tj", b"");
    let unmoved = pen("/F1 20 Tf", "(x) Tj", b"");
    assert!((13..=14).contains(&(moved - unmoved)), "{moved} vs {unmoved}");
}

#[test]
fn spacing_scaling_and_adjustments_move_the_pen_as_specified() {
    let after_a = |setup: &str| pen(&format!("/F1 20 Tf {setup}"), "3 Tr (A) Tj 0 Tr (x) Tj", b"");
    let plain = after_a("");
    assert_eq!(after_a("10 Tc"), plain + 10, "character spacing");
    let adjusted = pen("/F1 20 Tf", "3 Tr (A) Tj 0 Tr [-500 (x)] TJ", b"");
    assert_eq!(adjusted, plain + 10, "a TJ adjustment of -500 at 20 pt");
    let spaced = |setup: &str| pen(&format!("/F1 20 Tf {setup}"), "3 Tr (A ) Tj 0 Tr (x) Tj", b"");
    assert_eq!(spaced("10 Tw"), spaced("") + 10, "word spacing applies to the space");
    assert_eq!(after_a("10 Tw"), plain, "no space, no word spacing");
    let wide = after_a("200 Tz");
    assert!((13..=15).contains(&(wide - plain)), "Tz 200 doubles A's advance: {wide} vs {plain}");
}

#[test]
fn invisible_text_moves_the_pen_without_ink() {
    let r = page("BT /F1 24 Tf 3 Tr 10 100 Td (Hidden) Tj 0 Tr (Shown) Tj ET", b"");
    let edge = left_edge(&r, ROWS.0, ROWS.1).unwrap();
    assert!(edge > 60, "the visible text starts after the hidden word: {edge}");
}

#[test]
fn clipping_text_clips_what_follows_until_restored() {
    // A page fill after a clip by "W" at 200 pt: ink only inside the letter's bounds.
    let r = page("q BT 7 Tr /F1 200 Tf 10 100 Td (W) Tj ET 0 0 612 792 re f Q", b"");
    assert!(ink(&r, 0, 0, 612, 400) == 0, "nothing far above the letter");
    assert!(ink(&r, 10, 560, 200, 700) > 100_000, "the letter's area is inked");
    // After Q the clip is gone.
    let r = page("q BT 7 Tr /F1 200 Tf 10 100 Td (W) Tj ET Q 0 0 612 792 re f", b"");
    assert!(ink(&r, 0, 0, 612, 100) > 0);
    // A clipping mode with nothing shown leaves the clip alone.
    let r = page("q BT 7 Tr ET 0 0 612 792 re f Q", b"");
    assert!(ink(&r, 0, 0, 612, 100) > 0);
}

#[test]
fn a_font_is_read_once_per_object() {
    let twice = page("BT /F1 12 Tf (a) Tj /F1 12 Tf (a) Tj ET", b"").work;
    let each = page("BT /F1 12 Tf (a) Tj /F2 12 Tf (a) Tj ET", HELVETICA).work;
    assert!(twice < each, "{twice} against {each}");
}

#[test]
fn fonts_not_drawn_yet_are_reported() {
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << >> /Encoding << >> /FirstChar 0 /LastChar 0 /Widths [0] >>";
    assert!(page("BT /F2 12 Tf (a) Tj ET", type3).features.contains(Feature::Text));
    let type0 =
        b"<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [] >>";
    assert!(page("BT /F2 12 Tf (a) Tj ET", type0).features.contains(Feature::Text));
    // Text with no font selected at all.
    assert!(page("BT (a) Tj ET", b"").features.contains(Feature::Text));
}

#[test]
fn a_damaged_embedded_program_falls_back_to_a_substitute() {
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 7 0 R >>";
    let mut objects = vec![HELVETICA.to_vec(), font.to_vec()];
    objects.push(b"<< /Type /FontDescriptor /Flags 32 /FontFile2 8 0 R >>".to_vec());
    objects.push(stream("", b"\x00\x01\x00\x00 not really a font"));
    let r = render(
        &document(
            b"BT /F2 24 Tf 10 100 Td (Arial) Tj ET",
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    );
    assert!(ink(&r, 0, ROWS.0, 200, ROWS.1) > 0);
    assert!(r.features.contains(Feature::FontSubstituted));
}

#[test]
fn hostile_sizes_and_floods_stay_bounded() {
    for size in ["1e30", "-1e30", "0", "99999999999999999999"] {
        let r = page(&format!("BT /F1 {size} Tf 10 100 Td (Big) Tj ET"), b"");
        assert!(!r.features.contains(Feature::Damaged), "{size}: {}", r.features);
    }
    // A million glyphs on a small budget: stops, says so.
    let content = format!("BT /F1 12 Tf 10 100 Td ({}) Tj ET", "W".repeat(1 << 20));
    let doc = document(content.as_bytes(), "<< /Font << /F1 5 0 R >> >>", &[HELVETICA.to_vec()]);
    let r = render(&doc, &Options { budget: 1 << 22, budget_per_pixel: 0, ..Options::default() });
    assert!(r.features.contains(Feature::Exhausted));
}
