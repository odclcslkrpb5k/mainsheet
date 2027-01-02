//! Lines, and where blocks and floats go.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

mod common;

use common::styled;
use mainsheet_css::{Meter, Px};
use mainsheet_epub_page::{Boxes, Cuts, Error, Flow, FontFiles, Fragment, Page, PictureSize, Room};
use proptest::prelude::*;

/// More work than any of these chapters takes.
const PLENTY: u64 = 1 << 32;

/// How high a page is.
const PAGE: Px = Px::from_whole(200);

/// A line: how far from the top and the left it begins, where it ends, and what is in it.
type Seen = (f64, f64, f64, String);

fn pixels(down: i64) -> f64 {
    f64::from(i32::try_from(down).unwrap()) / f64::from(Px::PARTS)
}

fn see(boxes: &Boxes, flow: &Flow, part: &Fragment, (x, y): (f64, i64), seen: &mut Vec<Seen>) {
    for line in &part.lines {
        let stretches = &part.stretches[line.stretches.clone()];
        let text = stretches.iter().map(|one| boxes.text(one.start, one.end - one.start));
        let text: String = text.collect();
        let left = stretches.first().map_or(0.0, |one| one.x.pixels());
        let right = stretches.last().map_or(0.0, |one| one.x.pixels() + one.width.pixels());
        seen.push((pixels(y + line.top), x + left, x + right, text));
    }
    for (left, top, inner) in &part.inner {
        let inner = flow.get(*inner).unwrap();
        see(boxes, flow, inner, (x + left.pixels(), y + top), seen);
    }
}

/// The lines of a chapter on a page of this width, from top to bottom; and how high it is.
fn flowed(
    (head, body): (&str, &str),
    width: u16,
    pictures: &PictureSize<'_>,
    meter: &mut Meter,
) -> Result<(Vec<Seen>, f64), Error> {
    let head = format!("<style>body {{ margin: 0 }} p {{ margin: 0 }}</style>{head}");
    let (tree, looks) = styled(&head, body, &[]);
    let boxes = Boxes::new(&tree, &looks, meter)?;
    let page = Room { width: Px::from_whole(width), height: PAGE, is_held: false };
    let flow = Flow::new((&boxes, &looks), &FontFiles::default(), pictures, page, meter)?;
    let whole = flow.root().unwrap();
    let mut seen = Vec::new();
    see(&boxes, &flow, whole, (0.0, 0), &mut seen);
    seen.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    Ok((seen, pixels(whole.height)))
}

/// Only the text of each line.
fn lines(head: &str, body: &str, width: u16) -> Vec<String> {
    see_all(head, body, width).into_iter().map(|line| line.3).collect()
}

/// What is on each page of a chapter, a page being 200 high and a line 20: the text of its lines.
fn pages(body: &str, width: u16) -> Vec<Vec<String>> {
    let head = format!("<style>body {{ margin: 0 }} p {{ margin: 0 }}</style>{MONO}");
    let (tree, looks) = styled(&head, body, &[]);
    let mut meter = Meter::new(PLENTY);
    let boxes = Boxes::new(&tree, &looks, &mut meter).unwrap();
    let room = Room { width: Px::from_whole(width), height: PAGE, is_held: true };
    let big = |_: &_| Some((Px::from_whole(900), Px::from_whole(900)));
    let flow = Flow::new((&boxes, &looks), &FontFiles::default(), &big, room, &mut meter).unwrap();
    let cuts = Cuts::new(&flow, (&boxes, &looks), PAGE, &mut meter).unwrap();
    let (pages, is_all) = cuts.pages(&mut meter).unwrap();
    assert!(is_all);
    let mut seen = Vec::new();
    see(&boxes, &flow, flow.root().unwrap(), (0.0, 0), &mut seen);
    // Each line with its pages: one, if all is well.
    let is_on = |page: &Page, line: &&Seen| {
        let parts = |pixels: f64| Px::new(pixels).parts().into();
        page.shows(parts(line.0), parts(line.0 + 20.0))
    };
    for line in &seen {
        assert_eq!(pages.iter().filter(|page| is_on(page, &line)).count(), 1, "{line:?} {pages:?}");
    }
    let of =
        |page| seen.iter().filter(|line| is_on(page, line)).map(|line| line.3.clone()).collect();
    pages.iter().map(of).collect()
}

