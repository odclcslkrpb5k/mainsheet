//! Books made to cost much: what they cost is charged, and the seeds of the fuzzer are what they should be.

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::disallowed_methods,
    reason = "tests: a failure is a panic, the numbers are the tests' own, and the seeds are files"
)]

mod common;

use common::{book, item, package, with_package};
use mainsheet_epub_syntax::{Book, Meter, Tree};

/// What it costs to open a book with this package.
fn cost(text: &str) -> u64 {
    let data = book(&with_package(text));
    let mut meter = Meter::new(u64::MAX);
    Book::open(&data, &mut meter).unwrap();
    meter.used()
}

#[test]
fn a_chapter_that_leads_far_costs_as_much_as_it_is_long() {
    // Each of so many has the next for a fallback, and stands in the order of reading.
    let chain = |count: usize| {
        let items: Vec<_> = (0..count)
            .map(|i| item(&format!("i{i}"), "a.mov", &format!("fallback=\"i{}\"", i + 1)))
            .collect();
        let refs: Vec<_> = (0..count).map(|i| format!("<itemref idref=\"i{i}\"/>")).collect();
        package("", &items.concat(), &format!("<spine>{}</spine>", refs.concat()))
    };
    let (some, more) = (cost(&chain(1000)), cost(&chain(4000)));
    assert!(more < some * 5, "{some} {more}");
}

#[test]
fn naming_a_chapter_costs_little_and_not_the_chapter() {
    let one = item("one", "text/one.xhtml", "");
    let named = |count: usize| {
        package("", &one, &format!("<spine>{}</spine>", "<itemref idref=\"one\"/>".repeat(count)))
    };
    let each = (cost(&named(10_000)) - cost(&named(1000))) / 9000;
    assert!((500..5000).contains(&each), "{each}");
}

#[test]
fn what_is_in_a_chapter_is_charged() {
    let read = |body: &str| {
        let text =
            format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body>{body}</body></html>");
        let mut meter = Meter::new(u64::MAX);
        Tree::read(text.as_bytes(), &mut meter).unwrap();
        meter.used() / 1000
    };
    let few = read("");
    // A thousand of each: what they take in time was measured, and a unit is about a nanosecond.
    for (body, least) in [
        ("<br/>", 120),
        ("<p a=''/>", 270),
        ("<p>a</p>", 240),
        ("a&amp;", 2),
        ("&nbsp;", 30),
        ("<!--x-->", 5),
    ] {
        let used = read(&body.repeat(1000)) - few;
        assert!(used >= least, "{body}: {used}");
    }
}

#[test]
fn the_seeds_are_right_books() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/epub");
    let mut count = 0;
    for seed in std::fs::read_dir(dir).unwrap() {
        let path = seed.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut parts = text.split('\0');
        let tree = Tree::read(parts.next().unwrap().as_bytes(), &mut Meter::new(1 << 30)).unwrap();
        assert_eq!(tree.cut().is_some(), path.ends_with("cut"), "{}", path.display());
        // The package names parts of the fuzzer's own book: it is opened there. It is one, at least.
        assert!(parts.next().is_none_or(|package| package.starts_with("<package ")));
        count += 1;
    }
    assert_eq!(count, 4);
}
