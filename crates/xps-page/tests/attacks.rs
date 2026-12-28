//! The published attacks on other readers of XPS, written again from their descriptions: each is refused, or drawn as if
//! nothing were the matter. The files that their finders published are judged by tools/hostile-check.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::{File, file, stored};
use common::{MS, Parts, page};
use mainsheet_xps_page::{Document, Error, Features, Viewport};

/// What came of a document.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Refused,
    /// The page is an error, and nothing of it is shown.
    Unreadable,
    /// This is never right.
    OutOfMemory,
    /// It is drawn, and this is not as it should be.
    Drawn(Features),
}

fn outcome(data: &[u8]) -> Outcome {
    let whole = Viewport { x: 0, y: 0, width: 100, height: 200 };
    match Document::open(data).map(|document| document.render(0, 96.0, whole)) {
        Err(_) => Outcome::Refused,
        Ok(Err(Error::Syntax(_) | Error::Exhausted | Error::TooLarge)) => Outcome::Unreadable,
        Ok(Err(Error::OutOfMemory)) => Outcome::OutOfMemory,
        Ok(Ok(drawn)) => Outcome::Drawn(drawn.features),
    }
}

fn with(content: &str, others: Vec<File>) -> Vec<u8> {
    let mut parts = Parts::new(MS, &[&page(content)]);
    parts.others.extend(others);
    parts.write()
}

fn path(more: &str) -> String {
    format!("<Path Data='M 0,0 H 9 V 9 z' {more}/>")
}

const BROKEN_FONT: Outcome = Outcome::Drawn(Features {
    font_missing: true,
    image: false,
    jpeg_xr: false,
    special_colour: false,
});
const BROKEN_PICTURE: Outcome = Outcome::Drawn(Features {
    font_missing: false,
    image: true,
    jpeg_xr: false,
    special_colour: false,
});

#[test]
fn a_colour_of_very_many_channels() {
    // CVE-2014-2013 (MuPDF, code execution): each channel was written to an array of 32 on the stack.
    let channels = "1.0,".repeat(5000);
    let data = with(&path(&format!("Fill='ContextColor /p.icc 1.0,{channels}1.0'")), vec![]);
    assert_eq!(outcome(&data), Outcome::Unreadable);
}

#[test]
fn a_curve_with_a_point_missing() {
    // CVE-2026-111132 (libgxps): points were taken by threes and by twos without counting them.
    for (kind, points) in [
        ("PolyBezierSegment", "1,1 2,2 3,3 4,4"),
        ("PolyBezierSegment", "1,1"),
        ("PolyQuadraticBezierSegment", "1,1 2,2 3,3"),
    ] {
        let content = format!(
            "<Path Fill='#000000'><Path.Data><PathGeometry><PathFigure StartPoint='0,0'><{kind} Points='{points}'/></PathFigure></PathGeometry></Path.Data></Path>"
        );
        assert_eq!(outcome(&with(&content, vec![])), Outcome::Unreadable, "{kind} {points}");
    }
}

#[test]
fn an_entry_that_says_it_is_as_large_as_can_be() {
    // CVE-2026-158357 (libgxps): the size and one more were added, and came to nothing.
    let mut huge = file("d/p/1.fpage", page("").as_bytes());
    for size in [u32::MAX, u32::MAX - 1, 1 << 31] {
        huge.size = size;
        let mut parts = Parts::new(MS, &[]);
        parts.document = format!(
            "<FixedDocument xmlns='{MS}'><PageContent Source='p/1.fpage'/></FixedDocument>"
        );
        parts.others.push(huge.clone());
        let found = outcome(&parts.write());
        assert!(matches!(found, Outcome::Refused | Outcome::Unreadable), "{size}: {found:?}");
    }
}

#[test]
fn names_that_are_not_there() {
    // CVE-2017-11590 (libgxps): a reference to nothing was looked up all the same.
    let mut parts = Parts::new(MS, &[&page("")]);
    parts.sequence =
        format!("<FixedDocumentSequence xmlns='{MS}'><DocumentReference/></FixedDocumentSequence>");
    assert_eq!(outcome(&parts.write()), Outcome::Refused);
    let glyphs = "OriginX='1' OriginY='9' FontRenderingEmSize='9' Fill='#000000' UnicodeString='a'";
    assert_eq!(outcome(&with(&format!("<Glyphs {glyphs}/>"), vec![])), Outcome::Unreadable);
    // An empty name is that of the page itself, which is no font.
    let content = format!("<Glyphs {glyphs} FontUri=''/>");
    let found = outcome(&with(&content, vec![]));
    assert!(found == BROKEN_FONT || found == Outcome::Unreadable, "{found:?}");
}