fn see_all(head: &str, body: &str, width: u16) -> Vec<Seen> {
    flowed((head, body), width, &|_| None, &mut Meter::new(PLENTY)).unwrap().0
}

/// The same with letters 8 pixels wide and lines 20 high, each line as `text@left,top`, in whole pixels.
fn places(body: &str, width: u16) -> Vec<String> {
    let seen = see_all(MONO, body, width);
    seen.into_iter().map(|(top, left, _, text)| format!("{text}@{left:.0},{top:.0}")).collect()
}

/// A typewriter's letters are 1229 of 2048 as wide as they are high: at this size 8 pixels, and a hair less.
const MONO: &str =
    "<style>body { font-family: monospace; font-size: 13.3307px; line-height: 20px }</style>";

#[test]
fn lines_are_filled() {
    assert_eq!(lines(MONO, "<p>one two three four</p>", 81), ["one two", "three four"]);
    let code = "<pre>  let <b>mut</b> x = y;\nend</pre>";
    let head = format!("{MONO}<style>pre {{ margin: 0; white-space: pre-wrap }}</style>");
    assert_eq!(lines(&head, code, 400), ["  let mut x = y;", "end"]);
    assert_eq!(lines(&head, code, 81), ["  let mut", "x = y;", "end"]);
    // A space before the end of an element hangs over as any other.
    assert_eq!(lines(MONO, "<p><b>one two </b><i>three</i></p>", 56), ["one two", "three"]);
    assert_eq!(
        lines(MONO, "<p style='white-space: nowrap'>one two three</p>", 56),
        ["one two three"]
    );
}

#[test]
fn words_are_broken_where_they_may_be() {
    let long = |style: &str| {
        let body = format!("<p style='{style}'>a abcdefghij</p>");
        places(&body, 41)
    };
    assert_eq!(long(""), ["a@0,0", "abcdefghij@0,20"]);
    assert_eq!(long("overflow-wrap: break-word"), ["a@0,0", "abcde@0,20", "fghij@0,40"]);
    assert_eq!(long("word-break: break-all"), ["a abc@0,0", "defgh@0,20", "ij@0,40"]);
    // A hyphen that is only there for that takes its room.
    let soft = "<p>ab\u{AD}cdef gh</p>";
    assert_eq!(places(soft, 41), ["ab\u{AD}@0,0", "cdef@0,20", "gh@0,40"]);
}

#[test]
fn text_is_aligned() {
    let line = |style: &str| places(&format!("<p style='{style}'>aa bb cc</p>"), 50);
    assert_eq!(line("text-align: right"), ["aa bb@10,0", "cc@34,20"]);
    assert_eq!(line("text-align: center"), ["aa bb@5,0", "cc@17,20"]);
    assert_eq!(line("text-indent: 16px"), ["aa@16,0", "bb cc@0,20"]);
    assert_eq!(line("direction: rtl"), ["aa bb@10,0", "cc@34,20"]);
    let seen = see_all(MONO, "<p style='text-align: justify'>aa bb cc</p>", 50);
    let ends: Vec<f64> = seen.iter().map(|line| line.2.round()).collect();
    assert_eq!(ends, [50.0, 16.0], "all but the last line are filled");
}

/// Words from right to left stand so, and what is in them from left to right does not.
#[test]
fn both_directions_stand_in_one_line() {
    let seen = places("<p>ab \u{5D0}\u{5D1} 12 \u{5D2} cd</p>", 400);
    let [only] = seen.as_slice() else { panic!("{seen:?}") };
    assert!(only.starts_with("ab "), "{only}");
    let order: String = only.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(order, "ab\u{5D2}12\u{5D0}\u{5D1}cd@0,0");
}

