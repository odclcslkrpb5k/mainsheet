//! What the helper answers, request by request, without a process around it.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_ipc::{Failure, Piece, Place, Reply, Request, Spot, Unit};
use mainsheet_xps_render::{Session, open};

/// Two pages: on the first a word at (0, 20), 20 units an em, whose letters are 10 units wide; under it a link to the
/// second page, and one to an address of 70 letters. The second page is broken.
fn data() -> Vec<u8> {
    let link = |y: u32, uri: &str| {
        format!(
            "<Path Data='M 0,{y} H 50 V {} H 0 z' Fill='#000000' FixedPage.NavigateUri='{uri}'/>",
            y + 10
        )
    };
    let first = format!(
        "<Glyphs OriginX='0' OriginY='20' FontRenderingEmSize='20' Fill='#000000' FontUri='/none.ttf' UnicodeString='Word word' Indices=',50;,50;,50;,50;,50;,50;,50;,50;,50'/>{}{}{}",
        link(40, "../1.fdoc#There"),
        link(60, &address()),
        link(80, "nowhere"),
    );
    let mut parts = Parts::new(MS, &[&page(&first), &page("<Path/><Nonsense/>")]);
    parts.document = parts.document.replace(
        "<PageContent Source='p/2.fpage'/>",
        "<PageContent Source='p/2.fpage'><PageContent.LinkTargets><LinkTarget Name='There'/></PageContent.LinkTargets></PageContent>",
    );
    let relation = format!(
        "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='a' Type='{MS}/documentstructure' Target='s.struct'/></Relationships>"
    );
    let long = "x".repeat(300);
    let structure = format!(
        "<DocumentStructure xmlns='{MS}/documentstructure'><DocumentStructure.Outline><DocumentOutline><OutlineEntry Description='  The \n first ' OutlineTarget='1.fdoc#There'/><OutlineEntry OutlineLevel='99' Description='{long}' OutlineTarget='http://a/'/></DocumentOutline></DocumentStructure.Outline></DocumentStructure>"
    );
    parts.others.push(file("d/_rels/1.fdoc.rels", relation.as_bytes()));
    parts.others.push(file("d/s.struct", structure.as_bytes()));
    parts.write()
}

fn address() -> String {
    format!("https://example.com/{}", "a".repeat(50))
}

fn ask(session: &Session<'_>, request: Request) -> Reply {
    session.handle(request, &mut []).unwrap()
}

/// A place on the first page, in its units.
fn at(x: u32, y: u32) -> Spot {
    Spot { x_milli: x * 750, y_milli: y * 750 }
}

fn link_at(session: &Session<'_>, x: u32, y: u32) -> Reply {
    let Spot { x_milli, y_milli } = at(x, y);
    ask(session, Request::LinkAt { page: 0, x_milli, y_milli })
}

