//! The outline: its entries in order, what they say and where they lead.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Entry, outline};
use mainsheet_pdf_syntax::{Document, Limits};
use support::whole;

/// The outline of a document of one page 400 points high (object 3), whose objects from 4 on are
/// `items`; the outline's root is 4.
fn of(items: &[&[u8]]) -> Vec<Entry> {
    let mut bodies: Vec<Vec<u8>> = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] >>",
    ]
    .map(|b| b.as_bytes().to_vec())
    .to_vec();
    bodies.extend(items.iter().map(|b| b.to_vec()));
    let bytes = whole(&bodies);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    outline(&doc, &doc.pages().unwrap())
}

/// The title of an outline's one entry, written as `string`.
fn title(string: &[u8]) -> String {
    let entry = [b"<< /Title ", string, b" >>"].concat();
    of(&[b"<< /First 5 0 R >>", &entry]).pop().unwrap().title
}

#[test]
fn entries_come_in_reading_order_with_their_depth_and_place() {
    let got = of(&[
        b"<< /First 5 0 R /Last 8 0 R /Count 4 >>",
        b"<< /Title (One) /First 6 0 R /Next 8 0 R /Dest [3 0 R /XYZ 0 300 0] >>",
        b"<< /Title (One.One) /First 7 0 R /A << /S /GoTo /D [3 0 R /Fit] >> >>",
        b"<< /Title (Deep) /A << /S /URI /URI (https://example.org/) >> >>",
        // Closed, which a list that shows all does not mind.
        b"<< /Title (Two) /Count -1 >>",
    ]);
    let want = [
        (0, "One", Some((0, 100.0))),
        (1, "One.One", Some((0, 0.0))),
        (2, "Deep", None),
        (0, "Two", None),
    ];
    let want = want.map(|(depth, title, place)| Entry { depth, title: title.to_owned(), place });
    assert_eq!(got, want);
}

#[test]
fn circles_end_and_broken_entries_are_passed_over() {
    let titles =
        |items: &[&[u8]]| -> Vec<String> { of(items).into_iter().map(|e| e.title).collect() };
    let circle: [&[u8]; 3] = [
        b"<< /First 5 0 R >>",
        b"<< /Title (a) /Next 6 0 R /First 5 0 R >>",
        b"<< /Title (b) /Next 5 0 R /First 4 0 R >>",
    ];
    // The root is met as an entry once, without a title.
    assert_eq!(titles(&circle), ["a", "b", ""]);
    assert_eq!(titles(&[b"<< /First 5 0 R >>", b"(no entry)"]), [""; 0]);
    assert_eq!(titles(&[b"<< /First 77 0 R >>"]), [""; 0]);
    assert_eq!(titles(&[b"5"]), [""; 0]);
}

#[test]
fn an_outline_deeper_than_any_is_cut_and_a_long_one_ends() {
    let link = |key: &str, n: usize| -> Vec<Vec<u8>> {
        let entry = |i: usize| format!("<< /Title (t) /{key} {} 0 R >>", i + 6).into_bytes();
        std::iter::once(b"<< /First 5 0 R >>".to_vec()).chain((0..n).map(entry)).collect()
    };
    let count =
        |items: Vec<Vec<u8>>| of(&items.iter().map(Vec::as_slice).collect::<Vec<_>>()).len();
    assert_eq!(count(link("First", 100)), 33, "32 levels below the first");
    assert_eq!(count(link("Next", 100)), 100);
    assert_eq!(count(link("Next", 20_000)), 1 << 14);
}

#[test]
fn titles_are_read_in_each_encoding() {
    assert_eq!(title(b"(plain)"), "plain");
    // PDFDocEncoding: a bullet, a dash, fi, the euro and an e with an accent; and one that is no character.
    assert_eq!(
        title(b"<80 85 93 A0 E9 1F 9F>"),
        "\u{2022}\u{2013}\u{fb01}\u{20ac}\u{e9}\u{2dc}\u{fffd}"
    );
    assert_eq!(title(b"<FEFF 0416 D83D DE00 0041>"), "\u{416}\u{1f600}A");
    assert_eq!(title(b"<FFFE 1604>"), "\u{416}");
    assert_eq!(title(b"<FEFF D83D 0041 00>"), "\u{fffd}A", "half a pair, and half a unit");
    assert_eq!(title(b"<EFBBBF C3A9 FF>"), "\u{e9}\u{fffd}");
    assert_eq!(title(b"5"), "");
}

#[test]
fn titles_are_one_line_of_reasonable_length() {
    assert_eq!(title(b"(  two\\n lines\\t and  gaps )"), "two lines and gaps");
    let long = format!("({})", "\\351".repeat(300));
    assert_eq!(title(long.as_bytes()), "\u{e9}".repeat(200));
}
