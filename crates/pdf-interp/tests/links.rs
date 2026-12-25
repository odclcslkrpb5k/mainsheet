//! Links: which one lies at a point of the page as shown, and where it leads.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Links, Target};
use mainsheet_pdf_syntax::{Document, Limits};
use support::whole;

/// Three pages, 200 × 400 points each (objects 3, 4 and 5; the second turned by 90°, the third with
/// its corner at (100, 100)); `catalog` in the catalog, `annots` on the first page, `more` from
/// object 6 on.
fn book(catalog: &str, annots: &str, more: &[&str]) -> Vec<u8> {
    let mut bodies = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Annots [{annots}] >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Rotate 90 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [100 100 300 500] >>".to_owned(),
    ];
    bodies.extend(more.iter().map(|m| (*m).to_owned()));
    whole(&bodies.into_iter().map(String::into_bytes).collect::<Vec<_>>())
}

/// What lies at `(x, y)`, from the top left of page `page`.
fn on(bytes: &[u8], page: usize, x: f64, y: f64) -> Option<Target> {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    let links = Links::of(&doc, pages.get(page)?);
    links.target(&doc, &pages, links.at(x, y)?)
}

/// Where the link with `entries` leads.
fn leads(catalog: &str, entries: &str, more: &[&str]) -> Target {
    let annots = format!("<< /Subtype /Link /Rect [0 0 200 400] {entries} >>");
    on(&book(catalog, &annots, more), 0, 100.0, 100.0).unwrap()
}

fn page(page: usize, top: f64) -> Target {
    Target::Page { page, top }
}

fn address(written: &str) -> Target {
    Target::Address(written.as_bytes().to_vec())
}

#[test]
fn a_link_is_where_its_rectangle_is_and_the_topmost_counts() {
    let link = |rect: &str, to: &str| {
        format!("<< /Subtype /Link /Rect [{rect}] /A << /S /URI /URI (x:{to}) >> >>")
    };
    // The second lies over a corner of the first, written from its other corner.
    let annots = link("20 300 60 340", "one") + &link("80 360 50 330", "two");
    let bytes = book("", &annots, &[]);
    // From the top: the first is from 60 to 100 down, the second from 40 to 70.
    assert_eq!(on(&bytes, 0, 21.0, 99.0), Some(address("x:one")));
    assert_eq!(on(&bytes, 0, 55.0, 65.0), Some(address("x:two")), "where both are");
    for (x, y) in [(19.0, 99.0), (21.0, 101.0), (61.0, 90.0), (79.0, 39.0)] {
        assert_eq!(on(&bytes, 0, x, y), None, "({x}, {y})");
    }
}

#[test]
fn a_link_is_found_on_a_turned_page_and_one_with_its_corner_elsewhere() {
    let link = "<< /Subtype /Link /Rect [110 110 120 130] /A << /S /URI /URI (x:y) >> >>";
    let turned = |boxes: &str| {
        whole(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
                format!("<< /Type /Page /Parent 2 0 R {boxes} /Annots [{link}] >>"),
            ]
            .map(String::into_bytes),
        )
    };
    // Its lower left corner is 10 from the page's: at the bottom left, and turned a quarter
    // clockwise at the top left.
    let upright = turned("/MediaBox [100 100 300 500]");
    assert_eq!(on(&upright, 0, 15.0, 380.0), Some(address("x:y")));
    assert_eq!(on(&upright, 0, 15.0, 15.0), None);
    let quarter = turned("/MediaBox [100 100 300 500] /Rotate 90");
    assert_eq!(on(&quarter, 0, 25.0, 15.0), Some(address("x:y")));
    assert_eq!(on(&quarter, 0, 15.0, 25.0), None);
    // In units of twice the size.
    let double = turned("/MediaBox [100 100 300 500] /UserUnit 2");
    assert_eq!(on(&double, 0, 30.0, 760.0), Some(address("x:y")));
}

#[test]
fn hidden_links_and_other_annotations_are_not_links() {
    for entries in ["/Subtype /Link /F 2", "/Subtype /Link /F 32", "/Subtype /Square"] {
        let annots = format!("<< {entries} /Rect [0 0 200 400] /A << /S /URI /URI (x:y) >> >>");
        assert_eq!(on(&book("", &annots, &[]), 0, 9.0, 9.0), None, "{entries}");
    }
}

