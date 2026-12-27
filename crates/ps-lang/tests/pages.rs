//! What comes out as pages: how many, how large, and what is on them, as our own renderer draws them.

use std::cell::RefCell;
use std::rc::Rc;

use mainsheet_pdf_interp::{Options, render_page};
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress, Setup};
use mainsheet_ps_page::{Paper, Sheet, Turn};
use mainsheet_raster::{Pixmap, Rgb};

/// Paper that can be looked at while the machine has it.
#[derive(Debug, Clone)]
struct Shared(Rc<RefCell<Vec<u8>>>, usize);

impl Paper for Shared {
    fn put(&mut self, bytes: &[u8]) -> bool {
        let fits = self.0.borrow().len() + bytes.len() <= self.1;
        if fits {
            self.0.borrow_mut().extend_from_slice(bytes);
        }
        fits
    }
    fn room(&self) -> u64 {
        u64::try_from(self.1 - self.0.borrow().len()).unwrap_or(0)
    }
    fn cut(&mut self, length: u64) {
        self.0.borrow_mut().truncate(usize::try_from(length).unwrap_or(0));
    }
}

#[expect(clippy::unwrap_used, reason = "a page that cannot be read fails the test")]
fn draw(bytes: &[u8]) -> Pixmap {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    let options = Options { dpi: 72.0, ..Options::default() };
    let rendered = render_page(&doc, pages.first().unwrap(), &options).unwrap();
    assert!(rendered.features.is_empty(), "{:?}", rendered.features);
    rendered.pixmap
}

/// A page of 100 by 100 points: that many pixels.
fn small() -> Setup {
    Setup { sheet: Sheet { area: [0.0, 0.0, 100.0, 100.0], turn: Turn::None }, is_fixed: false }
}

/// The pages of `program`, and how it ended.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn pages_of(program: &str, setup: Setup, room: usize) -> (Vec<Pixmap>, End) {
    let paper = Shared(Rc::default(), room);
    let seen = paper.clone();
    let mut machine =
        Machine::on_paper(program.as_bytes(), DOCUMENT_WORK, setup, Box::new(paper)).unwrap();
    let mut pages = Vec::new();
    loop {
        // Small slices: a page may come at the end of any.
        match machine.run(1 << 12) {
            Progress::NotYet => {}
            Progress::Page(page) => {
                let bytes = seen.0.borrow();
                assert_eq!(u64::try_from(bytes.len()).unwrap(), page.length);
                let pixmap = draw(&bytes);
                let [left, bottom, right, top] = page.sheet.area;
                assert_eq!(f64::from(pixmap.width()), right - left);
                assert_eq!(f64::from(pixmap.height()), top - bottom);
                pages.push(pixmap);
            }
            Progress::End(end) => return (pages, end),
        }
    }
}

/// Room for far more than any page here takes.
const PLENTY: usize = 64 << 20;

/// Which of the squares of 20 points are black, by column and row from the lower left.
fn dark(page: &Pixmap) -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    for x in 0..page.width() / 20 {
        for y in 0..page.height() / 20 {
            if page.pixel(x * 20 + 10, page.height() - 1 - (y * 20 + 10)) == Some(Rgb::BLACK) {
                all.push((x, y));
            }
        }
    }
    all
}

/// `X Y s` paints a square of [`dark`].
const SQUARE: &str = "/s {20 mul exch 20 mul exch 20 20 rectfill} def ";

fn squares(program: &str) -> Vec<Vec<(u32, u32)>> {
    let (pages, end) = pages_of(&format!("{SQUARE}{program}"), small(), PLENTY);
    assert_eq!(end, End::Finished, "{program}");
    pages.iter().map(dark).collect()
}

