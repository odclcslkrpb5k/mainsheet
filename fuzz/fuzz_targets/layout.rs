//! Chapters laid out: the input is a style sheet and behind a zero byte a chapter; or, if it begins with a byte over 127, a chapter
//! is put together from it, a byte or two for each element, with styles that act on each other. It is laid out and cut into
//! pages. Never a panic, and never more work than allowed; the same twice; and each line is on one page and no other.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_css::{Base, Meter, Px, Rules};
use mainsheet_epub_page::{
    Boxes, Cuts, Flow, FontFiles, Fragment, KeptFonts, Look, Page, Painter, Picture, Pictures,
    Room, Styled,
};
use mainsheet_epub_syntax::{Book, MAX_CHAPTER, Tree};
use mainsheet_raster::{Budget, Pixmap, Rgb, Samples};

/// The work allowed for all of it.
const ALLOWED: u64 = 1 << 28;
/// A small page, so that there are many.
const PAGE: (Px, Px) = (Px::from_whole(200), Px::from_whole(150));

/// Where the package is, and a package of a chapter and a style sheet.
const CONTAINER: &str = "<container xmlns='urn:oasis:names:tc:opendocument:xmlns:container'><rootfiles>\
    <rootfile full-path='p' media-type='application/oebps-package+xml'/></rootfiles></container>";
/// That package.
const PACKAGE: &str = "<package xmlns='http://www.idpf.org/2007/opf'><manifest>\
    <item id='c' href='c' media-type='application/xhtml+xml'/><item id='s' href='s' media-type='text/css'/>\
    </manifest><spine><itemref idref='c'/></spine></package>";

/// The elements that a chapter is put together from, and what may be said of each.
const NAMES: [&str; 16] = [
    "div", "p", "span", "b", "table", "tr", "td", "img", "br", "li", "h1", "pre", "caption",
    "thead", "div", "span",
];
const STYLES: [&str; 37] = [
    "",
    "float:left",
    "float:right;width:40px",
    "clear:both",
    "display:inline-block",
    "display:table-cell",
    "width:30%",
    "width:70px;height:40px",
    "margin:1em -5px;border:9px dashed",
    "margin:20px 0 -30px",
    "padding:3%;border:3px double;text-decoration:underline",
    "position:absolute;top:3px",
    "position:relative;left:9px",
    "white-space:nowrap",
    "white-space:pre-wrap",
    "text-align:justify;text-indent:-2em",
    "direction:rtl",
    "vertical-align:top",
    "vertical-align:super;font-size:70%",
    "line-height:3px",
    "line-height:400px",
    "font-size:200px",
    "font-size:0",
    "page-break-before:always",
    "page-break-inside:avoid",
    "page-break-after:avoid;orphans:9",
    "border-collapse:collapse;width:100%;background:url(a) 50% 3px/20px",
    "table-layout:fixed;width:90px",
    "min-width:500px",
    "max-width:1px",
    "overflow:hidden;height:5px",
    "display:flex",
    "width:600px",
    "margin-left:400px",
    "position:absolute;left:10px;right:20px;top:3px;bottom:9px",
    "position:absolute;left:50%;margin-left:-300px;width:600px",
    "letter-spacing:-3px;font-variant:small-caps",
];

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |c, &b| {
        (0..8)
            .fold(c ^ u32::from(b), |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 })
    })
}

/// A zip file with nothing packed.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut directory) = (vec![], vec![]);
    for (name, data) in files {
        let at = (out.len() as u32).to_le_bytes();
        let len = (data.len() as u32).to_le_bytes();
        let mut fields = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fields.extend(crc32(data).to_le_bytes());
        fields.extend([len, len].concat());
        fields.extend([name.len() as u8, 0, 0, 0]);
        out.extend([b"PK\x03\x04", &fields[..], name.as_bytes(), data].concat());
        directory
            .extend([b"PK\x01\x02\x14\0", &fields[..], &[0; 10], &at, name.as_bytes()].concat());
    }
    let start = (out.len() as u32).to_le_bytes();
    let count = [files.len() as u8, 0];
    let size = (directory.len() as u32).to_le_bytes();
    out.extend(directory);
    out.extend([b"PK\x05\x06\0\0\0\0", &count[..], &count, &size, &start, &[0, 0]].concat());
    out
}

/// A chapter from bytes: each begins an element, ends some, or stands for words.
fn made(data: &[u8]) -> String {
    let (mut out, mut open) = (String::new(), Vec::new());
    let mut bytes = data.iter();
    while let Some(&byte) = bytes.next() {
        match byte >> 6 {
            0 => {
                for _ in 0..=byte & 3 {
                    out.extend(open.pop().map(|name| format!("</{name}>")));
                }
            }
            1 => {
                out += [
                    "word ",
                    "a much longer row of words ",
                    "x",
                    "\u{5D0}\u{5D1} 12 ",
                    "\u{66F8}\u{7C4D}",
                    "\n",
                    "\u{AD}y",
                    "&#9;",
                ][usize::from(byte & 7)]
            }
            _ => {
                let name = NAMES[usize::from(byte & 15)];
                let style = STYLES[usize::from(bytes.next().unwrap_or(&0) & 31)];
                let more = ["", "colspan='3'", "rowspan='2'", "colspan='900' rowspan='0'"]
                    [usize::from(byte >> 4 & 3)];
                let is_empty = matches!(name, "img" | "br");
                out += &format!(
                    "<{name} src='x' {more} style='{style}'{}>",
                    if is_empty { "/" } else { "" }
                );
                if !is_empty {
                    open.push(name);
                }
            }
        }
    }
    out.extend(open.iter().rev().map(|name| format!("</{name}>")));
    out
}