/// The text that is asked for in pieces, until so many bytes are there.
fn pieces(len: u32, mut request: impl FnMut(u32) -> Reply) -> String {
    let mut out = Vec::new();
    while out.len() < usize::try_from(len).unwrap() {
        let reply = request(out.len().try_into().unwrap());
        let Reply::Text(piece) = reply else { break };
        out.extend_from_slice(piece.bytes());
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn links_are_told_with_where_they_lead() {
    let data = data();
    let session = open(&data).unwrap();
    assert_eq!(link_at(&session, 5, 45), Reply::ToPage { page: 0, link: 0, to: 1, top_milli: 0 });
    let len = u32::try_from(address().len()).unwrap();
    assert_eq!(link_at(&session, 5, 65), Reply::ToAddress { page: 0, link: 1, len });
    let said = pieces(len, |from| ask(&session, Request::Address { page: 0, link: 1, from }));
    assert_eq!(said, address());
    assert_eq!(link_at(&session, 5, 85), Reply::Elsewhere { page: 0, link: 2 });
    assert_eq!(link_at(&session, 90, 190), Reply::NoLink { page: 0 });
    // What is no address, not there, or on a page that cannot be read.
    let bad = |page| Reply::Failed { id: page, why: Failure::BadRequest };
    for link in [0, 2, 9] {
        assert_eq!(ask(&session, Request::Address { page: 0, link, from: 0 }), bad(0));
    }
    assert_eq!(ask(&session, Request::Address { page: 0, link: 1, from: 9999 }), bad(0));
    let why = |page| {
        let reply = ask(&session, Request::LinkAt { page, x_milli: 0, y_milli: 0 });
        if let Reply::Failed { why, .. } = reply { Some(why) } else { None }
    };
    assert_eq!((why(1), why(2)), (Some(Failure::Unreadable), Some(Failure::NoSuchPage)));
}

#[test]
fn bookmarks_are_an_outline() {
    let data = data();
    let session = open(&data).unwrap();
    let place = Some(Place { page: 1, top_milli: 0 });
    let entry = |entry| ask(&session, Request::Entry { entry });
    assert_eq!(entry(0), Reply::Entry { entry: 0, depth: 0, len: 9, place });
    let title = |entry, len| pieces(len, |from| ask(&session, Request::Title { entry, from }));
    assert_eq!(title(0, 9), "The first");
    // Its title is cut, its level bounded, and an address is no place in the document.
    assert_eq!(entry(1), Reply::Entry { entry: 1, depth: 32, len: 200, place: None });
    assert_eq!(title(1, 200), "x".repeat(200));
    assert_eq!(entry(2), Reply::NoEntry { entry: 2 });
    let bad = Reply::Failed { id: 2, why: Failure::BadRequest };
    assert_eq!(ask(&session, Request::Title { entry: 2, from: 0 }), bad);
}

#[test]
fn text_is_selected_and_found() {
    let data = data();
    let session = open(&data).unwrap();
    // The link was asked for first: the page is read once, and says both.
    assert!(matches!(link_at(&session, 5, 45), Reply::ToPage { .. }));
    let select =
        |unit| ask(&session, Request::Select { page: 0, from: at(62, 15), to: at(62, 15), unit });
    let said = |len| pieces(len, |from| ask(&session, Request::Selected { from }));
    assert_eq!(select(Unit::Words), Reply::Part { page: 0, boxes: 1, len: 4 });
    assert_eq!(said(4), "word");
    let (from, to) =
        (Spot { x_milli: 37_500, y_milli: 3000 }, Spot { x_milli: 67_500, y_milli: 18_000 });
    assert_eq!(ask(&session, Request::Box { index: 0 }), Reply::Box { index: 0, from, to });
    assert_eq!(select(Unit::Lines), Reply::Part { page: 0, boxes: 1, len: 9 });
    // Found twice, whatever the capitals.
    let needle = Request::Needle(Piece::first(b"WORD").unwrap());
    assert_eq!(session.handle(needle, &mut []), None);
    assert_eq!(ask(&session, Request::Find { page: 0 }), Reply::Found { page: 0, count: 2 });
    let second = ask(&session, Request::Match { page: 0, index: 1 });
    assert_eq!(second, Reply::Part { page: 0, boxes: 1, len: 4 });
    assert_eq!(ask(&session, Request::Box { index: 0 }), Reply::Box { index: 0, from, to });
    let bad = |id| Reply::Failed { id, why: Failure::BadRequest };
    assert_eq!(ask(&session, Request::Match { page: 0, index: 2 }), bad(0));
    assert_eq!(ask(&session, Request::Box { index: 1 }), bad(1));
    // On a page that cannot be read there is nothing, and the one before is as it was.
    let broken = ask(&session, Request::Find { page: 1 });
    assert_eq!(broken, Reply::Failed { id: 1, why: Failure::Unreadable });
    assert_eq!(select(Unit::Words), Reply::Part { page: 0, boxes: 1, len: 4 });
    assert!(matches!(link_at(&session, 5, 45), Reply::ToPage { .. }));
}