#[test]
fn places_in_the_document_are_found_however_they_are_written() {
    for (dest, want) in [
        ("[4 0 R /Fit]", page(1, 0.0)),
        ("[3 0 R /XYZ 0 300 0]", page(0, 100.0)),
        ("[3 0 R /XYZ null null null]", page(0, 0.0)),
        ("[3 0 R /FitH 250]", page(0, 150.0)),
        ("[3 0 R /FitR 10 20 30 350]", page(0, 50.0)),
        // The third page's corner is at 100, so 450 is 50 below its top at 500.
        ("[5 0 R /XYZ 100 450 1.5]", page(2, 50.0)),
        // Turned a quarter clockwise, what is 30 from the left is 30 from the top.
        ("[4 0 R /XYZ 30 380 null]", page(1, 30.0)),
        // Off the page: its nearest edge.
        ("[3 0 R /XYZ 0 9999 null]", page(0, 0.0)),
        ("[3 0 R /XYZ 0 -50 null]", page(0, 400.0)),
        ("[2 /Fit]", page(2, 0.0)),
        ("[3 0 R]", page(0, 0.0)),
        ("6 0 R", page(2, 0.0)),
        ("[3 /Fit]", Target::Elsewhere),
        ("[-1 /Fit]", Target::Elsewhere),
        ("[1 0 R /Fit]", Target::Elsewhere),
        ("[]", Target::Elsewhere),
        ("(nowhere)", Target::Elsewhere),
    ] {
        let more = ["[5 0 R /Fit]"];
        assert_eq!(leads("", &format!("/Dest {dest}"), &more), want, "{dest}");
        let action = format!("/A << /S /GoTo /D {dest} >>");
        assert_eq!(leads("", &action, &more), want, "{action}");
    }
}

#[test]
fn places_are_found_by_name_in_the_tree_and_in_the_older_dictionary() {
    let catalog = "/Names << /Dests 6 0 R >> /Dests << /old [5 0 R /Fit] /both [5 0 R /Fit] >>";
    let more = [
        "<< /Kids [7 0 R 8 0 R 9 0 R] >>",
        "<< /Limits [(a) (c)] /Names [(a) [3 0 R /Fit] (both) [4 0 R /Fit]] >>",
        "<< /Limits [(m) (p)] /Kids [10 0 R 6 0 R] >>",
        // Without limits, and with a loop above: still found.
        "<< /Names [(z) << /D [5 0 R /XYZ 0 400 0] >>] >>",
        "<< /Limits [(m) (p)] /Names [(n) 11 0 R (p) [4 0 R /Fit]] >>",
        "[5 0 R /Fit]",
    ];
    for (name, want) in [
        ("(a)", page(0, 0.0)),
        ("(both)", page(1, 0.0)),
        ("(n)", page(2, 0.0)),
        ("(p)", page(1, 0.0)),
        ("(z)", page(2, 100.0)),
        ("/old", page(2, 0.0)),
        ("(old)", page(2, 0.0)),
        ("(b)", Target::Elsewhere),
    ] {
        assert_eq!(leads(catalog, &format!("/Dest {name}"), &more), want, "{name}");
    }
}

#[test]
fn a_tree_of_names_that_goes_round_in_circles_ends() {
    // Sixteen children, each the tree itself.
    let kids = "6 0 R ".repeat(16);
    let more = [&*format!("<< /Kids [{kids}] >>")];
    let got = leads("/Names << /Dests 6 0 R >>", "/Dest (a)", &more);
    assert_eq!(got, Target::Elsewhere);
}

#[test]
fn an_address_is_handed_on_as_written_joined_to_the_base_if_it_has_no_scheme() {
    let base = "/URI << /Base (http://a.example/) >>";
    for (catalog, uri, want) in [
        ("", "https://b.example/?q=1", "https://b.example/?q=1"),
        (base, "https://b.example/", "https://b.example/"),
        (base, "page.html", "http://a.example/page.html"),
        ("", "page.html", "page.html"),
    ] {
        let entries = format!("/A << /S /URI /URI ({uri}) >>");
        assert_eq!(leads(catalog, &entries, &[]), address(want), "{uri} with {catalog}");
    }
}

#[test]
fn every_other_action_leads_elsewhere() {
    for action in [
        "/A << /S /Launch /F (calc.exe) >>",
        "/A << /S /GoToR /F (other.pdf) /D [0 /Fit] >>",
        "/A << /S /JavaScript /JS (app.alert\\(1\\)) >>",
        "/A << /S /SubmitForm /F (http://a.example/) >>",
        "/A << /S /URI >>",
        "/A << /S /URI /URI 5 >>",
        "/A 77 0 R",
        "",
    ] {
        assert_eq!(leads("", action, &[]), Target::Elsewhere, "{action}");
    }
}