#[test]
fn pages_are_made_where_the_program_says() {
    let none: Vec<(u32, u32)> = Vec::new();
    for (program, pages) in [
        ("", vec![]),
        ("showpage", vec![none.clone()]),
        ("0 0 s showpage 1 1 s showpage", vec![vec![(0, 0)], vec![(1, 1)]]),
        // Many EPS files have no `showpage`.
        ("0 0 s", vec![vec![(0, 0)]]),
        ("0 0 s showpage 1 0 s", vec![vec![(0, 0)], vec![(1, 0)]]),
        ("0 0 s showpage 1 0 s erasepage", vec![vec![(0, 0)]]),
        (
            "0 0 s copypage 1 0 s copypage 2 0 s showpage",
            vec![vec![(0, 0)], vec![(0, 0), (1, 0)], vec![(0, 0), (1, 0), (2, 0)]],
        ),
        // A page takes nothing along from the one before.
        ("0 0 20 20 rectclip 0 0 s showpage 3 3 s showpage", vec![vec![(0, 0)], vec![(3, 3)]]),
        // Procedures at the beginning and end of each; what they paint makes no page by itself.
        (
            "<< /BeginPage {pop 4 4 s} >> setpagedevice 0 0 s showpage 1 0 s showpage",
            vec![vec![(0, 0), (4, 4)], vec![(1, 0), (4, 4)]],
        ),
        ("<< /EndPage {pop pop 3 0 s true} >> setpagedevice showpage", vec![vec![(3, 0)]]),
        (
            "<< /EndPage {pop 1 eq} >> setpagedevice 0 0 s showpage 1 0 s showpage 2 0 s showpage",
            vec![],
        ),
        ("nulldevice 0 0 s showpage", vec![]),
        ("gsave nulldevice 0 0 s grestore 1 1 s showpage", vec![vec![(1, 1)]]),
        ("0 0 s showpage quit 1 1 s showpage", vec![vec![(0, 0)]]),
    ] {
        assert_eq!(squares(program), pages, "{program}");
    }
}

#[test]
fn a_page_shows_what_was_painted() {
    for (program, dark) in [
        ("0 0 s 1 setgray 0 0 s 0 setgray 2 2 s", vec![(2, 2)]),
        ("gsave 40 40 translate 0 0 s grestore 0 0 s", vec![(0, 0), (2, 2)]),
        (
            "gsave 20 20 60 60 rectclip 0 0 100 40 rectfill grestore 4 4 s",
            vec![(1, 1), (2, 1), (3, 1), (4, 4)],
        ),
        // Back to a wider clip, and to one that was never there.
        ("save 0 0 20 20 rectclip 1 1 s restore 1 1 s", vec![(1, 1)]),
        ("0 0 20 20 rectclip gsave initclip 1 1 s grestore 2 2 s", vec![(1, 1)]),
        (
            "20 setlinewidth 0 50 moveto 100 50 lineto stroke",
            vec![(0, 2), (1, 2), (2, 2), (3, 2), (4, 2)],
        ),
        // The pen is as the matrix says when the line is drawn, and the line where it was put.
        (
            "5 50 moveto 95 50 lineto 1 20 scale 1 setlinewidth stroke",
            vec![(0, 2), (1, 2), (2, 2), (3, 2), (4, 2)],
        ),
        (
            "20 setlinewidth 10 10 moveto 50 10 lineto strokepath clip newpath 0 0 100 100 rectfill",
            vec![(0, 0), (1, 0)],
        ),
        ("0 0 40 40 rectclip 20 20 60 60 rectclip clippath fill", vec![(1, 1)]),
        ("<< /Install {0.5 setgray} >> setpagedevice 0 0 s", vec![]),
        // A font of squares, drawn once and shown three times: twice in a row, and larger, in the colour of the text.
        (
            "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def /c 1 array dup 0 0 put def \
             /BuildChar {pop begin c 0 get 0 ne {stop} if c 0 1 put 1 0 0 0 1 1 setcachedevice 0.5 setgray 0 0 1 1 rectfill end} \
             def end definefont pop /f 20 selectfont 0 0 moveto (aa) show 60 60 moveto /f 40 selectfont (a) show",
            vec![(0, 0), (1, 0), (3, 3), (3, 4), (4, 3), (4, 4)],
        ),
        // With `setcharwidth` it is drawn anew each time, in colours of its own.
        (
            "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
             /BuildChar {exch pop 1 0 setcharwidth 97 sub setgray 0 0 1 1 rectfill} def end definefont pop \
             /f 20 selectfont 0.5 setgray 0 0 moveto (aba) show",
            vec![(0, 0), (2, 0)],
        ),
        // One whose procedure fails halfway leaves the page and the state as they were.
        (
            "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
             /BuildChar {pop pop 1 0 0 0 1 1 setcachedevice 0 0 9 9 rectfill gsave 5 5 scale nosuch} def end \
             definefont pop /f 20 selectfont 0 0 moveto {(a) show} stopped pop 2 2 s",
            vec![(2, 2)],
        ),
        // A pattern of tiles, in colours of its own, and in the current one; it lies where it was made.
        (
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 \
             /PaintProc {pop 0 0 20 20 rectfill 0.5 setgray 20 20 20 20 rectfill} >> matrix makepattern setpattern \
             50 50 translate -50 -50 100 100 rectfill",
            vec![(0, 0), (0, 2), (0, 4), (2, 0), (2, 2), (2, 4), (4, 0), (4, 2), (4, 4)],
        ),
        (
            "/p << /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 2 /YStep 2 /PaintProc \
             {pop 0 0 1 1 rectfill} >> [20 0 0 20 20 0] makepattern def [/Pattern /DeviceGray] setcolorspace \
             0.5 p setcolor 0 0 100 40 rectfill 0 p setcolor 0 40 100 60 rectfill",
            vec![(1, 2), (1, 4), (3, 2), (3, 4)],
        ),
        // Everything the other way round: a colour, inks, and images of each kind.
        (
            "{1 exch sub} settransfer 1 setgray 0 0 s 0 setgray 1 0 s 0 0 0 0 setcmykcolor 2 0 s 1 1 1 setrgbcolor 3 0 s \
          gsave {} settransfer 4 0 s 0 setgray 4 1 s grestore 0 setgray 4 2 s",
            vec![(0, 0), (2, 0), (3, 0), (4, 1)],
        ),
        (
            "{1 exch sub} settransfer gsave 100 20 scale 5 1 8 [5 0 0 1 0 0] <ff00ff0000> image grestore \
          0 20 translate gsave 100 20 scale 5 1 1 [5 0 0 1 0 0] <a0> image grestore \
          0 20 translate 100 20 scale 5 1 8 [5 0 0 1 0 0] <ffffff000000ffffff000000000000> false 3 colorimage",
            vec![(0, 0), (0, 1), (0, 2), (2, 0), (2, 1), (2, 2)],
        ),
        // Letters as a clip.
        ("/ZapfDingbats 150 selectfont -10 5 moveto (n) false charpath clip 2 2 s", vec![(2, 2)]),
        (
            "0 0 moveto 100 0 lineto 100 100 lineto 0 100 lineto closepath 20 20 moveto 80 20 lineto 80 80 lineto 20 80 \
          lineto closepath 40 40 20 20 rectclip eofill 2 2 s",
            vec![(2, 2)],
        ),
    ] {
        assert_eq!(squares(program), [dark], "{program}");
    }
}

