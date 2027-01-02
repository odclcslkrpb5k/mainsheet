//! Nothing of a book is lost, covered or shown against what it says without a word of it; and a page is the same whatever was read before. Most of
//! this was found by outsiders (claude-notes/red-team.md, 2027-01-02).

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests: a failure is a panic, and the numbers are the tests' own"
)]

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../epub-syntax/tests/common/mod.rs"]
mod common;

use common::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_epub_page::{Reader, Rendered, Viewport};

/// At 96 dots to the inch a page is so many pixels, and its text begins so far in.
const PAGE: (u32, u32) = (576, 864);
const MARGIN: usize = 72;
const DPI: f64 = 96.0;
const RED: [u8; 3] = [255, 0, 0];

/// A book of one chapter; of one page of a fixed size if that is given.
fn of(head: &str, body: &str, fixed: Option<(u32, u32)>) -> Vec<u8> {
    let size = fixed.map_or_else(String::new, |(width, height)| {
        format!("<meta name='viewport' content='width={width}, height={height}'/>")
    });
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head>{size}<style>body, p, pre {{ margin: 0 }} {head}</style></head><body>{body}</body></html>"
    );
    let meta = "<meta property='rendition:layout'>pre-paginated</meta>";
    let meta = if fixed.is_some() { meta } else { "" };
    let all = package(meta, &item("c", "c.xhtml", ""), "<spine><itemref idref='c'/></spine>");
    let parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        (PACKAGE.into(), all.into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
    ];
    book(&parts)
}

fn shown(reader: &Reader<'_>, page: u32) -> Rendered {
    let viewport = Viewport { x: 0, y: 0, width: PAGE.0, height: PAGE.1 };
    reader.render((0, page), DPI, viewport).unwrap()
}

/// What can be selected on a page.
fn said(reader: &Reader<'_>, page: u32) -> String {
    let said = reader.said((0, page)).unwrap();
    said.text.text(0..said.text.len())
}

/// From where to where there is a colour like this: left, top, right, bottom, from where the text begins.
fn bounds(seen: &Rendered, is: impl Fn(&[u8; 3]) -> bool) -> Option<[i32; 4]> {
    let width = usize::try_from(seen.pixmap.width()).unwrap();
    let pixels = seen.pixmap.data().as_chunks::<3>().0.iter().enumerate();
    let place = |at: usize| i32::try_from(at).unwrap() - i32::try_from(MARGIN).unwrap();
    pixels.filter(|(_, pixel)| is(pixel)).fold(None, |all, (at, _)| {
        let (x, y) = (place(at % width), place(at / width));
        let [left, top, right, bottom] = all.unwrap_or([x, y, x + 1, y + 1]);
        Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)])
    })
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "as `bounds` asks")]
fn is_dark(pixel: &[u8; 3]) -> bool {
    pixel.iter().all(|part| *part < 100)
}

#[test]
fn what_a_box_hides_is_neither_seen_nor_said() {
    let with = |body: &str| {
        let data = of("", body, None);
        let reader = Reader::open(&data).unwrap();
        (bounds(&shown(&reader, 0), is_dark), said(&reader, 0), reader.pages(0).unwrap())
    };
    let plain = with("<p>after</p>");
    for hidden in [
        "<div style='height: 0; overflow: hidden'><p>secret</p></div>",
        "<div style='height: 0; overflow: hidden'><div style='float: left'>secret</div></div>",
        "<div style='height: 0; overflow: hidden; position: relative'><p style='position: absolute'>secret</p></div>",
        "<div style='float: left; width: 0; height: 0; overflow: hidden'><p>secret</p></div>",
    ] {
        assert_eq!(with(&format!("{hidden}<p>after</p>")), plain, "{hidden}");
    }
    // Long ones make no pages, and of a line that is seen in part what is seen is there.
    let long = "<p>secret</p>".repeat(500);
    let body = format!("<div style='height: 0; overflow: hidden'>{long}</div><p>after</p>");
    assert_eq!(with(&body), plain);
    let part = with("<div style='width: 30px; height: 18px; overflow: hidden'>mmmmmmmm</div>");
    // (An m is 12 pixels wide, and two fit a line.)
    assert_eq!((part.0.unwrap()[2] <= 30, part.1.as_str()), (true, "mm"));
    // What is painted beside its place is hidden by the box where that is painted.
    let moved = with(
        "<div style='position: relative; top: 100px; height: 20px; overflow: hidden'>a<br/>b</div>",
    );
    assert_eq!((moved.0.unwrap()[1] > 100, moved.0.unwrap()[3] <= 120), (true, true));
}

#[test]
fn what_stands_below_the_last_line_is_on_the_last_page() {
    let box_of = |style: &str| {
        format!("<p>text</p><div style='background: red; height: 20px; width: 50px; {style}'/>")
    };
    for (style, top) in [
        ("position: relative; top: 300px", None),
        // (From where it would stand, below a line of 18 pixels: nothing says how high a chapter is.)
        ("position: absolute; top: 400px", Some(418)),
        ("position: absolute; bottom: 0", None),
    ] {
        let data = of("", &box_of(style), None);
        let seen = bounds(&shown(&Reader::open(&data).unwrap(), 0), |pixel| *pixel == RED);
        let [left, from, right, to] = seen.unwrap();
        assert_eq!((left, right, to - from), (0, 50, 20), "{style}");
        assert!(top.is_none_or(|top| top == from), "{style}: {from}");
    }
}

