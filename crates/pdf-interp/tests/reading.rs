//! A page's text: its words and lines, what is selected, what is found, and where.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::page_text;
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_text::{PageText, Unit};
use support::{document_from, stream};

/// The text of a page 400 points wide and 200 high that shows `content`. F1 is Courier, whose letters are
/// all 0.6 of its size wide; F2 is `font`, which may refer to `more`, objects from 6 on.
fn page_with(content: &str, font: &str, more: &[Vec<u8>]) -> PageText {
    let courier = "/Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding";
    let resources = format!("/Font << /F1 << {courier} >> /F2 5 0 R >>");
    let mut objects = vec![stream("", content.as_bytes()), font.as_bytes().to_vec()];
    objects.extend(more.iter().cloned());
    let page = format!("/MediaBox [0 0 400 200] /Contents 4 0 R /Resources << {resources} >>");
    let bytes = document_from(&page, &objects);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    page_text(&doc, doc.pages().unwrap().first().unwrap())
}

fn page(content: &str) -> PageText {
    page_with(content, "null", &[])
}

fn all(text: &PageText) -> String {
    text.text(0..text.len())
}

/// What the code 1 of a composite font says whose `/ToUnicode` has `map` in it.
fn said(map: &str, shown: &str) -> String {
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>";
    let below = "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /X /DW 500 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>";
    let more = [below.as_bytes().to_vec(), stream("", map.as_bytes())];
    all(&page_with(&format!("BT /F2 10 Tf 50 100 Td {shown} Tj ET"), font, &more))
}

#[test]
fn words_and_lines_are_told_by_where_letters_stand() {
    // Letters 6 points wide at size 10. A gap of 1 is none, of 3 a space; a line down is a line.
    for (content, want) in [
        ("BT /F1 10 Tf 10 100 Td (one two) Tj 0 -12 Td (three) Tj ET", "one two\nthree"),
        ("BT /F1 10 Tf 10 100 Td [(on) -100 (e) -300 (two)] TJ ET", "one two"),
        ("BT /F1 10 Tf 10 100 Td (one ) Tj 27 0 Td (two) Tj ET", "one two"),
        // Raised a little, as an exponent is; and set back a little, as an accent is.
        ("BT /F1 10 Tf 10 100 Td (x) Tj 3 Ts (2) Tj ET", "x2"),
        ("BT /F1 10 Tf 10 100 Td [(e) 400 (')] TJ ET", "e'"),
        // Two columns on one line, and back to the left on the same height.
        ("BT /F1 10 Tf 10 100 Td (a) Tj 200 0 Td (b) Tj ET", "a b"),
        ("BT /F1 10 Tf 210 100 Td (b) Tj -200 0 Td (a) Tj ET", "b\na"),
        // Upwards, and a word that turns.
        ("BT /F1 10 Tf 0 1 -1 0 50 50 Tm (up up) Tj ET", "up up"),
        ("BT /F1 10 Tf 10 100 Td (a) Tj 0 1 -1 0 16 100 Tm (b) Tj ET", "a\nb"),
        // Scaled by the matrix and not the font; not shown, as under a scan.
        ("10 0 0 10 0 0 cm BT /F1 1 Tf 3 Tr 1 10 Td [(a) -300 (b)] TJ ET", "a b"),
        ("BT /F1 0 Tf 10 100 Td (ab) Tj ET", "ab"),
        ("0 0 1 rg 0 0 400 200 re f", ""),
    ] {
        assert_eq!(all(&page(content)), want, "{content}");
    }
}

#[test]
fn a_line_shown_twice_to_look_bold_is_read_once() {
    let twice = |dx: f64| {
        format!(
            "BT /F1 10 Tf 10 100 Td (Total sum) Tj ET BT /F1 10 Tf {} 100 Td (Total sum) Tj ET",
            10.0 + dx
        )
    };
    assert_eq!(all(&page(&twice(0.4))), "Total sum");
    assert_eq!(all(&page(&twice(0.0))), "Total sum");
    // Beside it is another.
    assert_eq!(all(&page(&twice(60.0))), "Total sum Total sum");
}

#[test]
fn letters_are_what_the_font_says_they_are() {
    let named = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [65 /fi /T_h.alt /uni0416 /nosuchname] >> >>";
    let text = page_with("BT /F2 10 Tf 10 100 Td (ABCDE) Tj ET", named, &[]);
    assert_eq!(all(&text), "fiTh\u{416}\u{fffd}E");
    // /ToUnicode: a character, several, a range of them; what it leaves out is guessed by
    // the usual order of glyphs, as the font is not in the document.
    let map = "1 beginbfchar <0001> <0041> <0002> <00660066> endbfchar 1 beginbfrange <0003> <0005> <00780061> endbfrange";
    assert_eq!(said(map, "<00010002000300050009>"), "Affxaxc&");
}

#[test]
fn what_is_written_from_the_right_is_read_from_the_right() {
    let map =
        "1 beginbfrange <0001> <0005> <05D0> endbfrange 1 beginbfchar <0006> <0020> endbfchar";
    // Placed from the left, as most writers do: the last letter first.
    assert_eq!(
        said(map, "<0003000200010006000500040009>"),
        "\u{5d3}\u{5d4} \u{5d0}\u{5d1}\u{5d2}&"
    );
    // Placed from the right, each letter before the last.
    let shown = "<0001> Tj -5 0 Td <0002> Tj -5 0 Td <0003>";
    assert_eq!(said(map, shown), "\u{5d0}\u{5d1}\u{5d2}");
}

