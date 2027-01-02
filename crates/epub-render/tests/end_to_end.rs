//! The real helper, started, locked down and asked by the real viewer code.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../epub-syntax/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;

use common::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_viewer::{
    Deadlines, Link, Spec, check, darkened, enlarged, find, links, outline, render_png, select,
};

fn spec() -> Spec {
    Spec {
        format: "EPUB",
        program: PathBuf::from(env!("CARGO_BIN_EXE_mainsheet-epub-render")),
        runner: None,
        arena_mib: 2048,
        deadlines: Deadlines::default(),
    }
}

fn lines(bytes: &[u8]) -> Vec<String> {
    check(spec(), bytes, 96).unwrap()
}

/// A book whose chapters have these bodies.
fn of_chapters(bodies: &[&str]) -> Vec<u8> {
    let (mut items, mut order) = (String::new(), String::new());
    let mut parts: Parts = vec![(CONTAINER.into(), container(&root(PACKAGE)).into())];
    for (number, body) in bodies.iter().enumerate() {
        let name = format!("c{number}.xhtml");
        items += &item(&format!("c{number}"), &name, "");
        order = format!("{order}<itemref idref=\"c{number}\"/>");
        let chapter =
            format!("<html xmlns='http://www.w3.org/1999/xhtml'><head/><body>{body}</body></html>");
        parts.push((format!("OEBPS/{name}"), chapter.into()));
    }
    parts.insert(
        1,
        (PACKAGE.into(), package("", &items, &format!("<spine>{order}</spine>")).into()),
    );
    book(&parts)
}

