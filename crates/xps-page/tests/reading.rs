//! What a page says and where it leads: letters and their places, worked out from the measures of Liberation Sans, and links.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_text::Unit;
use mainsheet_xps_page::{Document, Said, Target};

fn sans() -> Vec<u8> {
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../fonts/liberation/LiberationSans-Regular.ttf");
    #[expect(clippy::disallowed_methods, reason = "a test reads a committed font")]
    let font = std::fs::read(path).unwrap();
    font
}

/// A document of the page with `content` and an empty one.
fn data(content: &str) -> Vec<u8> {
    let mut parts = Parts::new(MS, &[&page(content), &page("")]);
    parts.others.push(file("f.ttf", &sans()));
    parts.write()
}

fn read(content: &str) -> Said {
    Document::open(&data(content)).unwrap().read(0).unwrap()
}

fn says(content: &str) -> String {
    let said = read(content);
    said.text.text(0..said.text.len())
}

/// Letters at (20, 100) of a size of 20 units, which is 15 points.
fn glyphs(more: &str) -> String {
    format!(
        "<Glyphs OriginX='20' OriginY='100' FontRenderingEmSize='20' Fill='#000000' FontUri='/f.ttf' {more}/>"
    )
}

/// The one box around all letters, in units.
fn around(content: &str) -> [f64; 4] {
    let said = read(content);
    let boxes = said.text.bounds(0..said.text.len());
    assert_eq!(boxes.len(), 1);
    boxes.first().unwrap().map(|points| points * 96.0 / 72.0)
}

fn near(found: [f64; 4], wanted: [f64; 4]) {
    assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.02), "{found:?} {wanted:?}");
}

/// The advance of an A, in parts of the em: 1366 of 2048 units.
const A: f64 = 1366.0 / 2048.0;

#[test]
fn letters_stand_where_they_are_drawn() {
    near(around(&glyphs("UnicodeString='AA'")), [20.0, 84.0, 20.0 + 40.0 * A, 104.0]);
    // By the advances that are said, and moved with the canvas.
    near(around(&glyphs("UnicodeString='AA' Indices=',150;,50'")), [20.0, 84.0, 60.0, 104.0]);
    let canvas =
        |content: &str| format!("<Canvas RenderTransform='2,0,0,1,5,0'>{content}</Canvas>");
    near(
        around(&canvas(&glyphs("UnicodeString='AA' Indices=',150;,50'"))),
        [45.0, 84.0, 125.0, 104.0],
    );
    // Written from the right, they go to the left from where they begin.
    near(
        around(&glyphs("UnicodeString='אב' BidiLevel='1' Indices=',100;,100'")),
        [-20.0, 84.0, 20.0, 104.0],
    );
    // On their side the line goes through their middle.
    let side = glyphs("UnicodeString='A' IsSideways='true' Indices=',100'");
    near(around(&side), [20.0, 100.0 - 10.0 * A, 40.0, 100.0 + 10.0 * A]);
}

#[test]
fn words_and_lines_are_made_of_runs() {
    let at = |x: u32, y: u32, text: &str| {
        glyphs(&format!("UnicodeString='{text}' Indices=',50;,50'"))
            .replace("OriginX='20' OriginY='100'", &format!("OriginX='{x}' OriginY='{y}'"))
    };
    // Close together one word, further apart two, below another line.
    let content =
        format!("{}{}{}{}", at(0, 50, "AB"), at(20, 50, "CD"), at(50, 50, "EF"), at(0, 80, "GH"));
    assert_eq!(says(&content), "ABCD EF\nGH");
    let said = read(&content);
    let word = said.text.between((5.0, 34.0), (5.0, 34.0), Unit::Words);
    assert_eq!(said.text.text(word), "ABCD");
    assert_eq!(said.text.find("cd e").len(), 1);
}

#[test]
fn clusters_say_all_their_letters_once() {
    // Two letters in one glyph; one letter in two glyphs; and what the indices do not reach.
    assert_eq!(says(&glyphs("UnicodeString='fine' Indices='(2:1)36'")), "fine");
    assert_eq!(says(&glyphs("UnicodeString='ab' Indices='(1:2)36;37'")), "ab");
    assert_eq!(says(&glyphs("UnicodeString='ﬁne'")), "fine");
    // Shown by two glyphs, a letter goes as far as both.
    near(
        around(&glyphs("UnicodeString='a' Indices='(1:2)36,50;37,50'")),
        [20.0, 84.0, 40.0, 104.0],
    );
    // The one glyph of a cluster is as wide as its letters together.
    let said = read(&glyphs("UnicodeString='fi' Indices='(2:1)36,100'"));
    let first = said.text.bounds(0..1);
    near(first.first().unwrap().map(|v| v * 96.0 / 72.0), [20.0, 84.0, 30.0, 104.0]);
}

#[test]
fn what_is_not_text_says_nothing() {
    // Glyphs without letters; a picture of letters in a brush.
    assert_eq!(says(&glyphs("Indices='36;37'")), "");
    let brush = format!(
        "<Path Data='M 0,0 H 9 V 9 z'><Path.Fill><VisualBrush Viewbox='0,0,9,9' Viewport='0,0,9,9' ViewboxUnits='Absolute' ViewportUnits='Absolute'><VisualBrush.Visual>{}</VisualBrush.Visual></VisualBrush></Path.Fill></Path>",
        glyphs("UnicodeString='A'")
    );
    assert_eq!(says(&brush), "");
    // Without its font a run still says what it says.
    assert_eq!(says(&glyphs("UnicodeString='AB'").replace("/f.ttf", "/none.ttf")), "AB");
}

#[test]
fn links_are_met_where_they_show_and_the_topmost_counts() {
    let path = |data: &str, uri: &str, more: &str| {
        format!("<Path Data='{data}' Fill='#000000' FixedPage.NavigateUri='{uri}' {more}/>")
    };
    let content = format!(
        "<Canvas FixedPage.NavigateUri='#2'>{}{}</Canvas>{}{}",
        // The canvas's link, and one of its own.
        glyphs("UnicodeString='A'"),
        path("M 0,0 H 10 V 10 H 0 z", "http://a/", ""),
        path("M 5,5 H 20 V 20 H 5 z", "http://b/", ""),
        // Only its left half shows.
        path("M 40,0 H 60 V 10 H 40 z", "http://c/", "Clip='M 40,0 H 50 V 10 H 40 z'"),
    );
    let data = data(&content);
    let document = Document::open(&data).unwrap();
    let said = document.read(0).unwrap();
    let at = |x: f64, y: f64| {
        let link = said.link_at(x * 0.75, y * 0.75)?;
        document.target(&said, link).unwrap()
    };
    let address = |text: &str| Some(Target::Address(text.to_owned()));
    assert_eq!(at(25.0, 95.0), Some(Target::Page(1)));
    assert_eq!(at(3.0, 3.0), address("http://a/"));
    assert_eq!(at(7.0, 7.0), address("http://b/"));
    assert_eq!(at(45.0, 5.0), address("http://c/"));
    assert_eq!(at(55.0, 5.0), None);
    assert_eq!(at(70.0, 70.0), None);
    assert_eq!(document.target(&said, 99).unwrap(), None);
}

#[test]
fn a_line_is_a_link_as_wide_as_it_is_drawn() {
    let line = "<Path Data='M 0,50 H 50' Stroke='#000000' StrokeThickness='10' FixedPage.NavigateUri='#1'/>";
    let said = read(line);
    assert!(said.link_at(20.0, 0.75 * 54.0).is_some());
    assert!(said.link_at(20.0, 0.75 * 57.0).is_none());
}
