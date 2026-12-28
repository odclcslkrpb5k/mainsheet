//! Links and bookmarks (ECMA-388 §16): where a reference leads, by the lists of two documents in one sequence.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_xps_syntax::{Meter, Package, Target};

/// The namespace of the other dialect, ECMA-388.
const OXPS: &str = "http://schemas.openxps.org/oxps/v1.0";

/// Two documents, of three pages and of two: `Top` is on pages 2 and 5, `Näher` on 3, `Other` on 4.
fn parts() -> Parts {
    let mut parts = Parts::new(MS, &[&page(""), &page(""), &page("")]);
    let listed = |source: &str, names: &str| {
        let names: Vec<_> =
            names.split_whitespace().map(|name| format!("<LinkTarget Name='{name}'/>")).collect();
        let targets = if names.is_empty() {
            String::new()
        } else {
            format!("<PageContent.LinkTargets>{}</PageContent.LinkTargets>", names.concat())
        };
        format!("<PageContent Source='{source}'>{targets}</PageContent>")
    };
    parts.document = format!(
        "<FixedDocument xmlns='{MS}'>{}{}{}</FixedDocument>",
        listed("p/1.fpage", ""),
        listed("p/2.fpage", "Top Second"),
        listed("p/3.fpage", "Näher Top")
    );
    let second = format!(
        "<FixedDocument xmlns='{MS}'>{}{}</FixedDocument>",
        listed("p/4.fpage", "Other"),
        listed("p/5.fpage", "Top")
    );
    parts.sequence = format!(
        "<FixedDocumentSequence xmlns='{MS}'><DocumentReference Source='/d/1.fdoc'/><DocumentReference Source='/e/2.fdoc'/></FixedDocumentSequence>"
    );
    parts.others.push(file("e/2.fdoc", second.as_bytes()));
    for name in ["e/p/4.fpage", "e/p/5.fpage"] {
        parts.others.push(file(name, page("").as_bytes()));
    }
    parts
}

fn meter() -> Meter {
    Meter::new(1 << 30)
}

/// Where a reference in a part leads.
fn from(part: &str, reference: &str) -> Target {
    let data = parts().write();
    let package = Package::open(&data, &mut meter()).unwrap();
    let places = package.places(&mut meter()).unwrap();
    package.target(&places, package.find(part).unwrap(), reference).unwrap()
}

#[test]
fn a_name_leads_to_the_first_page_that_is_listed_with_it() {
    let here = |reference: &str| from("d/p/1.fpage", reference);
    assert_eq!(here("../1.fdoc#Second"), Target::Page(1));
    assert_eq!(here("../1.fdoc#Top"), Target::Page(1));
    // In the document that is meant, though another has it before.
    assert_eq!(here("/e/2.fdoc#Top"), Target::Page(4));
    assert_eq!(from("e/p/4.fpage", "#Top"), Target::Page(4));
    // Only another document has it.
    assert_eq!(here("../1.fdoc#Other"), Target::Page(3));
    assert_eq!(here("/s.fdseq#Other"), Target::Page(3));
    // As it is, and as addresses write it.
    assert_eq!(here("../1.fdoc#Näher"), Target::Page(2));
    assert_eq!(here("../1.fdoc#N%C3%A4her"), Target::Page(2));
    // The folder is wrong and the name is right.
    assert_eq!(here("../../nowhere/9.fdoc#Second"), Target::Page(1));
}

#[test]
fn a_number_counts_the_pages_of_all_documents() {
    let here = |reference: &str| from("d/p/1.fpage", reference);
    assert_eq!(here("../../s.fdseq#5"), Target::Page(4));
    assert_eq!(here("../1.fdoc#4"), Target::Page(3));
    // There is no page 0 and no page 6: the name is ignored, and what is left is the start.
    assert_eq!(here("../../s.fdseq#0"), Target::Page(0));
    assert_eq!(here("../../s.fdseq#6"), Target::Page(0));
}

#[test]
fn without_a_name_or_with_an_unknown_one_it_leads_to_the_part() {
    let here = |reference: &str| from("d/p/1.fpage", reference);
    assert_eq!(here("3.fpage"), Target::Page(2));
    assert_eq!(here("3.fpage#Unknown"), Target::Page(2));
    assert_eq!(here("/e/2.fdoc"), Target::Page(3));
    assert_eq!(here("/e/2.fdoc#Unknown"), Target::Page(3));
    assert_eq!(here("#Unknown"), Target::Page(0));
}

#[test]
fn what_is_outside_is_an_address_and_what_is_neither_is_elsewhere() {
    let here = |reference: &str| from("d/p/1.fpage", reference);
    let address = |text: &str| Target::Address(text.to_owned());
    assert_eq!(here(" https://example.com/a#Top "), address("https://example.com/a#Top"));
    // Whether it is followed is not said here.
    assert_eq!(here("file:///etc/passwd"), address("file:///etc/passwd"));
    for reference in
        ["", "nothing.fpage", "//host/share", "../../_rels/.rels", "/[Content_Types].xml"]
    {
        assert_eq!(here(reference), Target::Elsewhere, "{reference}");
    }
}

/// The bookmarks of the first document, whose part has these entries.
fn bookmarks(namespace: &str, entries: &str) -> Vec<(u32, String, Target)> {
    let mut parts = parts();
    let relation = format!(
        "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='a' Type='{namespace}/documentstructure' Target='x/s.struct'/></Relationships>"
    );
    let structure = format!(
        "<DocumentStructure xmlns='{namespace}/documentstructure'><DocumentStructure.Outline><DocumentOutline xml:lang='en'>{entries}</DocumentOutline></DocumentStructure.Outline></DocumentStructure>"
    );
    parts.others.push(file("d/_rels/1.fdoc.rels", relation.as_bytes()));
    parts.others.push(file("d/x/s.struct", structure.as_bytes()));
    let data = parts.write();
    let package = Package::open(&data, &mut meter()).unwrap();
    let places = package.places(&mut meter()).unwrap();
    let all = package.bookmarks(&places, &mut meter()).unwrap();
    all.into_iter().map(|b| (b.level, b.title, b.target)).collect()
}

#[test]
fn bookmarks_are_read_in_their_order() {
    let entries = "<OutlineEntry Description='One' OutlineTarget='../1.fdoc#Second'/>\
         <OutlineEntry OutlineLevel='2' Description='One &amp; a &lt;half' OutlineTarget='/s.fdseq#5'/>\
         <OutlineEntry OutlineLevel='nonsense' Description='Out' OutlineTarget='http://example.com/'/>";
    let expected = vec![
        (1, "One".to_owned(), Target::Page(1)),
        (2, "One & a <half".to_owned(), Target::Page(4)),
        (1, "Out".to_owned(), Target::Address("http://example.com/".to_owned())),
    ];
    assert_eq!(bookmarks(MS, entries), expected);
    assert_eq!(bookmarks(OXPS, entries), expected);
}

#[test]
fn bookmarks_that_cannot_be_read_are_none() {
    let good = "<OutlineEntry Description='One' OutlineTarget='../1.fdoc'/>";
    assert_eq!(bookmarks(MS, good).len(), 1);
    assert_eq!(bookmarks(MS, &format!("{good}<broken")), []);
    // Of a namespace of their own they are something else.
    assert_eq!(bookmarks("urn:other", good), []);
    // As many as are kept, and no more.
    assert_eq!(bookmarks(MS, &good.repeat(17_000)).len(), 1 << 14);
}