#[test]
fn pages_of_all_chapters_are_numbered_through() {
    let long = "<p>Words that fill a line, and more of them.</p>".repeat(60);
    let broken = "<p>a</p><p>b</q>";
    let found = lines(&of_chapters(&["<p>a</p>", &long, broken, "<img src='gone.png'/>"]));
    assert_eq!(
        found,
        [
            "open: 6 pages",
            "page 1: ok 576x864",
            "page 2: ok 576x864",
            "page 3: ok 576x864",
            "page 4: ok 576x864",
            "page 5: ok 576x864 [text-missing]",
            "page 6: ok 576x864",
            "summary: 6 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns",
        ]
    );
    let png = render_png(spec(), &of_chapters(&["<p>a</p>", &long]), 2, 96).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn other_files_are_named_for_what_they_are_not() {
    assert_eq!(
        lines(b"PK\x03\x04"),
        ["open: refused: the file could be read as another document too, and is not shown"]
    );
    let both = [b"PK\x03\x04 %PDF-1.7 ".as_slice(), &of_chapters(&["<p>a</p>"])].concat();
    assert_eq!(lines(&both), ["open: refused: this is not an EPUB file"]);
}

/// A book of three chapters: see corpus/fixtures/README.md.
const READING: &[u8] = include_bytes!("../../../corpus/fixtures/reading.epub");
/// Where a page's text begins, and how high each of its four blocks is, in points.
const MARGIN: f64 = 54.0;
const BLOCK: f64 = 135.0;

#[test]
fn links_lead_out_of_the_book_and_within_it() {
    // The middle of each block, where no letter is: a link that is a block is one as a whole.
    let places: Vec<(f64, f64)> =
        (0..4).map(|n| (300.0, f64::from(n) * BLOCK + MARGIN + BLOCK / 2.0)).collect();
    let found = links(spec(), READING, 0, &places).unwrap();
    assert_eq!(
        found,
        [
            Some(Link::Address("https://example.org/epub".to_owned())),
            Some(Link::Page { page: 2, top: MARGIN }),
            None,
            None,
        ]
    );
    // In a line only its letters are the link. What leads to nothing, or to no address, leads nowhere.
    let line = "<p style='font: 20px monospace; margin: 0'>ab <a href='c1.xhtml'>cd</a> <a href='gone.xhtml'>ef</a>
        <a href='#x'>gh</a> <a href='javascript:x'>ij</a></p><p id='x' style='page-break-before: always; padding-top: 40px'>x</p>";
    let book = of_chapters(&[line, "<p>b</p>"]);
    // (A letter is 9 points wide.)
    let at = |letter: u32| (f64::from(letter) * 9.0 + 4.0 + MARGIN, MARGIN + 8.0);
    let found = links(spec(), &book, 0, &[at(0), at(3), at(6), at(9), at(12)]).unwrap();
    assert_eq!(
        found,
        [
            None,
            Some(Link::Page { page: 2, top: 0.0 }),
            Some(Link::Elsewhere),
            Some(Link::Page { page: 1, top: MARGIN }),
            Some(Link::Elsewhere),
        ]
    );
}

#[test]
fn contents_lead_to_pages() {
    let found = outline(spec(), READING).unwrap();
    let found: Vec<_> =
        found.iter().map(|entry| (entry.depth, &*entry.title, entry.place)).collect();
    assert_eq!(
        found,
        [
            (0, "The first", Some((0, 0.0))),
            (0, "The second", Some((1, 0.0))),
            (1, "Its second page", Some((2, MARGIN))),
            (0, "The third", Some((3, 0.0))),
        ]
    );
}

#[test]
fn text_is_found_and_selected() {
    assert_eq!(find(spec(), READING, "one").unwrap(), [0, 0, 0, 1]);
    assert_eq!(find(spec(), READING, "brown words").unwrap(), [1, 0, 0, 0]);
    // The first words of the last block: letters of 24 pixels, which are 18 points.
    let y = MARGIN + 3.0 * BLOCK + 20.0;
    let (boxes, text) =
        select(spec(), READING, 0, (MARGIN + 1.0, y), (MARGIN + 5.0 * 18.0 - 1.0, y))
            .unwrap()
            .unwrap();
    assert_eq!(text, "brown");
    let [left, top, right, bottom] = boxes[0];
    assert!((left - MARGIN).abs() < 0.1 && (right - MARGIN - 90.0).abs() < 0.2, "{boxes:?}");
    assert!(top >= MARGIN + 3.0 * BLOCK - 0.1 && bottom < MARGIN + 3.5 * BLOCK, "{boxes:?}");
    // Words of a justified line are apart by one space, and lines by a line's end; ligatures are letters.
    let body = "<p style='text-align: justify; width: 220px'>The first official of five offices was here again</p>";
    let book = of_chapters(&[body]);
    let (boxes, all) = select(spec(), &book, 0, (0.0, 0.0), (135.0, 78.0)).unwrap().unwrap();
    // (Up to the end of the second line: what is nearest to a place counts.)
    // The first of two lines is filled: as wide as its box of 220 pixels, which are 165 points. Its words alone take 149.
    assert!(boxes.len() == 2 && (boxes[0][2] - MARGIN - 165.0).abs() < 1.0, "{boxes:?}");
    assert_eq!(all, "The first official of five offices\nwas here again");
    assert_eq!(find(spec(), &book, "official of five").unwrap(), [1]);
}

#[test]
fn larger_letters_are_on_more_pages_and_the_place_is_found_again() {
    let paragraph =
        |n: u32| format!("<p>Paragraph {n} has words that fill a line, and more of them.</p>");
    let text: String = (0..120).map(paragraph).collect();
    let book = of_chapters(&["<p>a</p>", &text, "<p>z</p>"]);
    let ordinary = enlarged(spec(), &book, 3, 5).unwrap();
    assert_eq!(ordinary.1, 5);
    // (At 140 in a hundred there is room for half as much.)
    let (pages, page) = enlarged(spec(), &book, 6, 5).unwrap();
    assert!(pages > ordinary.0 * 3 / 2 && pages < ordinary.0 * 3, "{pages} {ordinary:?}");
    assert!(page > 7 && page < 14, "{page}");
    // The last page is the last, and smaller letters are on fewer.
    let (pages, page) = enlarged(spec(), &book, 0, ordinary.0 - 1).unwrap();
    assert!(pages < ordinary.0 && page == pages - 1, "{pages} {page}");
    assert!(enlarged(spec(), &book, 99, 0).is_err());
}

#[test]
fn dark_pages_stay_dark_with_another_helper() {
    let [first, second] = darkened(spec(), &of_chapters(&["<p>a</p>"]), 0).unwrap();
    // White comes to 26 of 255, in each of blue, green and red.
    assert_eq!(first[..3], [26; 3]);
    assert_eq!(second, first);
}

/// A chapter that cannot be laid out costs one page, and the first is no other than those behind it.
#[test]
fn a_first_chapter_that_cannot_be_read_costs_one_page() {
    // More text that styles add than any chapter may have.
    let long = "a".repeat(1000);
    let bad = format!("<style>i:before{{content:'{long}'}}</style>{}", "<i/>".repeat(1100));
    let found = lines(&of_chapters(&[&bad, "<p>a</p>", "<p>b</p>"]));
    assert_eq!(
        found,
        [
            "open: 3 pages",
            "page 1: failed unreadable",
            "page 2: ok 576x864",
            "page 3: ok 576x864",
            "summary: 2 ok, 1 failed, 0 poisoned, 0 not checked, 0 respawns",
        ]
    );
}

#[test]
fn what_else_there_is_to_say_is_said() {
    // Tamil, which none of our fonts has.
    let found = lines(&of_chapters(&["<p>\u{B95}</p>", "<p>a</p>"]));
    assert_eq!(found.get(1).unwrap(), "page 1: ok 576x864 [letters-missing]");
    assert_eq!(found.get(2).unwrap(), "page 2: ok 576x864");
    // A space of a width that no font has is a space.
    let found = lines(&of_chapters(&["<p>a\u{205F}b\u{2028}c</p>"]));
    assert_eq!(found.get(1).unwrap(), "page 1: ok 576x864");
    let all = package("", &item("c", "c.xhtml", ""), "<spine><itemref idref='c'/></spine>");
    let chapter = "<html xmlns='http://www.w3.org/1999/xhtml'><head/><body><p>a</p></body></html>";
    let two = container(&(root(PACKAGE) + &root("OEBPS/other.opf")));
    let parts: Parts = vec![
        (CONTAINER.into(), two.into()),
        (PACKAGE.into(), all.into()),
        ("OEBPS/other.opf".into(), "x".into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
    ];
    assert_eq!(lines(&book(&parts)).get(1).unwrap(), "page 1: ok 576x864 [other-versions]");
}
