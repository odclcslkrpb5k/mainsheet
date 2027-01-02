//! Where a line may end.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_css::Meter;
use mainsheet_epub_page::{Error, line_ends};
use paranoid_unicode::Break;

/// A text with `|` wherever a line may end, and `/` where it must.
fn parted(text: &str) -> String {
    let text: Vec<char> = text.chars().collect();
    let ends = line_ends(&text, &mut Meter::new(1 << 20)).unwrap();
    let mut out = String::new();
    for (end, c) in ends.into_iter().zip(text) {
        out.push_str(match end {
            Break::No => "",
            Break::May => "|",
            Break::Must => "/",
        });
        out.push(c);
    }
    out
}

/// What Chrome does, each of them asked of it.
#[test]
fn lines_end_where_browsers_end_them() {
    for expected in [
        "one |two-|three",
        // The annex keeps the first together, and parts the second.
        "1990-|2000 |at |-5",
        "http://a.b/c/d",
        "a#|(b) |c=|[d]",
        "x!y |x/y",
        "10,5 |10.5",
        "what?|-|-|no",
        "(a)$5",
        "漢|字、|仮|名",
        "a\u{A0}b |c\u{2011}d",
        "a\n/b",
    ] {
        let plain: String = match expected {
            // (The one with a stroke of its own is none of these.)
            "http://a.b/c/d" | "x!y |x/y" => expected.replace('|', ""),
            _ => expected.replace(['|', '/'], ""),
        };
        assert_eq!(parted(&plain), expected);
    }
}

#[test]
fn work_is_paid_for() {
    let text = ['a'; 1000];
    let mut meter = Meter::new(1 << 20);
    line_ends(&text, &mut meter).unwrap();
    assert!(meter.used() >= 1000);
    assert!(matches!(line_ends(&text, &mut Meter::new(999)), Err(Error::Styles(_))));
}
