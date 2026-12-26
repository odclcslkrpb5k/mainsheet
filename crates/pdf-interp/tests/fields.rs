//! Form fields and free text without a look of their own: what is shown of what they hold, and where; and
//! files that make this costly.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, PageText, Rendered};
use mainsheet_pdf_syntax::{Document, Limits};
use support::{render, stream, whole};

const PAPER: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];
const BLACK: [u8; 3] = [0; 3];

/// The bar behind a chosen item.
const BAR: [u8; 3] = [0, 51, 113];

/// A page 200 points square with `annots`, in a document whose form holds `form`. Object 4 is a red square,
/// and `more` come after.
fn document(form: &str, annots: &str, more: &[Vec<u8>]) -> Vec<u8> {
    let mut bodies = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << {form} >> >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [{annots}] >>")
            .into_bytes(),
        stream("/Subtype /Form /BBox [0 0 10 10]", b"1 0 0 rg 0 0 10 10 re f"),
    ];
    bodies.extend(more.iter().cloned());
    whole(&bodies)
}

/// A form whose text is Courier, ten points: six wide each.
const FORM: &str = "/DA (/C 10 Tf 0 g) /DR << /Font << /C << /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >> >> >>";

/// One field, 100 points by 20 at (50, 100), without a border to be seen.
fn field(entries: &str) -> Vec<u8> {
    let annot = format!("<< /Subtype /Widget /T (a) /Rect [50 100 150 120] {entries} >>");
    document(FORM, &annot, &[])
}

fn drawn(bytes: &[u8]) -> Rendered {
    let r = render(bytes, &Options::default());
    assert!(!r.features.contains(Feature::Annotations), "{}", r.features);
    r
}

fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 199 - y).unwrap().0
}

/// The page's letters.
fn letters(bytes: &[u8]) -> String {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let text = PageText::of(&doc, doc.pages().unwrap().first().unwrap());
    text.text(0..text.len())
}

/// The page's letters, and where those of `part` lie.
fn text(bytes: &[u8], part: &str) -> (String, [f64; 4]) {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let text = PageText::of(&doc, doc.pages().unwrap().first().unwrap());
    let all = text.text(0..text.len());
    let start = all.find(part).unwrap();
    let start = all.get(..start).unwrap().chars().count();
    let bounds = text.bounds(start..start + part.chars().count());
    // These count from the top of the page.
    let [x0, y0, x1, y1] = *bounds.first().unwrap();
    (all, [x0, 200.0 - y1, x1, 200.0 - y0])
}

#[test]
fn a_value_stands_where_its_field_puts_it() {
    // One point of border on each side; "four" is 24 points wide.
    let place = |entries: &str| text(&field(&format!("/FT /Tx /V (four) {entries}")), "four").1;
    let near = |got: f64, want: f64| assert!((got - want).abs() < 0.1, "{got}, not {want}");
    let [x0, y0, x1, y1] = place("");
    near(x0, 51.0);
    near(x1, 75.0);
    // The box of the text counts, not how high the reader takes its letters for.
    assert!((f64::midpoint(y0, y1) - 110.0).abs() < 0.5, "{y0} {y1}");
    near(place("/Q 1")[0], 88.0);
    near(place("/Q 2")[0], 125.0);
    // The entries of the field above it count for it too.
    near(place("/Parent << /Q 2 >>")[0], 125.0);
    // Several lines begin at the top.
    let (one, several) = (place(""), place("/Ff 4096"));
    assert!(several[3] > one[3] + 1.0, "{one:?} {several:?}");
    // As its own appearance says, or as large as fits.
    near(place("/DA (/C 5 Tf)")[2], 63.0);
    let [x0, y0, x1, y1] = place("/DA (/C 0 Tf)");
    assert!(x1 - x0 > 24.0 && y1 - y0 <= 18.01, "{x0} {y0} {x1} {y1}");
}

