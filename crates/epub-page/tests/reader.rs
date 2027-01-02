//! Books read as the helper reads them: chapters laid out when they are asked for, and painted with their pictures.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

#[expect(dead_code, reason = "not all of it is used here")]
mod common;

use common::books::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_epub_page::{Reader, Rendered, Target, Trouble, Viewport};

/// At 96 dots to the inch a page is so many pixels.
const PAGE: (u32, u32) = (576, 864);
const DPI: f64 = 96.0;

/// A PNG of one colour.
fn png(width: u32, height: u32, colour: [u8; 3]) -> Vec<u8> {
    let crc = |data: &[u8]| {
        !data.iter().fold(u32::MAX, |crc, byte| {
            // (The polynomial of PNG, from its lowest bit on.)
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 }
            })
        })
    };
    let chunk = |kind: &[u8], data: &[u8]| {
        let said = [kind, data].concat();
        let length = u32::try_from(data.len()).unwrap().to_be_bytes();
        [&length[..], &said, &crc(&said).to_be_bytes()].concat()
    };
    // Eight bits a sample, three samples a pixel; no filter and no interlacing.
    let head = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
    let row = [&[0][..], &colour.repeat(usize::try_from(width).unwrap())].concat();
    let rows = row.repeat(usize::try_from(height).unwrap());
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6);
    let chunks = [chunk(b"IHDR", &head), chunk(b"IDAT", &packed), chunk(b"IEND", &[])];
    [&b"\x89PNG\r\n\x1a\n"[..], &chunks.concat()].concat()
}

const RED: [u8; 3] = [200, 0, 0];

/// A book whose chapters have these bodies, with a picture `r.png` of so many pixels.
fn made(bodies: &[&str], picture: (u32, u32)) -> Vec<u8> {
    let (mut items, mut order) = (item("r", "r.png", ""), String::new());
    let mut parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        ("OEBPS/r.png".into(), png(picture.0, picture.1, RED)),
    ];
    for (number, body) in bodies.iter().enumerate() {
        let name = format!("c{number}.xhtml");
        items += &item(&format!("c{number}"), &name, "");
        order = format!("{order}<itemref idref=\"c{number}\"/>");
        let chapter =
            format!("<html xmlns='http://www.w3.org/1999/xhtml'><head/><body>{body}</body></html>");
        parts.push((format!("OEBPS/{name}"), chapter.into()));
    }
    parts.insert(
        1,
        (PACKAGE.into(), package("", &items, &format!("<spine>{order}</spine>")).into()),
    );
    book(&parts)
}

fn shown(reader: &Reader<'_>, chapter: usize, page: u32) -> Rendered {
    let viewport = Viewport { x: 0, y: 0, width: PAGE.0, height: PAGE.1 };
    reader.render((chapter, page), DPI, viewport).unwrap()
}

/// How many pixels of a page have a colour.
fn count(rendered: &Rendered, colour: [u8; 3]) -> usize {
    rendered.pixmap.data().as_chunks::<3>().0.iter().filter(|pixel| **pixel == colour).count()
}

#[test]
fn pictures_are_shown_wherever_they_are_named() {
    let drawing = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'
        width='100%' height='100%' viewBox='0 0 30 40'><title>t</title><image width='30' height='40' xlink:href='r.png'/></svg>";
    let behind = "<div style='background: url(r.png) no-repeat; height: 100px'></div>";
    let data = made(&["<p><img src='r.png'/></p>", drawing, behind], (30, 40));
    let reader = Reader::open(&data).unwrap();
    assert_eq!(count(&shown(&reader, 0, 0), RED), 30 * 40);
    // As large as the page's width of 432 pixels lets it be, and its own sides to each other.
    assert_eq!(count(&shown(&reader, 1, 0), RED), 432 * 576);
    assert_eq!(count(&shown(&reader, 2, 0), RED), 30 * 40);
    assert!(!shown(&reader, 2, 0).features.has_lost_pictures);
}