#[test]
fn margins_fall_together() {
    let body = "<div style='margin: 30px 0'><p style='margin: 10px 0 20px'>a</p></div>
        <p style='margin: 15px 0 -5px'>b</p><p>c</p>
        <div style='border: 1px solid; margin-top: 7px'><p style='margin: 4px'>d</p></div>";
    // 30; 30 and 20 of them; five less; and a border keeps them apart.
    assert_eq!(places(body, 400), ["a@0,30", "b@0,80", "c@0,95", "d@5,127"]);
}

#[test]
fn text_goes_around_what_floats() {
    let float = |side: &str, width: u16, height: u16| {
        format!("<div style='float: {side}; width: {width}px; height: {height}px'></div>")
    };
    let body = format!("{}<p>aa bb cc dd</p>", float("left", 40, 25));
    assert_eq!(places(&body, 81), ["aa bb@40,0", "cc dd@40,20"]);
    let body = format!("{}{}<p>aa bb cc</p>", float("left", 40, 15), float("right", 20, 30));
    assert_eq!(places(&body, 81), ["aa@40,0", "bb cc@0,20"]);
    // No room beside it: the line goes below; and a block that wants to.
    let body = format!("{}<p>abcdefgh</p>", float("left", 40, 25));
    assert_eq!(places(&body, 81), ["abcdefgh@0,25"]);
    let body = format!("{}<p style='clear: left'>a</p>", float("left", 40, 25));
    assert_eq!(places(&body, 81), ["a@0,25"]);
    // One that is come to in a full line stands below that.
    let body = format!("<p>aa bb cc{} dd</p>", float("left", 40, 20));
    assert_eq!(places(&body, 65), ["aa bb cc@0,0", "dd@40,20"]);
    // And then those behind it do too, though there were room for them.
    let floats = format!("{}{}", float("left", 40, 20), float("right", 10, 20));
    let body = format!("<p>aa bb cc{floats} dd e</p>");
    assert_eq!(places(&body, 81), ["aa bb cc@0,0", "dd@40,20", "e@0,40"]);
}

#[test]
fn what_is_raised_makes_its_line_higher() {
    let (seen, height) = flowed(
        (MONO, "<p>a<span style='vertical-align: 10px'>b</span><br/>c</p>"),
        400,
        &|_| None,
        &mut Meter::new(PLENTY),
    )
    .unwrap();
    let tops: Vec<f64> = seen.iter().map(|line| line.0).collect();
    assert_eq!((tops, height), (vec![0.0, 30.0], 50.0));
}

#[test]
fn pictures_keep_their_sides() {
    let size = |style: &str| {
        let body = format!("<img src='x' style='display: block; {style}'/><p>a</p>");
        let big = |_: &_| Some((Px::from_whole(200), Px::from_whole(100)));
        let (seen, _) = flowed((MONO, &body), 150, &big, &mut Meter::new(PLENTY)).unwrap();
        seen[0].0
    };
    assert_eq!(size(""), 100.0);
    assert_eq!(size("width: 50px"), 25.0);
    assert_eq!(size("max-width: 100%"), 75.0);
    assert_eq!(size("max-height: 40px"), 40.0);
    assert_eq!(size("width: 50px; height: 60px"), 60.0);
}

