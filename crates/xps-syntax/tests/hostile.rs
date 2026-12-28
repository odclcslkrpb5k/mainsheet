//! Documents made to cost much: every limit is reached, and what they cost is charged.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_xps_syntax::{Error, Meter, Package};

/// Reads the first page of a document, and says what that cost.
fn cost(parts: &Parts, allowed: u64) -> (Result<(), Error>, u64) {
    let data = parts.write();
    let mut meter = Meter::new(u64::MAX);
    let package = Package::open(&data, &mut meter).unwrap();
    let mut meter = Meter::new(allowed);
    let result = package.page(0, &mut meter).map(|_page| ());
    (result, meter.used())
}

fn cost_of(content: &str) -> (Result<(), Error>, u64) {
    cost(&Parts::new(MS, &[&page(content)]), u64::MAX)
}

fn is_xml_limit(result: &Result<(), Error>, wanted: &str) -> bool {
    matches!(result, Err(Error::Xml(error)) if error.to_string().contains(wanted))
}

#[test]
fn elements_in_each_other_have_a_bottom() {
    let nested =
        |depth: usize| format!("{}{}", "<Canvas>".repeat(depth), "</Canvas>".repeat(depth));
    // The page itself is one of the 256.
    assert_eq!(cost_of(&nested(255)).0, Ok(()));
    assert!(is_xml_limit(&cost_of(&nested(256)).0, "elements within elements"));
}

#[test]
fn an_element_has_so_many_attributes() {
    let spaces = |count: usize| {
        (0..count).map(|i| format!(" xmlns:n{i}='urn:{i}'")).collect::<Vec<_>>().concat()
    };
    assert_eq!(cost_of(&format!("<Path{}/>", spaces(128))).0, Ok(()));
    let more = cost_of(&format!("<Path{}/>", spaces(129))).0;
    assert!(is_xml_limit(&more, "attributes of an element"), "{more:?}");
}

#[test]
fn a_page_has_so_many_elements() {
    // The page is one of the million.
    let (result, used) = cost_of(&"<Path/>".repeat(999_999));
    assert_eq!(result, Ok(()));
    // Each at least what an element is charged, and seven bytes.
    assert!(used > 999_999 * 180, "{used}");
    assert_eq!(
        cost_of(&"<Path/>".repeat(1_000_000)).0,
        Err(Error::Limit("the elements of a page"))
    );
}

#[test]
fn a_page_has_so_much_markup() {
    // Half in the page and half in its dictionary: each alone would do.
    let spaces = " ".repeat(17 << 20);
    let dictionary = format!("<ResourceDictionary xmlns='{MS}'>{spaces}</ResourceDictionary>");
    let resources =
        "<FixedPage.Resources><ResourceDictionary Source='/a.dict'/></FixedPage.Resources>";
    let with = |content: &str| {
        let mut parts = Parts::new(MS, &[&page(content)]);
        parts.others.push(file("a.dict", dictionary.as_bytes()));
        parts
    };
    let (result, used) = cost(&with(resources), u64::MAX);
    assert_eq!(result, Ok(()));
    assert!(used > 12 * (17 << 20), "{used}");
    let both = with(&format!("{resources}{spaces}"));
    assert_eq!(cost(&both, u64::MAX).0, Err(Error::Limit("the markup of a page")));
    // What is not allowed is not done.
    assert_eq!(cost(&both, 1 << 20), (Err(Error::WorkLimit), 1 << 20));
}

#[test]
fn a_page_has_so_many_resources() {
    // In the worst order: each before all others.
    let named = |count: usize| {
        let list: Vec<_> = (0..count)
            .rev()
            .map(|i| format!("<SolidColorBrush x:Key='k{i:05}' Color='#112233'/>"))
            .collect();
        let list = list.concat();
        format!(
            "<FixedPage.Resources><ResourceDictionary>{list}</ResourceDictionary></FixedPage.Resources>"
        )
    };
    let (result, used) = cost_of(&named(10_000));
    assert_eq!(result, Ok(()));
    // Room is made for each: half of ten thousand squared.
    assert!(used > 50_000_000, "{used}");
    assert_eq!(cost_of(&named(10_001)).0, Err(Error::Limit("the resources of a page")));
}

#[test]
fn looking_for_a_resource_is_charged_for_every_dictionary() {
    let brush = "<SolidColorBrush x:Key='a' Color='#112233'/>";
    let first = format!(
        "<FixedPage.Resources><ResourceDictionary>{brush}</ResourceDictionary></FixedPage.Resources>"
    );
    let open = "<Canvas><Canvas.Resources><ResourceDictionary/></Canvas.Resources>".repeat(250);
    let page_with = |paths: usize| {
        let paths = "<Path Fill='{StaticResource a}'/>".repeat(paths);
        cost_of(&format!("{first}{open}{paths}{}", "</Canvas>".repeat(250))).1
    };
    let each = (page_with(2000) - page_with(1000)) / 1000;
    assert!(each > 250 * 30, "{each}");
}

