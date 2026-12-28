//! What a style sheet is read as, above all where it is wrong.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

use mainsheet_css::{Declaration, Element, Error, Meter, Place, Rules, Sheet, Walk};

/// A page in CSS pixels, as wide as six inches less the margins.
const PAGE: (f64, f64) = (432.0, 720.0);

fn read(text: &str) -> Sheet {
    Sheet::read(text, PAGE, &mut Meter::new(1 << 30)).unwrap()
}

fn written(all: &[Declaration]) -> String {
    let one = |d: &Declaration| {
        format!("{}={}{}", d.name, d.value, if d.is_important { "!" } else { "" })
    };
    all.iter().map(one).collect::<Vec<_>>().join(";")
}

/// A paragraph of class `a`, by itself.
struct Paragraph;

impl Element for Paragraph {
    fn tag(&self) -> &'static str {
        "p"
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        (name == "class").then_some("a")
    }
    fn place(&self) -> Place {
        Place { at: 1, of: 1, at_of_name: 1, of_name: 1 }
    }
    fn is_empty(&self) -> bool {
        false
    }
    fn language(&self) -> &'static str {
        "en"
    }
}

/// The declarations that a paragraph gets from a sheet, in the sheet's order.
fn paragraph(text: &str) -> String {
    let mut rules = Rules::default();
    let sheet = read(text);
    let blocks: Vec<_> = sheet.blocks().map(written).collect();
    rules.add(sheet, 0).unwrap();
    let mut found = Walk::new(&rules).unwrap().enter(&Paragraph, &mut Meter::new(1 << 30)).unwrap();
    found.sort_unstable_by_key(|found| found.block);
    let all: Vec<_> =
        found.iter().map(|found| blocks[usize::try_from(found.block).unwrap()].clone()).collect();
    all.join("|")
}

#[test]
fn rules_are_read_and_comments_are_not() {
    assert_eq!(paragraph("p { color : red ; margin: 0 1px }"), "color=red;margin=0 1px");
    assert_eq!(paragraph("/* a */p/**/{/* b */COLOR:/*c*/Red;;}/*"), "color=/*c*/Red");
    assert_eq!(paragraph("\u{feff}p{a:1}"), "a=1", "a mark of the byte order is no part of it");
    assert_eq!(paragraph("<!-- p{a:1} --> p{b:2}"), "a=1|b=2");
    assert_eq!(
        paragraph("p{a:1!important;b:2 ! IMPORTANT ;c:'!important';d:3 !important x}"),
        "a=1!;b=2!;c='!important';d=3 !important x"
    );
    // Names may be written in other ways.
    assert_eq!(paragraph("\\70 {a:1} .\\000061{b:2} \\p{c:3}"), "a=1|b=2|c=3");
    // The end of the sheet ends all that is open.
    assert_eq!(paragraph("p{a:1;b:url(x"), "a=1;b=url(x");
}

#[test]
fn what_is_wrong_is_left_out_and_nothing_else() {
    assert_eq!(paragraph("p{a:1;b;c 2;:3;d:;e:5}"), "a=1;e=5");
    // Up to the next `;` that is in no bracket.
    assert_eq!(paragraph("p{a 1 (;) [;] {b:2;} ;c:3}"), "c=3");
    assert_eq!(paragraph("p{a:'x\n;b:2;c:3}"), "b=2;c=3", "a text that a line ends");
    assert_eq!(
        paragraph("p{a:1}} p{b:2} p{c:3}"),
        "a=1|c=3",
        "a bracket too many spoils the next rule"
    );
    assert_eq!(paragraph("p,{a:1} p>{b:2} p!{c:3} p:none{d:4} p,q::x{e:5} p{f:6}"), "f=6");
    assert_eq!(
        paragraph("@none p{a:1} p{b:2} @none x; p{c:3} @page{margin:0} p{d:4}"),
        "b=2|c=3|d=4"
    );
}

#[test]
fn only_what_is_for_a_page_counts() {
    let is_ours = |media: &str| !paragraph(&format!("@media {media}{{p{{a:1}}}}")).is_empty();
    for ours in [
        "all",
        "screen",
        "only screen",
        "print, screen",
        "not print",
        "(max-width: 432px)",
        "screen and (min-width:300px) and (max-width : 30em)",
        "(orientation:portrait)",
        "(min-height: 7.5in)",
        "not all and (max-width: 100px)",
        "",
        "(color)",
    ] {
        assert!(is_ours(ours), "{ours}");
    }
    for other in [
        "print",
        "amzn-kf8",
        "amzn-mobi, print",
        "not screen",
        "(max-width: 431px)",
        "(orientation: landscape)",
        "(monochrome)",
        // What is not known is not ours, and neither is its contrary.
        "(hover: hover)",
        "not all and (hover: hover)",
        "screen (color)",
        "(max-width: 1x)",
        "(max-width)",
        "and (color)",
    ] {
        assert!(!is_ours(other), "{other}");
    }
    assert_eq!(
        paragraph("@media screen{@media print{p{a:1}} @media all{p{b:2}}} p{c:3}"),
        "b=2|c=3"
    );
}

#[test]
fn other_sheets_and_fonts_are_told() {
    let sheet = read(
        "@charset 'utf-8'; @import 'a.css'; @import url(b.css) screen; @import url('c.css') print; @import x; @import \"d.css\"; p{a:1} @import 'late.css';",
    );
    let addresses: Vec<_> = sheet.imports.iter().map(|import| import.address.as_str()).collect();
    assert_eq!(addresses, ["a.css", "b.css", "d.css"]);
    let sheet = read("@font-face{font-family:A;src:url(a.otf)} @media print{@font-face{b:1}}");
    let fonts: Vec<_> = sheet.fonts.iter().map(|font| written(font)).collect();
    assert_eq!(fonts, ["font-family=A;src=url(a.otf)"]);
}

#[test]
fn limits_hold_and_all_work_is_paid_for() {
    let open = |text: &str| Sheet::read(text, PAGE, &mut Meter::new(1 << 40)).err();
    let deep = |n: usize| format!("p{{a:{}}}", "(".repeat(n));
    assert_eq!(open(&deep(63)), None);
    assert_eq!(open(&deep(64)), Some(Error::Limit("the depth of brackets in a style sheet")));
    assert_eq!(
        open(&"@media all{".repeat(100)),
        Some(Error::Limit("the depth of brackets in a style sheet"))
    );
    assert_eq!(open(&" ".repeat((1 << 20) + 1)), Some(Error::Limit("the size of a style sheet")));
    let mut rules = Rules::default();
    let many = |n: usize| format!("{}q{{a:1}}", "p,".repeat(n));
    rules.add(read(&many(19_999)), 0).unwrap();
    assert_eq!(rules.add(read(&many(0)), 0), Err(Error::Limit("the number of selectors")));
    let short = Sheet::read("p{a:1}", PAGE, &mut Meter::new(100)).unwrap_err();
    assert_eq!(short, Error::WorkLimit);
}