#[test]
fn columns_are_shared_out() {
    let table = |style: &str, cells: &str| {
        let body = format!("<table style='border-spacing: 0; {style}'><tr>{cells}</tr></table>");
        places(&body.replace("<td", "<td valign='top'"), 200)
    };
    let places = |style: &str, cells: &str| table(style, cells).join(" ");
    // As wide as they are, with a pixel of padding on each side.
    assert_eq!(places("", "<td>aa</td><td>bbbb</td>"), "aa@1,1 bbbb@19,1");
    // What is over goes by how wide they would like to be: 16 and 32, and their padding.
    assert_eq!(places("width: 104px", "<td>aa</td><td>bbbb</td>"), "aa@1,1 bbbb@37,1");
    // Percent, and a width.
    assert_eq!(places("width: 200px", "<td width='75%'>a</td><td>b</td>"), "a@1,1 b@151,1");
    assert_eq!(places("width: 200px", "<td width='30'>a</td><td>b</td>"), "a@1,1 b@33,1");
}

#[test]
fn cells_go_over_columns_and_rows() {
    let body = "<table style='border-spacing: 0'>
        <tfoot><tr><td>f</td></tr></tfoot>
        <tr><td rowspan='9'>a</td><td colspan='2'>bbbbbb</td></tr><tr><td>c</td><td>d</td></tr>
        <thead><tr><td>h</td></tr></thead></table>";
    // The head first and the foot last; `a` in the middle of two rows of 22.
    assert_eq!(
        places(body, 400),
        ["h@1,1", "bbbbbb@11,23", "a@1,34", "c@11,45", "d@36,45", "f@1,67"]
    );
}

/// Paragraphs of so many lines each, every line one letter.
fn letters(lines: &[usize]) -> String {
    let mut letters = ('a'..='z').cycle();
    let mut paragraph = |count: &usize| {
        let all: Vec<String> = letters.by_ref().take(*count).map(String::from).collect();
        format!("<p>{}</p>", all.join("<br/>"))
    };
    lines.iter().map(&mut paragraph).collect()
}

/// How many lines are on each page.
fn counts(body: &str) -> Vec<usize> {
    pages(body, 200).iter().map(Vec::len).collect()
}

#[test]
fn a_page_ends_where_it_does_the_least_harm() {
    // Ten lines fit. Two at least stay together at the end of a page, and at the beginning of the next.
    assert_eq!(counts(&letters(&[25])), [10, 10, 5]);
    assert_eq!(counts(&letters(&[9, 4])), [9, 4]);
    assert_eq!(counts(&letters(&[8, 4])), [10, 2]);
    assert_eq!(counts(&letters(&[7, 4])), [9, 2]);
    assert_eq!(counts(&letters(&[8, 3])), [8, 3]);
    // A heading goes to the next page with what it is for, and a page may be told to end.
    let heading = "<div style='page-break-after: avoid'>H</div>";
    assert_eq!(counts(&format!("{}{heading}{}", letters(&[8]), letters(&[3]))), [8, 4]);
    let ends = "<div style='page-break-after: always'>E</div>";
    assert_eq!(counts(&format!("{ends}{}", letters(&[3]))), [1, 3]);
    let begins = "<div style='page-break-before: always'>B</div>";
    assert_eq!(counts(&format!("{}{begins}", letters(&[3]))), [3, 1]);
    // What wants to stay whole does, unless that leaves more than half a page empty.
    let whole =
        |lines| format!("<div style='page-break-inside: avoid'>{}</div>", letters(&[lines]));
    assert_eq!(counts(&format!("{}{}", letters(&[6]), whole(6))), [6, 6]);
    assert_eq!(counts(&format!("{}{}", letters(&[3]), whole(9))), [10, 2]);
}