#[test]
fn a_chapter_of_boxes_that_stand_by_themselves_has_all_its_pages() {
    let many = (0..200).fold(String::new(), |all, n| all + &format!("<p>word{n}</p>"));
    let data = of("", &format!("<div style='position: absolute'>{many}</div>"), None);
    let reader = Reader::open(&data).unwrap();
    let pages = reader.pages(0).unwrap();
    let all = (0..pages).fold(String::new(), |all, page| all + &said(&reader, page) + "\n");
    assert!(pages > 4);
    assert!((0..200).all(|n| all.lines().any(|line| line == format!("word{n}"))));
    assert!((0..pages).all(|page| !shown(&reader, page).features.is_cut));
    // Beside other text there is one page for it, and that says that something is missing.
    let data = of("", &format!("<p>a</p><div style='position: absolute'>{many}</div>"), None);
    assert!(shown(&Reader::open(&data).unwrap(), 0).features.is_cut);
}

/// A page cannot be pushed aside.
#[test]
fn blocks_wider_than_the_page_are_made_to_fit() {
    let words = "many words that go on and on for more than one line of a page such as this ";
    let text = words.repeat(3);
    for style in [
        "width: 900px",
        "width: 600px; text-align: center",
        "margin-left: 430px",
        "margin-left: 500px; width: 300px",
        "padding-left: 300px; width: 300px",
        "float: left; width: 700px",
        "float: right; width: 700px",
        "position: absolute; left: 50%; margin-left: -350px; width: 700px",
        "position: absolute; left: 300px; width: 300px",
    ] {
        let data = of("", &format!("<div style='{style}'>{text}</div>"), None);
        let reader = Reader::open(&data).unwrap();
        let seen = shown(&reader, 0);
        assert!(!seen.features.is_cut, "{style}");
        let [left, _, right, _] = bounds(&seen, is_dark).unwrap();
        assert!(left >= -72 && right <= 504, "{style}: {left} {right}");
        let count = said(&reader, 0).split_whitespace().count();
        assert_eq!(count, text.split_whitespace().count(), "{style}");
    }
    // One that is narrow where there is room is meant so.
    let data = of("", "<div style='width: 20px; background: red'>a</div>", None);
    let seen = bounds(&shown(&Reader::open(&data).unwrap(), 0), |pixel| *pixel == RED);
    assert_eq!(seen.unwrap()[2], 20);
}

#[test]
fn what_goes_over_the_edge_is_told_on_its_page() {
    let cells = "<td>wwwwwwwwwwww</td>".repeat(12);
    let body = format!("<table><tr>{cells}</tr></table><p style='page-break-before: always'>a</p>");
    let data = of("", &body, None);
    let reader = Reader::open(&data).unwrap();
    let is_cut = |page| shown(&reader, page).features.is_cut;
    assert_eq!((reader.pages(0), is_cut(0), is_cut(1)), (Ok(2), true, false));
    // Beside the page altogether, on the left, is what nobody should see: browsers do not show it either.
    let data = of("", "<p style='text-indent: -9999px'>a</p><p>b</p>", None);
    assert!(!shown(&Reader::open(&data).unwrap(), 0).features.is_cut);
}

/// What is over a limit costs itself, and not its chapter.
#[test]
fn one_thing_that_is_too_large_costs_itself() {
    let floats = "<i style='float: left'>f</i>".repeat(20_005);
    let long = "<pre>".to_owned() + &"word ".repeat(210_000) + "</pre>";
    let cells = format!("<table><tr>{}</tr></table>", "<td/>".repeat(2_001));
    for (body, is_cut) in [(floats, false), (long, true), (cells, true)] {
        let data = of("", &format!("<p>before</p>{body}<p>behind</p>"), None);
        let reader = Reader::open(&data).unwrap();
        let last = reader.pages(0).unwrap() - 1;
        assert!(said(&reader, 0).starts_with("before"));
        let end = said(&reader, last);
        assert!(end.ends_with("behind"), "{last} {:?}", end.get(end.len().saturating_sub(50)..));
        assert_eq!(shown(&reader, 0).features.is_cut, is_cut);
    }
}

/// A place is found again when the letters have another size: by a letter, or by a picture where there are none.
#[test]
fn every_page_is_found_again() {
    let picture = "<svg xmlns='http://www.w3.org/2000/svg' width='400' height='600'/>";
    let rows = "<tr><td>words in a row</td></tr>".repeat(150);
    for body in [
        picture.repeat(8),
        format!("<p>a</p>{}<p>b</p>{picture}", picture.repeat(3)),
        format!("<table><tfoot><tr><td>foot</td></tr></tfoot><tbody>{rows}</tbody></table>"),
        "<p>Some words of a paragraph.</p>".repeat(300),
    ] {
        let data = of("", &body, None);
        let reader = Reader::open(&data).unwrap();
        let pages = reader.pages(0).unwrap();
        assert!(pages > 3);
        for page in 0..pages {
            let begins = reader.begins((0, page)).unwrap();
            assert_eq!(reader.page_with(0, begins), Ok(page), "{page} of {pages}");
            // And it is the same place whatever size the letters have.
            reader.enlarge(1.4);
            let there = reader.page_with(0, begins).unwrap();
            let after = reader.page_with(0, begins + 1).unwrap();
            assert!(there >= page && after >= there);
            reader.enlarge(1.0);
        }
    }
}