#[test]
fn a_page_shows_images() {
    for (program, dark) in [
        // Images: the first row on top, a mask in the colour there is, whichever bits it paints.
        (
            "gsave 100 100 scale 5 5 8 [5 0 0 -5 0 5] {<00ffffffff ffffffffff ffff00ffff ffffffffff ffffffff00>} image grestore",
            vec![(0, 4), (2, 2), (4, 0)],
        ),
        (
            "gsave 100 100 scale 5 5 true [5 0 0 -5 0 5] {<8000200008>} imagemask grestore",
            vec![(0, 4), (2, 2), (4, 0)],
        ),
        (
            "gsave 100 100 scale 5 5 false [5 0 0 -5 0 5] {<7ff8d8f8f0>} imagemask grestore",
            vec![(0, 4), (2, 2), (4, 0)],
        ),
        // The other way up, and in a part of the page.
        ("40 40 translate 40 40 scale 2 2 8 [2 0 0 2 0 0] <00ffff00> image", vec![(2, 2), (3, 3)]),
        // Of three sources, a component each; of tables; and of twelve bits.
        (
            "100 100 scale 5 1 8 [5 0 0 -1 0 1] {<0000ff0000>} {<00ff000000>} {<000000ff00>} true 3 colorimage",
            vec![(0, 0), (0, 1), (0, 2), (0, 3), (0, 4), (4, 0), (4, 1), (4, 2), (4, 3), (4, 4)],
        ),
        (
            "[/Indexed /DeviceRGB 1 <ffffff000000>] setcolorspace 100 100 scale << /ImageType 1 /Width 5 /Height 5 \
          /BitsPerComponent 1 /ImageMatrix [5 0 0 -5 0 5] /Decode [0 1] /DataSource <8000200008> >> image",
            vec![(0, 4), (2, 2), (4, 0)],
        ),
        (
            "100 100 scale 5 1 12 [5 0 0 -1 0 1] {<ffffff000fffffff>} image",
            vec![(2, 0), (2, 1), (2, 2), (2, 3), (2, 4)],
        ),
        // Data that ends early: what is not there is not black.
        (
            "gsave 100 100 scale 5 5 8 [5 0 0 -5 0 5] <00> image grestore 4 0 s",
            vec![(0, 4), (4, 0)],
        ),
        // A bitmap as a letter, shown twice; and a procedure that fails in the middle of its data.
        (
            "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def /BuildChar {pop pop \
             1 0 0 0 1 1 setcachedevice 2 2 true [2 0 0 2 0 0] {<8040>} imagemask} def end definefont pop \
             /f 40 selectfont 0 0 moveto (a) show 60 60 moveto (a) show",
            vec![(0, 0), (1, 1), (3, 3), (4, 4)],
        ),
        (
            "{100 100 scale 5 5 8 [5 0 0 -5 0 5] {nosuch} image} stopped pop 0.01 0.01 scale 1 1 s",
            vec![(1, 1)],
        ),
    ] {
        assert_eq!(squares(program), [dark], "{program}");
    }
}