#[test]
fn a_picture_that_is_not_there_is_told() {
    let gone = "<img src='gone.png' style='width: 50px; height: 20px'/>";
    let data = made(&[gone, "<p>a</p>"], (1, 1));
    let reader = Reader::open(&data).unwrap();
    let seen = shown(&reader, 0, 0);
    assert!(seen.features.has_lost_pictures);
    assert_eq!(count(&seen, [0xCC; 3]), 50 * 20);
    assert!(!shown(&reader, 1, 0).features.has_lost_pictures);
}

#[test]
fn a_picture_in_a_line_leaves_room_for_the_letters() {
    let data = made(&["<p><img src='r.png'/></p>", ""], (20, 2000));
    let reader = Reader::open(&data).unwrap();
    assert_eq!(reader.pages(0), Ok(1));
    let seen = shown(&reader, 0, 0);
    assert!(!seen.features.is_cut && count(&seen, RED) > 0);
    let larger = "<p><a style='font-size: 60px'><img src='r.png'/></a></p>";
    let data_of_larger = made(&[larger], (20, 2000));
    assert!(!shown(&Reader::open(&data_of_larger).unwrap(), 0, 0).features.is_cut);
    // An empty chapter has an empty page.
    assert_eq!(reader.pages(1), Ok(1));
    assert_eq!(count(&shown(&reader, 1, 0), [255; 3]), 576 * 864);
}

#[test]
fn a_chapter_has_the_same_pages_however_it_is_reached() {
    let text = "<p>Words that fill a line, and some more.</p>".repeat(150);
    let bodies = [&*text, "<p>a</p>", "<p>b</p>", &text];
    let data = made(&bodies, (1, 1));
    let forward = Reader::open(&data).unwrap();
    let counts: Vec<u32> = (0..4).map(|chapter| forward.pages(chapter).unwrap()).collect();
    assert!(counts[0] > 3 && counts[0] == counts[3] && counts[1] == 1, "{counts:?}");
    let back = Reader::open(&data).unwrap();
    let last = shown(&back, 3, 2);
    assert!(last.pixmap.data() == shown(&forward, 0, 2).pixmap.data());
    let found: Vec<u32> = (0..4).rev().map(|chapter| back.pages(chapter).unwrap()).collect();
    assert_eq!(found.into_iter().rev().collect::<Vec<_>>(), counts);
    // Painted once more, and a part of it.
    let part = Viewport { x: 72, y: 72, width: 100, height: 50 };
    let part = back.render((3, 2), DPI, part).unwrap();
    let whole = shown(&back, 3, 2);
    let row = |rendered: &Rendered, width: usize, x: usize, y: usize| {
        let start = (y * width + x) * 3;
        rendered.pixmap.data()[start..start + 300].to_vec()
    };
    assert!((0..50).all(|y| row(&part, 100, 0, y) == row(&whole, 576, 72, 72 + y)));
}

#[test]
fn what_is_not_there_is_not_shown() {
    let data = made(&["<p>a</p>"], (1, 1));
    let reader = Reader::open(&data).unwrap();
    let viewport = Viewport { x: 0, y: 0, width: 10, height: 10 };
    let why = |place, viewport| reader.render(place, DPI, viewport).unwrap_err();
    assert_eq!(why((0, 1), viewport), Trouble::NoSuchPage);
    assert_eq!(why((1, 0), viewport), Trouble::NoSuchPage);
    assert_eq!(reader.pages(1), Err(Trouble::NoSuchPage));
    let huge = Viewport { width: 100_000, height: 100_000, ..viewport };
    assert_eq!(why((0, 0), huge), Trouble::TooLarge);
}