/// A line that is higher than a page is on the one that it begins, and on no other; that it is cut is told.
#[test]
fn a_line_may_be_higher_than_a_page() {
    let body = "<p>a</p><p style='line-height: 450px'>b</p><p>c</p><p>d</p>";
    let (tree, looks) = styled(MONO, body, &[]);
    let mut meter = Meter::new(PLENTY);
    let boxes = Boxes::new(&tree, &looks, &mut meter).unwrap();
    let room = Room { width: PAGE, height: PAGE, is_held: true };
    let flow =
        Flow::new((&boxes, &looks), &FontFiles::default(), &|_| None, room, &mut meter).unwrap();
    let cuts = Cuts::new(&flow, (&boxes, &looks), PAGE, &mut meter).unwrap();
    let (pages, is_all) = cuts.pages(&mut meter).unwrap();
    assert!(!is_all);
    let on = |line: &mainsheet_epub_page::Line| {
        let bottom = line.top + i64::from(line.height.parts());
        (0..pages.len()).filter(|at| pages[*at].shows(line.top, bottom)).collect::<Vec<_>>()
    };
    let found: Vec<_> = flow.root().unwrap().lines.iter().map(on).collect();
    assert_eq!(found, [[0], [1], [2], [2]]);
}

#[test]
fn margins_are_not_kept_at_the_top_of_a_page() {
    let body = format!("{}<p style='margin-top: 90px'>x</p>{}", letters(&[9]), letters(&[9]));
    assert_eq!(counts(&body), [9, 10]);
}

/// A picture that does not fit any more takes the lines beside it along: otherwise it would lie on other text on the next page.
#[test]
fn what_stands_beside_a_picture_moves_with_it() {
    let picture = "<img src='x' style='float: left; width: 40px; height: 100px'/>";
    let body = format!("{}{picture}{}", letters(&[7]), letters(&[8]));
    assert_eq!(counts(&body), [7, 8]);
}

/// Lines of cells beside each other that do not stand at one height: each cell is cut between lines of its own, and nothing is lost
/// (`pages` looks at that).
#[test]
fn cells_are_cut_each_for_itself() {
    let cell =
        |top: u16| format!("<td valign='top' style='padding: {top}px 0 0'>{}</td>", letters(&[30]));
    let body = format!("<table style='border-spacing: 0'><tr>{}{}</tr></table>", cell(0), cell(10));
    assert_eq!(counts(&body), [19, 19, 19, 3]);
}

/// A page after each of 12,000 boxes: 10,000 are shown, and that there are more is told.
#[test]
fn a_chapter_has_an_end() {
    let body = "<div style='page-break-after: always'>a</div>".repeat(12_000);
    let (tree, looks) = styled("", &body, &[]);
    let mut meter = Meter::new(PLENTY);
    let boxes = Boxes::new(&tree, &looks, &mut meter).unwrap();
    let room = Room { width: PAGE, height: PAGE, is_held: true };
    let flow =
        Flow::new((&boxes, &looks), &FontFiles::default(), &|_| None, room, &mut meter).unwrap();
    let cuts = Cuts::new(&flow, (&boxes, &looks), PAGE, &mut meter).unwrap();
    let (pages, is_all) = cuts.pages(&mut meter).unwrap();
    assert_eq!((pages.len(), is_all), (10_000, false));
}

#[test]
fn a_picture_is_no_larger_than_its_page() {
    let picture = "<img src='x' style='display: block'/>";
    let body = format!("{}{picture}{}", letters(&[3]), letters(&[3]));
    // It is a page by itself.
    let found = pages(&body, 300);
    assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [3, 0, 3]);
}

/// Each box is laid out once, and asked for its widths once: what stands in itself over and over costs no more for it.
#[test]
fn work_goes_by_size() {
    let cost = |body: &str| {
        let mut meter = Meter::new(PLENTY);
        flowed(("", body), 432, &|_| None, &mut meter).unwrap();
        meter.used()
    };
    let nested = |open: &str, close: &str, count: usize| {
        cost(&format!("{}{}", format!("{open}a ").repeat(count), close.repeat(count)))
    };
    let cell = ("<table><tr><td>b</td><td>", "</td></tr></table>");
    for (open, close) in [
        cell,
        ("<div style='float: left'>", "</div>"),
        ("<div style='display: inline-block'>", "</div>"),
    ] {
        // (256 elements may stand in each other; a table takes three.)
        let (some, twice) = (nested(open, close, 35), nested(open, close, 70));
        assert!(twice < some * 5 / 2, "{open}: {some}, {twice}");
    }
    let words = |count: usize| cost(&format!("<p>{}</p>", "one two ".repeat(count)));
    let (some, twice) = (words(2000), words(4000));
    // (A letter takes some 200 ns.)
    assert!(some >= 16_000 * 200 && twice < some * 5 / 2, "{some}, {twice}");
}