#[test]
fn a_text_goes_on_in_another_line_only_where_it_may() {
    // Sixteen letters fit in 98 points.
    let entries = "/FT /Tx /V (twelve twelve twelve\r\nlast) /DA (/C 10 Tf)";
    let place = |entries: &str, part| text(&field(entries), part).1;
    let lines = format!("{entries} /Ff 4096");
    assert_eq!(letters(&field(&lines)).replace(" \n", "\n"), "twelve twelve\ntwelve\nlast");
    let (first, last) = (place(&lines, "twelve twelve"), place(&lines, "last"));
    // Two lines lie between, of which the first holds two words and the space after them.
    assert!((first[0] - last[0]).abs() < 0.1 && first[1] - last[3] > 5.0, "{first:?} {last:?}");
    // The ends of the lines are no letters, where there is to be one line.
    let one = place(entries, "last");
    assert!(one[0] > 140.0, "beyond the field: {one:?}");
}

#[test]
fn a_comb_has_a_cell_for_each_letter() {
    let entries = "/FT /Tx /Ff 16777216 /MaxLen 7 /V (123456789)";
    let (all, _) = text(&field(entries), "1");
    assert_eq!(all.replace(' ', ""), "1234567", "no more than there are cells");
    // 98 points in seven cells of 14: the letter in the middle of the second.
    let [x0, _, x1, _] = text(&field(entries), "2").1;
    assert!((f64::midpoint(x0, x1) - 72.0).abs() < 0.1, "{x0} {x1}");
    // Lines between them, a point wide: the first at 65.
    let r = drawn(&field("/FT /Tx /Ff 16777216 /MaxLen 7 /MK << /BC [1 0 0] >>"));
    assert_eq!(
        [64, 65, 60, 92, 93].map(|x| at(&r, x, 110)[2] < 200),
        [true, true, false, true, true]
    );
    // None but for text.
    let r = drawn(&field("/FT /Btn /Ff 16777216 /MaxLen 7 /MK << /BC [1 0 0] >>"));
    assert_eq!(at(&r, 65, 110), PAPER);
}

#[test]
fn a_password_shows_its_length_only() {
    assert_eq!(text(&field("/FT /Tx /Ff 8192 /V (secret)"), "*").0, "******");
}

#[test]
fn a_box_is_drawn_with_its_ground_and_border() {
    let r = |more: &str| drawn(&field(&format!("/FT /Tx {more}")));
    assert_eq!(at(&r(""), 50, 100), PAPER, "nothing asked for");
    let plain = r("/MK << /BC [0] /BG [1 0 0] >> /BS << /W 2 >>");
    assert_eq!([at(&plain, 50, 110), at(&plain, 51, 110)], [BLACK; 2]);
    assert_eq!([at(&plain, 52, 110), at(&plain, 147, 102)], [RED; 2]);
    assert_eq!([at(&plain, 49, 110), at(&plain, 150, 110)], [PAPER; 2]);
    let under = r("/MK << /BC [1 0 0] >> /BS << /W 2 /S /U >>");
    assert_eq!([at(&under, 100, 101), at(&under, 100, 119)], [RED, PAPER]);
    // Dashes of ten points: the left side goes up from the corner, 18 of them.
    let dashed = r("/MK << /BC [1 0 0] >> /BS << /W 2 /S /D /D [10 10] >>");
    assert_eq!([at(&dashed, 50, 105), at(&dashed, 50, 115)], [RED, PAPER]);
    // Raised: light above, half grey below, within the line.
    let raised = r("/MK << /BC [1 0 0] /BG [0] >> /BS << /W 2 /S /B >>");
    assert_eq!([at(&raised, 100, 119), at(&raised, 100, 117)], [RED, PAPER]);
    assert_eq!(at(&raised, 100, 102), [128; 3]);
    assert_eq!(at(&raised, 100, 110), BLACK);
}