#[test]
fn a_page_shows_coded_images() {
    for (program, dark) in [
        // A JPEG file, left half black: passed on as it came, or read as samples; and the program goes on behind it.
        (
            concat!(
                "gsave 100 100 scale 16 16 8 [16 0 0 -16 0 16] currentfile /ASCIIHexDecode filter /DCTDecode filter image ",
                "ffd8ffe000104a46494600010100000100010000ffdb0043000d090a0b0a080d0b0a0b0e0e0d0f13201513121213271c1e17202e2931302e292d2c333a4a3e333646372c2d405741464c4e525352323e5a615a50604a51524fffc0000b080010001001011100ffc4001500010100000000000000000000000000000807ffc40014100100000000000000000000000000000000ffda0008010100003f009813a3113affd9",
                "> grestore 4 4 s"
            ),
            vec![
                (0, 0),
                (0, 1),
                (0, 2),
                (0, 3),
                (0, 4),
                (1, 0),
                (1, 1),
                (1, 2),
                (1, 3),
                (1, 4),
                (4, 4),
            ],
        ),
        (
            concat!(
                "/d currentfile /ASCIIHexDecode filter /DCTDecode filter def gsave 100 100 scale \
             16 16 8 [16 0 0 -16 0 16] {d 100 string readstring pop} image ",
                "ffd8ffe000104a46494600010100000100010000ffdb0043000d090a0b0a080d0b0a0b0e0e0d0f13201513121213271c1e17202e2931302e292d2c333a4a3e333646372c2d405741464c4e525352323e5a615a50604a51524fffc0000b080010001001011100ffc4001500010100000000000000000000000000000807ffc40014100100000000000000000000000000000000ffda0008010100003f009813a3113affd9",
                "> grestore 4 4 s"
            ),
            vec![
                (0, 0),
                (0, 1),
                (0, 2),
                (0, 3),
                (0, 4),
                (1, 0),
                (1, 1),
                (1, 2),
                (1, 3),
                (1, 4),
                (4, 4),
            ],
        ),
        // A fax of two rows, whose right half is black.
        (
            "gsave 100 100 scale 16 2 1 [16 0 0 -2 0 2] <3317001001> << /K -1 /Columns 16 >> /CCITTFaxDecode filter image grestore",
            vec![
                (2, 0),
                (2, 1),
                (2, 2),
                (2, 3),
                (2, 4),
                (3, 0),
                (3, 1),
                (3, 2),
                (3, 3),
                (3, 4),
                (4, 0),
                (4, 1),
                (4, 2),
                (4, 3),
                (4, 4),
            ],
        ),
    ] {
        assert_eq!(squares(program), [dark], "{program}");
    }
}

#[test]
fn a_page_shows_shadings() {
    // From black to white between the second and the fourth column of squares, and on beyond.
    let axial = "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [30 0 70 0] /Extend [true true] /Function \
                 << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>";
    let column = |x: u32| (0..5).map(move |y| (x, y));
    let left: Vec<(u32, u32)> = column(0).chain(column(1)).collect();
    for (program, dark) in [
        (format!("{axial} shfill"), left.clone()),
        // Under a clip and a matrix; and as a pattern, which stays where it was made.
        (format!("0 0 20 100 rectclip {axial} shfill"), column(0).collect()),
        (format!("<< /PatternType 2 /Shading {axial} >> matrix makepattern setpattern 0 40 100 60 rectfill"),
         vec![(0, 2), (0, 3), (0, 4), (1, 2), (1, 3), (1, 4)]),
        // An ink whose procedure is arithmetic; samples; functions side by side; and a triangle as numbers.
        ("<< /ShadingType 2 /ColorSpace [/Separation /X /DeviceGray {1 exch sub}] /Coords [30 0 70 0] /Extend [true true] \
          /Function << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> shfill".to_owned(), left.clone()),
        ("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] \
          /Bounds [0.4] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1 >> \
          << /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 /DataSource <ffff> >>] >> >> shfill"
            .to_owned(), left.clone()),
        ("<< /ShadingType 4 /ColorSpace /DeviceGray /DataSource [0 0 0 0 0 200 0 0 0 0 200 0] >> 0.2 0.2 scale shfill"
            .to_owned(), vec![(0, 0)]),
    ] {
        assert_eq!(squares(&program), [dark], "{program}");
    }
}