/// What a chapter is charged for its fonts and pictures is the same whether another chapter had them before.
#[test]
fn what_was_read_before_is_charged_again() {
    use mainsheet_css::Meter;
    use mainsheet_epub_page::{FontFiles, KeptFonts};
    let font = include_bytes!("../../../fonts/liberation/LiberationMono-Regular.ttf");
    let head = "<style>@font-face { font-family: A; src: url(a) } p { font-family: A }</style>";
    let mut parts = common::parts(head, "<p/>", &[]);
    parts.push(("OEBPS/a".into(), font.to_vec()));
    let plenty = &mut Meter::new(1 << 40);
    let (_, looks) = common::styled_with(&parts, plenty).unwrap();
    let data = book(&parts);
    let opened = mainsheet_epub_syntax::Book::open(&data, plenty).unwrap();
    let mut kept = KeptFonts::default();
    let mut read = || {
        let mut meter = Meter::new(1 << 40);
        FontFiles::read(&opened, &looks, &mut kept, &mut meter).unwrap();
        meter.used()
    };
    let (first, second) = (read(), read());
    assert!(first == second && first > 100_000, "{first} {second}");
}

/// A book of pages of fixed size: a chapter with this head and body, and a picture that is a chapter itself.
fn fixed(head: &str, body: &str) -> Vec<u8> {
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head>{head}</head><body>{body}</body></html>"
    );
    let meta = "<meta property='rendition:layout'>pre-paginated</meta>";
    let items = item("c", "c.xhtml", "") + &item("r", "r.png", "");
    let spine = "<spine><itemref idref='c'/><itemref idref='r'/></spine>";
    book(&vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        (PACKAGE.into(), package(meta, &items, spine).into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
        ("OEBPS/r.png".into(), png(30, 40, RED)),
    ])
}

#[test]
fn a_fixed_page_has_its_own_size_and_all_things_their_places() {
    let style = "position: absolute; width: 50px; height: 20px; background: #c80000";
    let body = format!(
        "<div style='{style}; left: 250px; top: 290px'></div><div style='{style}; left: 0; top: 1000px'></div>"
    );
    let data = fixed("<meta name='viewport' content='width=300, height=400'/>", &body);
    let reader = Reader::open(&data).unwrap();
    // In points, of which three are four pixels.
    assert_eq!(reader.page_size(0), (225.0, 300.0));
    assert_eq!(reader.pages(0), Ok(1));
    let viewport = Viewport { x: 0, y: 0, width: 300, height: 400 };
    let seen = reader.render((0, 0), DPI, viewport).unwrap();
    assert_eq!(count(&seen, RED), 50 * 20);
    let at = (290 * 300 + 250) * 3;
    assert_eq!(seen.pixmap.data()[at..at + 3], RED);
    // The picture is a page of its own size, without a margin.
    assert_eq!(reader.page_size(1), (22.5, 30.0));
    let viewport = Viewport { x: 0, y: 0, width: 30, height: 40 };
    assert_eq!(count(&reader.render((1, 0), DPI, viewport).unwrap(), RED), 30 * 40);
}

#[test]
fn a_page_says_a_size_within_reason() {
    let size = |content: &str| {
        let head = format!("<meta name='viewport' content='{content}'/>");
        Reader::open(&fixed(&head, "")).unwrap().page_size(0)
    };
    assert_eq!(size("width=1200px;height = 1600px"), (900.0, 1200.0));
    assert_eq!(size("width=1e30, height=0.001"), (7500.0, 12.0));
    // One that says none that is a number has the size of any other.
    for none in
        ["width=device-width, height=device-height", "width=300", "width=NaN, height=-5", ""]
    {
        assert_eq!(size(none), (432.0, 648.0), "{none}");
    }
}

/// What stands around what is drawn in the tests of drawings.
const DRAWING: &str =
    "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'";