#[test]
fn a_turned_field_is_written_along_its_side() {
    // As wide as the page has it high: its text begins at the lower right and goes up.
    let annot =
        "<< /Subtype /Widget /T (a) /FT /Tx /V (four) /MK << /R 90 >> /Rect [100 50 120 150] >>";
    let [x0, y0, x1, y1] = text(&document(FORM, annot, &[]), "four").1;
    assert!(x0 > 100.0 && x1 < 120.0, "{x0} {x1}");
    assert!((y0 - 51.0).abs() < 0.1 && (y1 - 75.0).abs() < 0.1, "{y0} {y1}");
}

#[test]
fn a_choice_shows_what_its_value_is_called() {
    let options = "/Opt [[(1) (one)] [(2) (two)] [(2) (deux)] (three)]";
    let combo = |more: &str| letters(&field(&format!("/FT /Ch /Ff 131072 {options} {more}")));
    assert_eq!(combo("/V (1)"), "one");
    assert_eq!(combo("/V (2)"), "two", "the first of a name");
    assert_eq!(combo("/V (2) /I [2]"), "deux", "or the one that is numbered");
    assert_eq!(combo("/V (2) /I [0]"), "two", "if it has the name");
    assert_eq!(combo("/V (three)"), "three");
    assert_eq!(combo("/V (own)"), "own", "one that is not in the list");
}

#[test]
fn a_list_shows_its_items_with_a_bar_behind_the_chosen() {
    // Items of 10 points in the 38 of the field: lines are as high as Courier's letters reach.
    let list = |more: &str| {
        let annot = format!(
            "<< /Subtype /Widget /T (a) /FT /Ch /Opt [(a) (b) (b) (c)] /Rect [50 80 150 120] {more} >>"
        );
        let bytes = document(FORM, &annot, &[]);
        // Each item's place, from the bars at its right.
        let r = drawn(&bytes);
        let bars: Vec<bool> = (80..120).rev().map(|y| at(&r, 140, y) == BAR).collect();
        let runs = bars.windows(2).filter(|w| matches!(w, [false, true])).count();
        (letters(&bytes).replace(['\n', ' '], ""), runs, bars.get(4) == Some(&true))
    };
    assert_eq!(list(""), ("abbc".to_owned(), 0, false));
    assert_eq!(list("/V (b)"), ("abbc".to_owned(), 1, false), "the first of a name");
    assert_eq!(list("/V [(a) (c)]"), ("abbc".to_owned(), 2, true));
    assert_eq!(list("/V (a) /I [2]"), ("abbc".to_owned(), 1, false), "a number is surer");
    assert_eq!(list("/TI 2").0, "bc");
}

#[test]
fn a_button_shows_its_caption_or_its_mark() {
    let button = |more: &str| field(&format!("/FT /Btn {more}"));
    let [x0, _, x1, _] = text(&button("/Ff 65536 /MK << /CA (four) >>"), "four").1;
    assert!((f64::midpoint(x0, x1) - 100.0).abs() < 0.1, "{x0} {x1}");
    let marked = |more: &str| {
        let r = drawn(&button(more));
        (50..150).any(|x| at(&r, x, 110) != PAPER)
    };
    assert!(marked("/AS /Yes"));
    assert!(marked("/Ff 32768 /AS /Yes"), "one of several");
    assert!(!marked("/AS /Off"));
    assert!(!marked(""));
}

#[test]
fn old_looks_give_way_only_where_the_form_says_so() {
    let look = |form: &str, entries: &str| {
        let annot = format!(
            "<< /Subtype /Widget /T (a) /Rect [50 100 150 120] /AP << /N 4 0 R >> {entries} >>"
        );
        at(&drawn(&document(&format!("{FORM} {form}"), &annot, &[])), 140, 110)
    };
    let anew = "/NeedAppearances true";
    assert_eq!(look("", "/FT /Tx /V (a)"), RED);
    assert_eq!(look("/NeedAppearances false", "/FT /Tx /V (a)"), RED);
    assert_eq!(look(anew, "/FT /Tx /V (a)"), PAPER);
    assert_eq!(look(anew, "/FT /Ch /Ff 131072 /V (a)"), PAPER);
    assert_eq!(look(anew, "/FT /Btn /Ff 65536 /MK << /CA (a) >>"), PAPER);
    // Pictures and states come with the file only.
    assert_eq!(look(anew, "/FT /Btn /Ff 65536 /MK << /CA (a) /I 4 0 R >>"), RED);
    assert_eq!(look(anew, "/FT /Btn /AS /Yes"), RED);
    assert_eq!(look(anew, "/FT /Sig"), RED);
}