/// The top and bottom of every line, from the top of the chapter. `by` is how much smaller they are painted.
fn lines(flow: &Flow, part: &Fragment, y: i64, by: f64, out: &mut Vec<(i64, i64)>) {
    // (What a box hides is on no page.)
    if !part.hidden.is_empty() {
        return;
    }
    let by = by * part.smaller.unwrap_or(1.0);
    let down = |own: i64| y + (own as f64 * by).round() as i64;
    for line in &part.lines {
        assert!(line.stretches.end <= part.stretches.len());
        out.push((down(line.top), down(line.top + i64::from(line.height.parts()))));
    }
    for (_, top, id) in &part.inner {
        lines(flow, flow.get(*id).unwrap(), down(*top), by, out);
    }
}

/// One picture for all.
struct One(mainsheet_raster::Picture);

impl One {
    fn new() -> Self {
        Self(mainsheet_raster::Picture::new(2, 1, Samples::Grey, vec![9, 99]).unwrap())
    }
}

impl Pictures for One {
    fn size(&mut self, _picture: &Picture) -> Option<(u32, u32)> {
        Some(self.0.size())
    }

    fn get(
        &mut self,
        _picture: &Picture,
        _wanted: (u32, u32),
    ) -> Option<&mut mainsheet_raster::Picture> {
        Some(&mut self.0)
    }
}

thread_local! {
    static OWN: Rules = Rules::new(&mut Meter::new(ALLOWED)).unwrap();
}

fuzz_target!(|data: &[u8]| {
    let (sheet, body) = match data.first() {
        Some(128..) => (&b""[..], made(&data[1..])),
        _ => {
            let mut parts = data.splitn(2, |byte| *byte == 0);
            let sheet = parts.next().unwrap_or_default();
            (sheet, String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned())
        }
    };
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head><link rel='stylesheet' href='s'/></head><body>{body}</body></html>"
    );
    let files = [
        ("mimetype", &b"application/epub+zip"[..]),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("p", PACKAGE.as_bytes()),
        ("c", chapter.as_bytes()),
        ("s", sheet),
    ];
    let data = zip(&files);
    let mut meter = Meter::new(ALLOWED);
    let book = Book::open(&data, &mut meter).unwrap();
    let part = book.find("c").unwrap().unwrap();
    let Ok(text) = book.read(part, MAX_CHAPTER, &mut meter) else { return };
    let Ok(tree) = Tree::read(&text, &mut meter) else { return };
    let base = Base { letters: Px::from_whole(16), page: PAGE };
    let styled = OWN.with(|own| Styled::new((&book, part), &tree, (own, base), &mut meter));
    let Ok(styled) = styled else { return };
    let Ok(boxes) = Boxes::new(&tree, &styled, &mut meter) else { return };
    let Ok(files) = FontFiles::read(&book, &styled, &mut KeptFonts::default(), &mut meter) else {
        return;
    };
    let picture = |_: &Picture| Some((Px::from_whole(300), Px::from_whole(90)));
    let room = Room { width: PAGE.0, height: PAGE.1, is_held: true };
    let lay = || {
        let mut meter = Meter::new(ALLOWED);
        let flow = Flow::new((&boxes, &styled), &files, &picture, room, &mut meter).ok()?;
        let cuts = Cuts::new(
            &flow,
            (&boxes, &styled),
            (PAGE.1, (mainsheet_css::Px::new(0.0), PAGE.0)),
            &mut meter,
        )
        .ok()?;
        let (pages, is_all) = cuts.pages(&mut meter).ok()?;
        Some((flow, pages, is_all, meter.used()))
    };
    let Some((flow, pages, is_all, used)) = lay() else { return };
    let again = lay().unwrap();
    assert_eq!((&pages, used), (&again.1, again.3), "not the same twice");
    assert_eq!(flow.root(), again.0.root());
    // (One that is higher than a page is on the one that it begins. Those on pages that are not there are on none.)
    if !is_all && pages.len() >= 10_000 {
        return;
    }
    let mut all = Vec::new();
    lines(&flow, flow.root().unwrap(), 0, 1.0, &mut all);
    for (top, bottom) in all.into_iter().take(500) {
        let on = |page: &&Page| page.shows(top, bottom);
        // (One of no height is seen on none.)
        let count = pages.iter().filter(on).count();
        assert!(
            count == 1 || (count == 0 && top == bottom),
            "{top} {bottom}: {count} of {pages:?}"
        );
    }
    // The first pages painted, small.
    let mut painter = Painter::new(&flow, &boxes, &styled, &files);
    let mut budget = Budget::new(ALLOWED);
    let look = Look { scale: 0.3, left: 2.0, top: 2.0 };
    for page in pages.into_iter().take(3) {
        let mut pixmap = Pixmap::new(64, 50, Rgb([255; 3])).unwrap();
        if painter.page(page, look, &mut pixmap, &mut One::new(), &mut budget).is_err() {
            return;
        }
    }
});