/// What a page is, and what it costs, does not hang on what was painted before.
#[test]
fn a_used_reader_paints_as_a_fresh_one() {
    let svg = |more: &str, inner: &str| {
        format!("<svg xmlns='http://www.w3.org/2000/svg' {more}>{inner}</svg>")
    };
    let circle = "<circle cx='50%' cy='30' r='20' fill='red'/><text x='5' y='20'>a</text>";
    let body = svg("width='50%' height='90'", circle)
        + &svg("viewBox='0 0 100 50' width='200'", "<rect width='50%' height='50'/>");
    let data = of("", &body, None);
    let fresh = Reader::open(&data).unwrap();
    fresh.enlarge(0.7);
    let first = shown(&fresh, 0);
    let used = Reader::open(&data).unwrap();
    for zoom in [2.5, 1.0, 0.7] {
        used.enlarge(zoom);
        shown(&used, 0);
    }
    for again in [shown(&used, 0), shown(&fresh, 0)] {
        assert!(again.pixmap.data() == first.pixmap.data());
        // (The outlines of letters are read once; a page is never refused for those.)
        assert!(first.work - again.work < first.work / 4, "{} {}", first.work, again.work);
    }
    // A drawing is paid for, and so is a second one like it.
    let work = |count: usize| {
        let filter = "<filter id='f'><feGaussianBlur stdDeviation='9'/></filter><rect width='90' height='90' filter='url(#f)'/>";
        let data = of("", &svg("width='90' height='90'", filter).repeat(count), None);
        shown(&Reader::open(&data).unwrap(), 0).work
    };
    let (none, one, two) = (work(0), work(1), work(2));
    assert!(one > none + 100_000 && two - one > (one - none) / 2, "{none} {one} {two}");
}

#[test]
fn text_is_read_in_the_order_of_the_book() {
    let data =
        of("", "<p>Before the <span style='display: inline-block'>box</span> after</p>", None);
    assert_eq!(said(&Reader::open(&data).unwrap(), 0), "Before the box after");
    // On a page of fixed size what is beside the paper is not there.
    let at = |left: i32, word: &str| {
        format!("<p style='position: absolute; top: 9px; left: {left}px'>{word}</p>")
    };
    let data = of("", &(at(10, "on") + &at(700, "off")), Some((300, 300)));
    assert_eq!(said(&Reader::open(&data).unwrap(), 0), "on");
}

#[test]
fn a_box_between_two_sides_fills_what_is_between() {
    let body = "<div style='position: relative; height: 200px'><div style='position: absolute; left: 10px; right: 30px; top: 20px; bottom: 40px; background: red'>a</div></div>";
    let data = of("", body, None);
    let seen = bounds(&shown(&Reader::open(&data).unwrap(), 0), |pixel| *pixel == RED);
    assert_eq!(seen, Some([10, 20, 402, 160]));
}

/// On dark pages letters are light: a picture behind them, which is mostly light, is left out.
#[test]
fn pictures_behind_text_are_not_on_dark_pages() {
    let green = "data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 width=%229%22 height=%229%22%3E%3Crect width=%229%22 height=%229%22 fill=%22%2300ff00%22/%3E%3C/svg%3E";
    let style = format!("div {{ background: url('{green}'); height: 50px }}");
    let data = of(&style, "<div/>", None);
    let reader = Reader::open(&data).unwrap();
    let is_green = |pixel: &[u8; 3]| *pixel == [0, 255, 0];
    assert_eq!(bounds(&shown(&reader, 0), is_green), Some([0, 0, 432, 50]));
    reader.darken(true);
    assert_eq!(bounds(&shown(&reader, 0), is_green), None);
    // The picture behind the whole text is there too.
    let data = of(&format!("body {{ background: url('{green}') }}"), "<p>a</p><p>b</p>", None);
    assert!(bounds(&shown(&Reader::open(&data).unwrap(), 0), is_green).is_some());
}

/// A drawing in a text has the fonts of that text.
#[test]
fn letters_in_drawings_are_those_of_the_text_around_them() {
    let reach = |family: &str| {
        let text = "<svg xmlns='http://www.w3.org/2000/svg' width='300' height='50'><text y='30' font-size='30'>iiiiiiiiii</text></svg>";
        let data = of("", &format!("<div style='font-family: {family}'>{text}</div>"), None);
        bounds(&shown(&Reader::open(&data).unwrap(), 0), is_dark).unwrap()[2]
    };
    assert!(reach("monospace") > reach("serif") * 2);
}