#[test]
fn work_is_bounded() {
    let body = "<p>one two three</p>".repeat(100);
    let error = flowed(("", &body), 432, &|_| None, &mut Meter::new(100_000)).unwrap_err();
    assert!(matches!(error, Error::Styles(_)), "{error}");
}

/// A line may be wider than its room by a part of a pixel.
const HAIR: f64 = 0.05;

/// What floats, its side and its size, and words between.
fn chapter() -> impl Strategy<Value = String> {
    let float =
        (any::<bool>(), 5..120_u16, 1..90_u16, any::<bool>()).prop_map(|(left, w, h, clears)| {
            let (side, clear) =
                (if left { "left" } else { "right" }, if clears { "both" } else { "none" });
            format!(
                "<span style='float: {side}; clear: {clear}; width: {w}px; height: {h}px'></span>"
            )
        });
    let words = "[a-z]{1,9} ([a-z]{1,9} ){0,9}";
    let raised = (1..30_u16).prop_map(|by| format!("<b style='vertical-align: {by}px'>up</b> "));
    let part = prop_oneof![2 => float, 3 => words.prop_map(String::from), 1 => raised,
        1 => Just(String::from("</p><p>"))];
    proptest::collection::vec(part, 1..25).prop_map(|parts| format!("<p>{}</p>", parts.concat()))
}

proptest! {
    /// No line lies on what floats, and nothing floats upon another.
    #[test]
    fn nothing_lies_on_what_floats(body in chapter()) {
        let head = format!("<style>body {{ margin: 0 }} p {{ margin: 0 }}</style>{MONO}");
        let (tree, looks) = styled(&head, &body, &[]);
        let mut meter = Meter::new(PLENTY);
        let boxes = Boxes::new(&tree, &looks, &mut meter).unwrap();
        let page = Room { width: Px::from_whole(200), height: PAGE, is_held: true };
        let files = FontFiles::default();
        let flow = Flow::new((&boxes, &looks), &files, &|_| None, page, &mut meter).unwrap();
        let whole = flow.root().unwrap();
        let mut taken: Vec<[f64; 4]> = whole.inner.iter().map(|(x, top, id)| {
            let area = flow.get(*id).unwrap().areas[0];
            let (left, top) = (x.pixels() + area.x.pixels(), pixels(top + area.top));
            [left, top, left + area.width.pixels(), top + pixels(area.height)]
        }).collect();
        taken.extend(whole.lines.iter().filter_map(|line| {
            let all = &whole.stretches[line.stretches.clone()];
            let (first, last) = (all.first()?, all.last()?);
            let right = last.x.pixels() + last.width.pixels();
            Some([first.x.pixels(), pixels(line.top), right, pixels(line.top) + line.height.pixels()])
        }));
        for (i, a) in taken.iter().enumerate() {
            for b in &taken[i + 1..] {
                let apart = a[2] <= b[0] + HAIR || b[2] <= a[0] + HAIR || a[3] <= b[1] + HAIR || b[3] <= a[1] + HAIR;
                prop_assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    /// Every line is on one page and no other: `pages` looks at that.
    #[test]
    fn nothing_is_lost_between_pages(body in chapter(), more in chapter()) {
        // (What is raised makes a line higher than the 20 pixels that `pages` takes it for.)
        let plain = |body: String| body.replace("vertical-align", "x");
        let cells = format!("<table><tr><td>{}</td><td>{}</td></tr></table>", plain(more), plain(body.clone()));
        pages(&format!("{}{cells}", plain(body)), 150);
    }
}