#[test]
fn drawings_are_drawn_as_large_as_they_are_laid_out() {
    // A square of a quarter of the drawing, which is made twice as large by the style; and the colour of the text around it.
    let square = format!(
        "<div style='color: #c80000'>{DRAWING} viewBox='0 0 40 40' style='display: block; width: 80px'>
        <g><rect x='10' y='10' width='20' height='20' fill='currentColor'/></g></svg></div>"
    );
    // One that has a picture of the book in it among other things, twice, and one that is not in the book.
    let with = format!(
        "{DRAWING} width='100' height='100' style='display: block'><rect width='1' height='1'/>
        <image xlink:href='r.png' width='30' height='40'/><image href='r.png' x='50' width='30' height='40'/></svg>"
    );
    let gone = format!(
        "{DRAWING} width='50' height='50'><rect width='9' height='9'/><image href='http://x.example/r.png' width='9' height='9'/></svg>"
    );
    let data = made(&[&square, &with, &gone], (30, 40));
    let reader = Reader::open(&data).unwrap();
    let seen = shown(&reader, 0, 0);
    assert_eq!(count(&seen, RED), 40 * 40);
    assert!(!seen.features.has_lost_pictures);
    let whole = Viewport { x: 0, y: 0, width: PAGE.0 * 2, height: PAGE.1 * 2 };
    // Twice as large it is drawn anew, and its edges are as sharp.
    assert_eq!(count(&reader.render((0, 0), DPI * 2.0, whole).unwrap(), RED), 80 * 80);
    // (The first pixel is under the other square.)
    assert_eq!(count(&shown(&reader, 1, 0), RED), 2 * 30 * 40);
    assert!(shown(&reader, 2, 0).features.has_lost_pictures);
}

#[test]
fn letters_in_drawings_are_of_the_books_fonts() {
    let words = |more: &str| {
        let text = format!("<text x='10' y='50' font-size='40' {more}>mmm</text>");
        format!("{DRAWING} width='300' height='100' style='display: block'>{text}</svg>")
    };
    let data = made(
        &[&words(""), &words("font-family='monospace'"), &words("font-family='gone'")],
        (1, 1),
    );
    let reader = Reader::open(&data).unwrap();
    // How far to the right there is anything.
    let reach = |chapter| {
        let seen = shown(&reader, chapter, 0);
        assert!(!seen.features.has_lost_pictures);
        let dark = |(_, pixel): &(usize, &[u8; 3])| pixel[0] < 128;
        let pixels = seen.pixmap.data().as_chunks::<3>().0;
        pixels.iter().enumerate().filter(dark).map(|(at, _)| at % 576).max().unwrap() - 72
    };
    // An m is 0.778 of its size wide in the one, and 0.6 in the other.
    let (serif, mono, other) = (reach(0), reach(1), reach(2));
    assert!((98..=104).contains(&serif) && (78..=83).contains(&mono), "{serif} {mono}");
    assert_eq!(other, serif);
}

#[test]
fn a_drawing_may_be_a_file_or_a_chapter() {
    let drawing = format!(
        "{DRAWING} width='60' height='90'><rect width='60' height='90' fill='#c80000'/></svg>"
    );
    let chapter = "<html xmlns='http://www.w3.org/1999/xhtml'><head/><body style='margin: 0'><img src='d.svg' style='display: block'/></body></html>";
    let items = item("c", "c.xhtml", "") + &item("d", "d.svg", "");
    let spine = "<spine><itemref idref='c'/><itemref idref='d'/></spine>";
    let meta = "<meta property='rendition:layout'>pre-paginated</meta>";
    let data = book(&vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        (PACKAGE.into(), package(meta, &items, spine).into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
        ("OEBPS/d.svg".into(), drawing.into()),
    ]);
    let reader = Reader::open(&data).unwrap();
    assert_eq!(count(&shown(&reader, 0, 0), RED), 60 * 90);
    assert_eq!(reader.page_size(1), (45.0, 67.5));
    let viewport = Viewport { x: 0, y: 0, width: 60, height: 90 };
    assert_eq!(count(&reader.render((1, 0), DPI, viewport).unwrap(), RED), 60 * 90);
}