#[test]
fn a_letter_the_fields_font_lacks_is_helveticas() {
    // Symbol has no Latin letters.
    let symbol = "/DA (/S 10 Tf) /DR << /Font << /S << /Type /Font /Subtype /Type1 /BaseFont /Symbol >> >> >>";
    let r = |value: &str| {
        let annot =
            format!("<< /Subtype /Widget /T (a) /FT /Tx /Rect [50 100 150 120] /V {value} >>");
        let bytes = document(symbol, &annot, &[]);
        (render(&bytes, &Options::default()).features.contains(Feature::FontMissing), bytes)
    };
    let (missing, bytes) = r("(abc)");
    assert!(!missing);
    assert_eq!(text(&bytes, "abc").0, "abc");
    // Polish, which no usual encoding of Helvetica has.
    let (missing, bytes) = r("<FEFF017C00F30142>");
    assert!(!missing);
    assert_eq!(letters(&bytes), "żół");
    assert!(!r("<FEFF4E2D>").0, "a Chinese one");
    assert!(r("<FEFF0915>").0, "none of the fonts has this, a Devanagari one");
}

#[test]
fn free_text_is_a_box_with_what_it_says() {
    let free = |more: &str| {
        let annot = format!(
            "<< /Subtype /FreeText /Rect [50 100 150 140] /DA (/C 10 Tf 0 0 1 rg) {more} >>"
        );
        document(FORM, &annot, &[])
    };
    let bytes = free("/C [1 0 0] /Contents (four) /BS << /W 2 >>");
    let r = drawn(&bytes);
    assert_eq!([at(&r, 50, 120), at(&r, 140, 120), at(&r, 49, 120)], [[0, 0, 255], RED, PAPER]);
    // From the top down, however many lines it takes.
    let top = |bytes: &[u8], part| text(bytes, part).1[3];
    let one = top(&bytes, "four");
    assert!((135.0..138.5).contains(&one), "{one}");
    let several = top(&free("/Contents (twelve twelve twelve) /BS << /W 2 >>"), "twelve");
    assert!((one - several).abs() < 0.1, "{one} {several}");
    let bare = drawn(&free("/Contents () /Border [0 0 0]"));
    assert_eq!([at(&bare, 50, 120), at(&bare, 100, 120)], [PAPER; 2]);
}

#[test]
fn a_note_has_a_sign() {
    let r = drawn(&document("", "<< /Subtype /Text /Rect [50 100 150 180] /Contents (a) >>", &[]));
    assert_eq!([at(&r, 52, 106), at(&r, 67, 106)], [[255, 255, 0]; 2]);
    assert_eq!([at(&r, 60, 121), at(&r, 71, 110)], [PAPER; 2], "no larger than that");
}

#[test]
fn fields_that_share_a_long_text_are_paid_for() {
    // A list of ten thousand items, all of them one string of a megabyte.
    let long = [b"(".as_slice(), &vec![b'x'; 1 << 20], b")"].concat();
    let items = "5 0 R ".repeat(10_000);
    let annot =
        format!("<< /Subtype /Widget /T (a) /FT /Ch /Opt [{items}] /Rect [50 80 150 120] >>");
    let bytes = document(FORM, &annot, &[long]);
    let r = render(&bytes, &Options::default());
    assert!(r.features.contains(Feature::Exhausted), "{}", r.features);
}
