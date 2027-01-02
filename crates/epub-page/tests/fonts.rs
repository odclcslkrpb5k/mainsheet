//! Which font a letter is set in.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

mod common;

use common::books::book;
use common::{parts, styled};
use mainsheet_css::{Meter, Px, Style};
use mainsheet_epub_page::{Error, FontFiles, Fonts, Heights, KeptFonts, Used};
use mainsheet_epub_syntax::{Book, Node};
use std::path::Path;

/// More work than any of these chapters takes.
const PLENTY: u64 = 1 << 32;

/// The fonts of a chapter with files in its book; `check` is given them and the style of each element of the body, in their order.
fn with_fonts<T>(
    (head, body): (&str, &str),
    files: &[(&str, Vec<u8>)],
    meter: &mut Meter,
    check: impl FnOnce(&mut Fonts<'_>, &[Style], &mut Meter) -> T,
) -> Result<T, Error> {
    let (tree, chapter) = styled(head, body, &[]);
    let mut all = parts(head, body, &[]);
    all.extend(files.iter().map(|(name, data)| (format!("OEBPS/{name}"), data.clone())));
    let data = book(&all);
    let opened = Book::open(&data, &mut Meter::new(PLENTY)).map_err(Error::Part)?;
    let files = FontFiles::read(&opened, &chapter, &mut KeptFonts::default(), meter)?;
    let is_body = |node| matches!(tree.get(node), Some(Node::Element(_, "body")));
    let inside = tree.nodes().skip_while(|&node| !is_body(node)).skip(1);
    let looks: Vec<Style> =
        inside.filter_map(|node| Some(chapter.looks(node)?.style.clone())).collect();
    Ok(check(&mut Fonts::new(&files), &looks, meter))
}

/// A font of the repository's: these are good fonts, whatever a book calls them.
#[expect(clippy::disallowed_methods, reason = "a file of the repository's, and no document")]
fn liberation(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fonts/liberation");
    std::fs::read(folder.join(format!("Liberation{name}.ttf"))).unwrap()
}

/// How wide an `i` and an `m` are in a font, in parts of its square: which of the files it is.
fn widths(fonts: &Fonts<'_>, used: Used) -> [u16; 2] {
    let face = fonts.face(used.font).unwrap();
    ['i', 'm'].map(|c| face.advance(face.glyph(c).unwrap()))
}

/// The same of a file.
fn widths_in(name: &str) -> [u16; 2] {
    let data = liberation(name);
    let face = paranoid_font::Face::parse(&data, 0).unwrap();
    ['i', 'm'].map(|c| face.advance(face.glyph(c).unwrap()))
}

fn used(fonts: &mut Fonts<'_>, style: &Style, c: char, meter: &mut Meter) -> Used {
    let list = fonts.choose(style, meter).unwrap();
    fonts.font_of(list, c).unwrap()
}

/// What each element of a body is set in: the widths, whether it is made bolder, and whether it is made to lean.
fn all(head: &str, body: &str, files: &[(&str, Vec<u8>)]) -> Vec<([u16; 2], bool, bool)> {
    with_fonts((head, body), files, &mut Meter::new(PLENTY), |fonts, styles, meter| {
        let one = |style| {
            let used = used(fonts, style, 'm', meter);
            (widths(fonts, used), used.is_thickened, used.is_slanted)
        };
        styles.iter().map(one).collect()
    })
    .unwrap()
}

#[test]
fn what_a_book_does_not_bring_has_a_stand_in() {
    let body = "<p/><p style='font-family: Arial'/><p style='font-family: Nowhere, monospace'/>
        <p style='font-family: \"Times New Roman\"; font-weight: bold'/>
        <p style='font-family: sans-serif; font-style: italic; font-weight: 900'/>
        <p style='font-family: Nowhere'/>";
    let expected = [
        "Serif-Regular",
        "Sans-Regular",
        "Mono-Regular",
        "Serif-Bold",
        "Sans-BoldItalic",
        "Serif-Regular",
    ];
    let expected = expected.map(|name| (widths_in(name), false, false));
    assert_eq!(all("", body, &[]), expected);
}

#[test]
fn a_font_of_the_books_is_made_bold_or_made_to_lean_if_it_has_no_such() {
    let head = "<style>
        @font-face { font-family: 'One'; src: url(one.ttf) }
        @font-face { font-family: Two; src: url(one.ttf) }
        @font-face { font-family: Two; font-weight: bold; src: url(bold.ttf) }
        @font-face { font-family: Two; font-style: italic; src: url(italic.ttf) }
        p { font-family: ONE } q { font-family: two }</style>";
    let body = "<p/><p style='font-weight: bold'/><p style='font-style: italic'/>
        <q/><q style='font-weight: bold'/><q style='font-style: italic; font-weight: bold'/>";
    let files = [
        ("one.ttf", liberation("Mono-Regular")),
        ("bold.ttf", liberation("Sans-Bold")),
        ("italic.ttf", liberation("Serif-Italic")),
    ];
    let (one, bold, italic) =
        (widths_in("Mono-Regular"), widths_in("Sans-Bold"), widths_in("Serif-Italic"));
    let expected = [
        (one, false, false),
        (one, true, false),
        (one, false, true),
        (one, false, false),
        (bold, false, false),
        (italic, true, false),
    ];
    assert_eq!(all(head, body, &files), expected);
}

/// CSS Fonts 3 §5.2: which weight is taken if the one that is asked for is not there.
#[test]
fn the_nearest_weight_is_taken_in_the_standards_order() {
    let faces = [(300, "a"), (500, "b"), (800, "c")];
    let files: Vec<_> = ["Mono-Regular", "Sans-Regular", "Serif-Regular"]
        .iter()
        .zip(["a", "b", "c"])
        .map(|(font, name)| (name, liberation(font)))
        .collect();
    let rule = |(weight, file)| {
        format!("@font-face {{ font-family: W; font-weight: {weight}; src: url({file}) }}")
    };
    let rules = faces.map(rule).concat();
    let head = format!("<style>{rules} p {{ font-family: W }}</style>");
    let expected = [
        (200, "Mono-Regular"),
        (400, "Sans-Regular"),
        (500, "Sans-Regular"),
        (600, "Serif-Regular"),
        (900, "Serif-Regular"),
    ];
    let body = expected.map(|(weight, _)| format!("<p style='font-weight: {weight}'/>")).concat();
    let found: Vec<_> = all(&head, &body, &files).into_iter().map(|(widths, ..)| widths).collect();
    assert_eq!(found, expected.map(|(_, font)| widths_in(font)));
}

#[test]
fn a_file_that_is_no_font_is_passed_over() {
    let broken = liberation("Mono-Regular").split_off(1000);
    let head = "<style>
        @font-face { font-family: A; src: url(none.ttf), local(Arial), url(broken), url(good) }
        @font-face { font-family: B; src: url(broken) }
        p { font-family: A } q { font-family: B, sans-serif }</style>";
    let files = [("broken", broken), ("good", liberation("Mono-Bold"))];
    let found: Vec<_> = all(head, "<p/><q/>", &files).into_iter().map(|one| one.0).collect();
    assert_eq!(found, [widths_in("Mono-Bold"), widths_in("Sans-Regular")]);
}

/// A WOFF of a font whose tables are not packed, which is allowed (WOFF 1.0 §5).
fn woff(font: &[u8]) -> Vec<u8> {
    /// What stands before the directory of a WOFF, and an entry of it; and the same of a font (OpenType).
    const HEAD: usize = 44;
    const ENTRY: usize = 20;
    const FONT_HEAD: usize = 12;
    const FONT_ENTRY: usize = 16;
    let long = |n: usize| u32::try_from(n).unwrap().to_be_bytes();
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let (mut directory, mut tables) = (Vec::new(), Vec::new());
    for entry in font[FONT_HEAD..].as_chunks::<FONT_ENTRY>().0.iter().take(count) {
        let number = |at: usize| {
            usize::try_from(u32::from_be_bytes(entry[at..at + 4].try_into().unwrap())).unwrap()
        };
        let (at, len) = (number(8), number(12));
        directory.extend_from_slice(&entry[..4]);
        directory.extend(long(HEAD + ENTRY * count + tables.len()));
        directory.extend([long(len), long(len)].concat());
        directory.extend_from_slice(&entry[4..8]);
        tables.extend_from_slice(&font[at..at + len]);
        tables.resize(tables.len().next_multiple_of(4), 0);
    }
    let mut out = [b"wOFF", &font[..4]].concat();
    out.extend(long(HEAD + directory.len() + tables.len()));
    out.extend_from_slice(&font[4..6]);
    out.resize(out.len() + 2, 0);
    out.extend(long(FONT_HEAD + FONT_ENTRY * count + tables.len()));
    // Its version, and nothing of data about it or of its maker's own.
    out.resize(HEAD, 0);
    [out, directory, tables].concat()
}

#[test]
fn a_packed_font_is_unpacked() {
    let head =
        "<style>@font-face { font-family: A; src: url(a.woff) } p { font-family: A }</style>";
    let found = all(head, "<p/>", &[("a.woff", woff(&liberation("Mono-Regular")))]);
    assert_eq!(found, [(widths_in("Mono-Regular"), false, false)]);
}

#[test]
fn each_letter_is_of_the_first_font_that_has_it() {
    let head = "<style>
        @font-face { font-family: A; src: url(mono) }
        @font-face { font-family: A; src: url(bold); unicode-range: U+6D-6F }
        p { font-family: A }</style>";
    let files = [("mono", liberation("Mono-Regular")), ("bold", liberation("Sans-Bold"))];
    with_fonts((head, "<p/>"), &files, &mut Meter::new(PLENTY), |fonts, styles, meter| {
        let of = |fonts: &mut Fonts<'_>, c| used(fonts, &styles[0], c, &mut Meter::new(PLENTY));
        let [l, m, space] = ['l', 'm', ' '].map(|c| of(fonts, c));
        assert_eq!(widths(fonts, l), widths_in("Mono-Regular"));
        assert_eq!(widths(fonts, m), widths_in("Sans-Bold"));
        assert_eq!(l, space);
        // Neither the book's fonts nor Liberation have it.
        let far = of(fonts, '書');
        assert!(fonts.face(far.font).unwrap().glyph('書').is_some());
        assert_ne!(far, l);
        // None has this one: the first font shows that something is missing.
        let list = fonts.choose(&styles[0], meter).unwrap();
        assert_eq!(fonts.font_of(list, '\u{13000}'), Some(l));
        assert_eq!(
            ['a', '書', ' ', '\u{13000}'].map(|c| fonts.has(list, c)),
            [true, true, true, false]
        );
    })
    .unwrap();
}

#[test]
fn heights_are_whole_pixels_but_for_the_gap() {
    with_fonts(("", "<p/>"), &[], &mut Meter::new(PLENTY), |fonts, styles, meter| {
        let serif = used(fonts, &styles[0], ' ', meter);
        // 1825, -443 and 87 of 2048 (the font's `hhea`), at 16 pixels.
        let expected = Heights {
            above: Px::from_whole(14),
            below: Px::from_whole(3),
            gap: Px::new(87.0 * 16.0 / 2048.0),
        };
        assert_eq!(fonts.heights(serif.font, Px::from_whole(16).into()), expected);
    })
    .unwrap();
}

/// A chapter pays for the fonts that it names, and for no others.
#[test]
fn fonts_are_paid_for() {
    let head = |family| {
        format!(
            "<style>@font-face {{ font-family: A; src: url(a) }} p {{ font-family: {family} }}</style>"
        )
    };
    let files = [("a", liberation("Mono-Regular"))];
    let size = u64::try_from(files[0].1.len()).unwrap();
    // What it takes to unpack it alone.
    let mut meter = Meter::new(PLENTY);
    let mut all = parts("", "", &[]);
    all.push(("OEBPS/a".into(), files[0].1.clone()));
    let data = book(&all);
    let opened = Book::open(&data, &mut meter).unwrap();
    let before = meter.used();
    opened.read(opened.find("OEBPS/a").unwrap().unwrap(), files[0].1.len(), &mut meter).unwrap();
    let unpacking = meter.used() - before;
    let cost = |family, allowed| {
        let mut meter = Meter::new(allowed);
        let read = with_fonts((&head(family), "<p/>"), &files, &mut meter, |_, _, _| ());
        read.map(|()| meter.used())
    };
    assert_eq!(cost("B", size), Ok(0));
    assert!(cost("A", PLENTY).unwrap() >= unpacking + size);
    assert!(matches!(cost("A", size / 2), Err(Error::Styles(_) | Error::Part(_))));
}