/// A program sets the size of its pages, but not where the document has said it, as an EPS file does.
#[test]
fn the_size_is_the_programs_or_the_documents() {
    let program = "<< /PageSize [60 40] >> setpagedevice 0 0 9 9 rectfill showpage \
                   << /PageSize [40 60] >> setpagedevice showpage";
    let size = |p: &Pixmap| (p.width(), p.height());
    let (pages, _) = pages_of(program, small(), PLENTY);
    assert_eq!(pages.iter().map(size).collect::<Vec<_>>(), [(60, 40), (40, 60)]);
    let sheet = Sheet { area: [-20.0, 40.0, 80.0, 120.0], turn: Turn::None };
    let (pages, _) = pages_of(program, Setup { sheet, is_fixed: true }, PLENTY);
    assert_eq!(pages.iter().map(size).collect::<Vec<_>>(), [(100, 80), (100, 80)]);
    // The box of an EPS file lies anywhere: what is drawn there is seen.
    let (pages, _) = pages_of("-20 40 20 20 rectfill", Setup { sheet, is_fixed: true }, PLENTY);
    assert_eq!(dark(&pages[0]), [(0, 0)]);
}

/// What a program had drawn when it was stopped is shown.
#[test]
fn a_program_that_is_stopped_leaves_its_page() {
    let black = |p: &Pixmap| dark(p) == [(0, 0)];
    for (rest, why) in [
        ("1 0 div", End::Error(mainsheet_ps_lang::error::Error::UndefinedResult)),
        ("{} loop", End::PageWork),
        ("{99 99 1 1 rectfill} loop", End::PageFull),
    ] {
        let (pages, end) = pages_of(&format!("{SQUARE}0 0 s {rest}"), small(), 1 << 20);
        assert_eq!(end, why, "{rest}");
        assert!(pages.len() == 1 && black(&pages[0]), "{rest}");
    }
}

/// Every copy of a page lists the parts of all before it once more, and that is paid for: else copying for ever would take
/// minutes of an allowance of seconds.
#[test]
fn copies_cost_more_the_more_there_are() {
    /// Bytes that are written to list one part: a line in the table of the file, and its name in the page.
    const LISTED: u64 = 28;
    let work = |copies: u64| {
        let program = format!("{copies} {{copypage}} repeat");
        let mut machine = Machine::new(program.as_bytes(), DOCUMENT_WORK).unwrap();
        while !matches!(machine.run(1 << 24), Progress::End(_)) {}
        machine.work()
    };
    let (some, more) = (work(1000), work(2000));
    let listed = (1000..2000).sum::<u64>() * LISTED;
    assert!(more - some > listed, "{} for {listed} bytes", more - some);
}

/// A page that its comments call landscape is turned so that its text can be read, whichever way it runs.
#[test]
fn a_lying_page_is_turned_by_its_text() {
    let sheet = Sheet { area: [0.0, 0.0, 100.0, 200.0], turn: Turn::Quarter };
    for (program, turn) in [
        ("0 0 9 9 rectfill", Turn::Quarter),
        ("/Courier 9 selectfont 90 rotate 9 -50 moveto (up) show", Turn::Quarter),
        (
            "/Courier 9 selectfont -90 rotate -90 50 moveto (down) show 9 9 moveto",
            Turn::ThreeQuarters,
        ),
        ("/Courier 9 selectfont 9 9 moveto (level) show 90 rotate (up) show", Turn::None),
    ] {
        let paper = Shared(Rc::default(), PLENTY);
        let setup = Setup { sheet, is_fixed: false };
        let mut machine =
            Machine::on_paper(program.as_bytes(), DOCUMENT_WORK, setup, Box::new(paper)).unwrap();
        let Progress::Page(page) = machine.run(1 << 24) else { panic!("{program}: no page") };
        assert_eq!(page.sheet.turn, turn, "{program}");
    }
}