#[test]
fn a_document_has_so_many_pages() {
    let listing = |count: usize| {
        let mut parts = Parts::new(MS, &[]);
        let list = "<PageContent Source='/x'/>".repeat(count);
        parts.document = format!("<FixedDocument xmlns='{MS}'>{list}</FixedDocument>");
        let data = parts.write();
        Package::open(&data, &mut Meter::new(u64::MAX)).map(|package| package.pages().len())
    };
    // (None of them is there. One that is may be listed once.)
    assert_eq!(listing(100_000), Ok(100_000));
    assert_eq!(listing(100_001), Err(Error::Limit("the number of pages")));
}

#[test]
fn errors_say_what_is_wrong() {
    for (error, wanted) in [
        (Error::NotXps, "not an XPS document"),
        (Error::Zip(mainsheet_zip::Error::Refused("x")), "refused: x"),
        (Error::Xml(paranoid_xml::Error::Unfinished), "the document is not finished"),
        (Error::Refused("x"), "refused: x"),
        (Error::Missing("x"), "missing: x"),
        (Error::Limit("x"), "over the limit: x"),
        (Error::WorkLimit, "the document takes too much work"),
        (Error::OutOfMemory, "out of memory"),
    ] {
        assert_eq!(error.to_string(), wanted);
    }
}

/// A page whose root declares so many prefixes for namespaces with names of `letters`.
fn with_prefixes(count: usize, letters: usize, more: &str, content: &str) -> String {
    let names: Vec<_> =
        (0..count).map(|i| format!(" xmlns:n{i}='{}{i}'", "u".repeat(letters))).collect();
    page(content).replacen(" xml:lang", &format!("{} {more} xml:lang", names.concat()), 1)
}

#[test]
fn names_of_namespaces_that_are_ignored_are_short() {
    let with = |letters: usize| {
        let page = with_prefixes(1, letters, "mc:Ignorable='n0'", "<Path/>");
        cost(&Parts::new(MS, &[&page]), u64::MAX).0
    };
    assert_eq!(with(255), Ok(()));
    assert_eq!(with(256), Err(Error::Limit("the name of a namespace")));
}

#[test]
fn content_that_is_kept_is_named_once_and_seldom() {
    let with = |words: &str| {
        let more = format!("mc:Ignorable='n0' mc:ProcessContent='{words}'");
        cost(&Parts::new(MS, &[&with_prefixes(1, 200, &more, "<n0:a/>")]), u64::MAX)
    };
    // The same ten thousand times: looked up each time, and held once.
    let (result, used) = with(&"n0:a ".repeat(10_000));
    assert_eq!(result, Ok(()));
    assert!(used > 10_000 * 400, "{used}");
    let many = |count: usize| (0..count).map(|i| format!("n0:a{i} ")).collect::<Vec<_>>().concat();
    assert_eq!(with(&many(64)).0, Ok(()));
    assert_eq!(with(&many(65)).0, Err(Error::Limit("elements whose content is kept")));
}

#[test]
fn finding_what_prefixes_stand_for_is_charged() {
    let cost_of = |more: &str, content: &str| {
        cost(&Parts::new(MS, &[&with_prefixes(100, 10, more, content)]), u64::MAX).1
    };
    let must = cost_of(&format!("mc:MustUnderstand='{}'", "mc ".repeat(10_000)), "");
    assert!(must > 10_000 * 400, "{must}");
    let choice = format!(
        "<mc:AlternateContent><mc:Choice Requires='{}'/></mc:AlternateContent>",
        "v ".repeat(10_000)
    );
    let requires = cost_of("", &choice);
    assert!(requires > 10_000 * 400, "{requires}");
}

#[test]
fn finding_pages_is_charged_by_their_names() {
    let cost = |folder: usize| {
        let mut parts = Parts::new(MS, &[]);
        parts.sequence =
            parts.sequence.replace("/d/1.fdoc", &format!("/{}/1.fdoc", "f".repeat(folder)));
        let list = "<PageContent Source='x'/>".repeat(1000);
        let document = format!("<FixedDocument xmlns='{MS}'>{list}</FixedDocument>");
        parts.others.push(file(&format!("{}/1.fdoc", "f".repeat(folder)), document.as_bytes()));
        let data = parts.write();
        let mut meter = Meter::new(u64::MAX);
        Package::open(&data, &mut meter).unwrap();
        meter.used()
    };
    let more = cost(1000) - cost(1);
    assert!(more > 1000 * 999 * 20, "{more}");
}