#[test]
fn dark_pages_keep_hues_and_pictures() {
    let block = "display: block; width: 20px; height: 20px";
    // A ground in a colour, a picture, and a drawing of a black square in the middle of nothing.
    let body = format!(
        "<div style='{block}; background: #c80000'></div><img style='{block}' src='r.png'/>
        {DRAWING} viewBox='0 0 20 20' style='{block}'><rect x='5' y='5' width='10' height='10'/></svg><p>Words</p>"
    );
    let data = made(&[&body], (20, 20));
    let reader = Reader::open(&data).unwrap();
    let light = shown(&reader, 0, 0);
    reader.darken(true);
    let dark = shown(&reader, 0, 0);
    // White is 26 of 255 bright and black 230; this red, which is 59 bright, becomes 183, by 124 more in each channel.
    let (paper, letters, red) = ([26; 3], [230; 3], [255, 124, 124]);
    assert_eq!(dark.pixmap.data()[..3], paper);
    assert!(count(&dark, letters) > 20);
    assert_eq!((count(&light, RED), count(&dark, RED), count(&dark, red)), (800, 400, 400));
    // The square stays black, and around it is the white that it was drawn for.
    assert_eq!((count(&dark, [0; 3]), count(&dark, [255; 3])), (100, 300));
    reader.darken(false);
    assert!(shown(&reader, 0, 0).pixmap.data() == light.pixmap.data());
}

#[test]
fn a_fixed_page_is_never_dark() {
    let data = fixed("<meta name='viewport' content='width=300, height=400'/>", "<p>a</p>");
    let reader = Reader::open(&data).unwrap();
    reader.darken(true);
    let viewport = Viewport { x: 0, y: 0, width: 300, height: 400 };
    assert_eq!(reader.render((0, 0), DPI, viewport).unwrap().pixmap.data()[..3], [255; 3]);
}

#[test]
fn pictures_may_stand_in_their_addresses() {
    /// `GIF89a`, one pixel of this red; made by hand, and written by `base64`. Blanks may stand in it, and its last `=` may be written otherwise.
    const DOT: &str = "R0lGODlhAQABAIAAAMgAAAAAACwAAAAA AQABAAACAkQBADs%3D";
    let block = "display: block; width: 30px; height: 20px";
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='30' height='20'%3E%3Crect width='30' height='20' fill='%23c80000'/%3E%3C/svg%3E";
    let bodies = [
        format!("<img style='{block}' src='data:image/gif;base64,{DOT}'/>"),
        format!("<div style='{block}; background: url(\"data:;BASE64,{DOT}\")'/>"),
        format!("<img style='{block}' src=\"{svg}\"/>"),
        format!("<img style='{block}' src='data:image/gif;base64,R0lG?'/>"),
        format!("<img style='{block}' src='data:text/plain,GIF'/>"),
    ];
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let data = made(&bodies, (1, 1));
    let reader = Reader::open(&data).unwrap();
    for chapter in 0..3 {
        let seen = shown(&reader, chapter, 0);
        assert_eq!(count(&seen, RED), 600, "{chapter}");
        assert!(!seen.features.has_lost_pictures, "{chapter}");
    }
    for chapter in 3..5 {
        let seen = shown(&reader, chapter, 0);
        assert_eq!(count(&seen, RED), 0, "{chapter}");
    }
}

/// Links as books write them: with what is no ASCII written in numbers, and with blanks around.
#[test]
fn links_find_places_by_names_as_addresses_write_them() {
    let chapter = "<p><a href='#caf%C3%A9'>one</a></p><p><a href=' c1.xhtml#caf\u{e9} '>two</a></p><p style='page-break-before: always'>x</p><p id='caf\u{e9}'>there</p>";
    let data = made(&[chapter, chapter], (1, 1));
    let reader = Reader::open(&data).unwrap();
    for (link, chapter) in [(0, 0), (1, 1)] {
        let found = reader.target(0, link).unwrap();
        assert!(
            matches!(found, Target::Place { chapter: c, page: 1, .. } if c == chapter),
            "{link}: {found:?}"
        );
    }
}