#[test]
fn text_in_a_predefined_cmap_is_read_though_its_font_is_missing() {
    let read = |encoding: &str, ordering: &str, shown: &str| {
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /{encoding} /DescendantFonts [6 0 R] >>"
        );
        let below = format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 2 >> >>"
        );
        all(&page_with(
            &format!("BT /F2 10 Tf 50 100 Td {shown} Tj ET"),
            &font,
            &[below.into_bytes()],
        ))
    };
    assert_eq!(read("90ms-RKSJ-H", "Japan1", "<82A082A24A4953>"), "\u{3042}\u{3044}JIS");
    assert_eq!(read("GBK-EUC-H", "GB1", "<C4BFC2BC>"), "\u{76ee}\u{5f55}");
    assert_eq!(read("ETen-B5-H", "CNS1", "<A440>"), "\u{4e00}");
    assert_eq!(read("KSCms-UHC-H", "Korea1", "<B0A1>"), "\u{ac00}");
    // By glyph number alone, for a collection that is known.
    assert_eq!(read("Identity-H", "Japan1", "<034B>"), "\u{3042}");
}

#[test]
fn vertical_writing_is_read_down_its_lines() {
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode /Identity-H >>";
    let below = "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /X /DW 1000 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>";
    let content = "BT /F2 10 Tf 200 150 Td <0061006200630064> Tj -20 0 Td <00650066> Tj ET";
    let text = page_with(content, font, &[below.as_bytes().to_vec()]);
    assert_eq!(all(&text), "abcd\nef");
    // From 50 down, 10 a letter, and 5 to each side of the line.
    let [line] = *text.bounds(0..4).as_slice() else { panic!("not one box") };
    let want = [195.0, 50.0, 205.0, 90.0];
    assert!(line.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01), "{line:?}");
    assert_eq!(text.text(text.between((200.0, 61.0), (200.0, 79.0), Unit::Letters)), "bc");
}

#[test]
fn a_selection_runs_between_two_places_in_reading_order() {
    let text = page("BT /F1 10 Tf 10 100 Td (one, two) Tj 0 -12 Td (three four) Tj ET");
    let of = |from, to, unit| text.text(text.between(from, to, unit));
    // Letter n of the first line begins at 10 + 6 n; its line stands 100 from the top.
    assert_eq!(of((16.0, 98.0), (28.5, 98.0), Unit::Letters), "ne");
    assert_eq!(of((28.5, 98.0), (16.0, 98.0), Unit::Letters), "ne", "either way round");
    assert_eq!(of((45.0, 98.0), (22.5, 110.0), Unit::Letters), "wo\nth");
    assert_eq!(of((16.0, 98.0), (16.5, 98.0), Unit::Letters), "", "no letter's middle passed");
    // Beside the text, the nearest counts.
    assert_eq!(of((0.0, 0.0), (399.0, 199.0), Unit::Letters), "one, two\nthree four");
    for (x, word) in [(12.0, "one"), (29.0, ","), (35.0, " "), (45.0, "two")] {
        assert_eq!(of((x, 98.0), (x, 98.0), Unit::Words), word, "at {x}");
    }
    assert_eq!(of((12.0, 98.0), (12.0, 110.0), Unit::Words), "one, two\nthree");
    assert_eq!(of((45.0, 98.0), (45.0, 98.0), Unit::Lines), "one, two");
    assert_eq!(page("").between((0.0, 0.0), (9.0, 9.0), Unit::Lines), 0..0);
}

#[test]
fn what_is_selected_is_shown_where_it_is() {
    let text = page("BT /F1 10 Tf 10 100 Td (one two) Tj 0 -12 Td (three) Tj ET");
    let near = |got: Vec<[f64; 4]>, want: &[[f64; 4]]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().flatten().zip(want.iter().flatten()) {
            assert!((g - w).abs() < 0.01, "{got:?} against {want:?}");
        }
    };
    // A box a line, from 8 above the line to 2 below.
    near(text.bounds(4..10), &[[34.0, 92.0, 52.0, 102.0], [10.0, 104.0, 22.0, 114.0]]);
    near(text.bounds(0..0), &[]);
    // Upright text has a box a line too, and slanted text one a letter.
    let up = page("BT /F1 10 Tf 0 1 -1 0 50 50 Tm (up) Tj ET");
    near(up.bounds(0..2), &[[42.0, 138.0, 52.0, 150.0]]);
    let slanted = page("BT /F1 10 Tf 0.8 0.6 -0.6 0.8 50 50 Tm (abc) Tj ET");
    assert_eq!(slanted.bounds(0..3).len(), 3);
}

#[test]
fn words_are_found_whatever_their_case_quotes_and_line_ends() {
    let text = page(
        "BT /F1 10 Tf 10 100 Td (It\\222s an Infor-) Tj 0 -12 Td (mation  Well-) Tj 0 -12 Td (known) Tj ET",
    );
    let find =
        |wanted| -> Vec<String> { text.find(wanted).into_iter().map(|r| text.text(r)).collect() };
    assert_eq!(find("it's an"), ["It\u{2019}s an"]);
    assert_eq!(find("INFORMATION"), ["Infor-\nmation"]);
    assert_eq!(find("infor-mation"), ["Infor-\nmation"]);
    assert_eq!(find("information well"), ["Infor-\nmation  Well"]);
    assert_eq!(find("well-known"), ["Well-\nknown"]);
    assert_eq!(find("  n   I "), ["n I"], "blanks count as one, and none at the ends");
    assert_eq!(find("an"), ["an"]);
    assert_eq!(find("n"), ["n", "n", "n", "n", "n"]);
    for nothing in ["", "  ", "informational", "wellknownx", "known more"] {
        assert_eq!(find(nothing), [""; 0], "{nothing:?}");
    }
    // One after another, not one in another.
    let aaa = page("BT /F1 10 Tf 10 100 Td (aaaaa) Tj ET");
    assert_eq!(aaa.find("aa"), [0..2, 2..4]);
}