#[test]
fn a_font_of_a_few_bytes() {
    // CVE-2018-10733 (libgxps): a font was taken to have as many bytes as its hash looked at. And CVE-2017-9612 with its
    // fellows (GhostXPS), whose fonts broke the interpreter of instructions, which we have not: instructions are never run.
    let content = "<Glyphs OriginX='1' OriginY='9' FontRenderingEmSize='9' Fill='#000000' UnicodeString='a' FontUri='/f.ttf'/>";
    for font in [&b""[..], b"\0", b"\0\x01\0\0", b"ttcf\0\x01\0\0\xFF\xFF\xFF\xFF", b"OTTO\0\xFF"] {
        assert_eq!(outcome(&with(content, vec![stored("f.ttf", font)])), BROKEN_FONT, "{font:?}");
    }
}

#[test]
fn a_picture_of_a_few_bytes() {
    // CVE-2018-10767 (libgxps): the kind of a picture was guessed from its first 1024 bytes, and it had fewer.
    let content = path("")
        .replace("/>", "><Path.Fill><ImageBrush ImageSource='/i.png' Viewbox='0,0,9,9' Viewport='0,0,9,9' ViewboxUnits='Absolute' ViewportUnits='Absolute'/></Path.Fill></Path>");
    for picture in
        [&b""[..], b"\x89", b"\x89PNG\r\n\x1a\n", b"\x89PNG\r\n\x1a\n\xFF\xFF\xFF\xFFIHDR"]
    {
        assert_eq!(outcome(&with(&content, vec![stored("i.png", picture)])), BROKEN_PICTURE);
    }
}

#[test]
fn names_that_lead_out_of_the_package() {
    // CVE-2026-82035 (PyMuPDF) and all that unpack files by the names within: there is no disk here to lead to.
    for name in
        ["../../etc/passwd", "/etc/passwd", "a/../../b", "a\\..\\b", "file:///etc/passwd", "a//b"]
    {
        let data = with(&path("Fill='#000000'"), vec![file(name, b"x")]);
        assert_eq!(outcome(&data), Outcome::Refused, "{name}");
    }
    // Referred to and not there, a part is missing, whatever its name; nothing is opened for it.
    for uri in [
        "file:///etc/passwd",
        "../../../../etc/passwd",
        "http://example.com/f.ttf",
        "//host/share/f.ttf",
    ] {
        let content = format!(
            "<Glyphs OriginX='1' OriginY='9' FontRenderingEmSize='9' Fill='#000000' UnicodeString='a' FontUri='{uri}'/>"
        );
        let found = outcome(&with(&content, vec![]));
        assert!(found == BROKEN_FONT || found == Outcome::Unreadable, "{uri}: {found:?}");
    }
}

#[test]
fn entities_of_every_kind() {
    // What reads files over the network or from the disk elsewhere, and what grows to billions: no document has a type here.
    for (entities, used) in [
        ("<!ENTITY e SYSTEM 'file:///etc/passwd'>", "&e;"),
        ("<!ENTITY % e SYSTEM 'http://example.com/x'> %e;", ""),
        (
            "<!ENTITY a 'aaaaaaaaaa'><!ENTITY b '&a;&a;&a;&a;&a;&a;&a;&a;'><!ENTITY c '&b;&b;&b;&b;&b;&b;&b;'>",
            "&c;",
        ),
    ] {
        let page = format!(
            "<!DOCTYPE FixedPage [{entities}]>{}",
            page(&format!("<Path Name='{used}' Data='M 0,0 H 9 V 9 z' Fill='#000000'/>"))
        );
        let found = outcome(&Parts::new(MS, &[&page]).write());
        assert_eq!(found, Outcome::Unreadable, "{entities}");
    }
    // Used without being declared.
    let data = with(&path("Fill='#000000' Name='&e;'"), vec![]);
    assert_eq!(outcome(&data), Outcome::Unreadable);
}
