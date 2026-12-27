//! What comes out as pages: how many, how large, and what is on them, as our own renderer draws them.

mod support;

use std::rc::Rc;

use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress, Setup};
use mainsheet_ps_page::{Sheet, Turn};
use mainsheet_raster::Pixmap;
use support::{PLENTY, SQUARE, Shared, dark, pages_of, small, squares};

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
            "{100 100 scale 5 5 8 [5 0 0 -5 0 5] {nosuch} image} stopped pop 0.01 0.01 scale 1 1 s \
             /ZapfDingbats 25 selectfont 60 60 moveto (n) show",
            vec![(1, 1), (3, 3)],
        ),
    ] {
        assert_eq!(squares(program), [dark], "{program}");
    }
}

/// A JPEG file of 16 by 16 dots, black in its left half, in hexadecimal digits.
macro_rules! jpeg {
    () => {
        "ffd8ffe000104a46494600010100000100010000ffdb0043000d090a0b0a080d0b0a0b0e0e0d0f13201513121213271c1e17202e2931302e292d2c333a4a3e333646372c2d405741464c4e525352323e5a615a50604a51524fffc0000b080010001001011100ffc4001500010100000000000000000000000000000807ffc40014100100000000000000000000000000000000ffda0008010100003f009813a3113affd9"
    };
}

#[test]
fn a_jpeg_file_in_the_program_ends_where_it_says() {
    // As it is, with nothing around it that would end it: the program goes on behind its last mark.
    let digits = jpeg!().as_bytes().as_chunks::<2>().0;
    let of = |d: u8| char::from(d).to_digit(16).and_then(|v| u8::try_from(v).ok()).unwrap_or(0);
    let file: Vec<u8> = digits.iter().map(|[high, low]| of(*high) << 4 | of(*low)).collect();
    for read in ["", " 0 (none) /SubFileDecode filter"] {
        let before = format!(
            "{SQUARE}gsave 100 100 scale 16 16 8 [16 0 0 -16 0 16] currentfile /DCTDecode filter{read} image "
        );
        let program = [before.as_bytes(), &file, b" grestore 4 4 s showpage"].concat();
        let (pages, end) = pages_of(&program, small(), PLENTY);
        assert_eq!(end, End::Finished);
        let dark: Vec<_> = pages.iter().map(dark).collect();
        let left = (0..2).flat_map(|x| (0..5).map(move |y| (x, y)));
        assert_eq!(dark, [left.chain([(4, 4)]).collect::<Vec<_>>()], "{read}");
    }
}

#[test]
fn a_page_shows_coded_images() {
    for (program, dark) in [
        // A JPEG file, left half black: passed on as it came, or read as samples; and the program goes on behind it.
        (
            concat!(
                "gsave 100 100 scale 16 16 8 [16 0 0 -16 0 16] currentfile /ASCIIHexDecode filter /DCTDecode filter image ",
                jpeg!(),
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
                jpeg!(),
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
        let (pages, end) = pages_of(format!("{SQUARE}0 0 s {rest}"), small(), 1 << 20);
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

#[test]
fn a_page_shows_images_with_a_mask() {
    // Two by two places of 40 points, all black: what is masked out stays white.
    let image = |more: &str, data: &str| {
        format!(
            "<< /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] {more} {data} >>"
        )
    };
    let mask = |size: u32, bits: u32, data: &str| {
        format!(
            "<< /ImageType 1 /Width {size} /Height {size} /BitsPerComponent {bits} /Decode [0 1] /ImageMatrix [{size} 0 0 -{size} 0 {size}] {data} >>"
        )
    };
    let both = |kind: u32, data: &str, mask: &str| {
        format!("<< /ImageType 3 /InterleaveType {kind} /DataDict {data} /MaskDict {mask} >>")
    };
    let of = |places: &[(u32, u32)]| -> Vec<(u32, u32)> {
        let mut all: Vec<_> = places
            .iter()
            .flat_map(|(x, y)| {
                [(2 * x, 2 * y), (2 * x, 2 * y + 1), (2 * x + 1, 2 * y), (2 * x + 1, 2 * y + 1)]
            })
            .collect();
        all.sort_unstable();
        all
    };
    // The upper left and the lower right.
    let crossed = of(&[(0, 1), (1, 0)]);
    let black = "/DataSource <00000000>";
    let cases = [
        // By another image: zeros are painted, unless it says otherwise; from strings, or from the program's file.
        (both(3, &image("", black), &mask(2, 1, "/DataSource <40 80>")), "", crossed.clone()),
        (
            both(
                3,
                &image("", black),
                &mask(2, 1, "/DataSource <80 40>").replace("[0 1]", "[1 0]"),
            ),
            "",
            crossed.clone(),
        ),
        (
            both(
                3,
                &image("", "/DataSource {<00>}"),
                &mask(2, 1, "/DataSource currentfile /ASCIIHexDecode filter"),
            ),
            "40 80> ",
            crossed.clone(),
        ),
        // A finer one than the image, and one that comes to an end too soon: what is missing is not painted.
        (both(3, &image("", black), &mask(4, 1, "/DataSource <30 30 c0 c0>")), "", crossed.clone()),
        (both(3, &image("", black), &mask(2, 1, "/DataSource <00>")), "", of(&[(0, 1), (1, 1)])),
        // Among the image's samples: before each of them, and rows before rows, as many or twice as many.
        (
            both(1, &image("", "/DataSource <00 00 ff 00  ff 00 00 00>"), &mask(2, 8, "")),
            "",
            crossed.clone(),
        ),
        (
            both(2, &image("", "/DataSource <40 0000 80 0000>"), &mask(2, 1, "")),
            "",
            crossed.clone(),
        ),
        (
            both(2, &image("", "/DataSource <30 30 0000 c0 c0 0000>"), &mask(4, 1, "")),
            "",
            crossed.clone(),
        ),
    ];
    for (dictionary, data, wanted) in cases {
        let program = format!(
            "gsave 80 80 scale /DeviceGray setcolorspace {dictionary} image {data}\ngrestore 4 4 s showpage"
        );
        let wanted: Vec<_> = wanted.into_iter().chain([(4, 4)]).collect();
        assert_eq!(squares(&program), [wanted], "{dictionary}");
    }
    // By a colour, or by bounds: the ground, which is black, shows through white. In gray, three components, and one ink.
    for (space, data) in [
        ("/DeviceGray", "/DataSource <ff 80 80 ff> /MaskColor [255]"),
        ("/DeviceGray", "/DataSource <fe f8 f0 f9> /MaskColor [249 255]"),
        ("/DeviceRGB", "/DataSource <ffffff ff80ff 80ffff ffffff> /MaskColor [255 255 255]"),
        ("[/Separation /X /DeviceGray {1 exch sub}]", "/DataSource <00 09 09 00> /MaskColor [0]"),
    ] {
        let program = format!(
            "0 0 80 80 rectfill gsave 80 80 scale {space} setcolorspace << /ImageType 4 /Width 2 /Height 2 \
             /BitsPerComponent 8 /ImageMatrix [2 0 0 -2 0 2] {data} >> image grestore showpage"
        );
        assert_eq!(squares(&program), std::slice::from_ref(&crossed), "{space} {data}");
    }
}

#[test]
fn drawings_in_one_another_stay_apart() {
    let glyph = |body: &str| {
        format!(
            "/f 9 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
             /BuildChar {{pop pop 1 0 0 0 1 1 setcachedevice {body}}} def end definefont pop "
        )
    };
    let tile = |body: &str| {
        format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /PaintProc {{pop {body}}} >>"
        )
    };
    let cases = [
        // A glyph that draws an image, shown by the procedure of another image: what the outer one has by then stays.
        (
            glyph("1 1 8 [1 0 0 1 0 0] {<00>} image")
                + "gsave 40 40 scale 2 2 8 [2 0 0 2 0 0] {gsave 0 0 moveto /f 1 selectfont (a) show grestore <0000>} image \
                   grestore 4 4 s showpage",
            vec![vec![(0, 0), (0, 1), (1, 0), (1, 1), (4, 4)]],
        ),
        // The procedure of an image with a mask erases the page; the next image has none, and the second letter
        // before it is not that mask.
        (
            "/s <0000> def << /ImageType 3 /InterleaveType 2 /DataDict << /ImageType 1 /Width 1 /Height 2 \
             /BitsPerComponent 8 /ImageMatrix [1 0 0 2 0 0] /DataSource {erasepage s} >> /MaskDict << /ImageType 1 \
             /Width 1 /Height 2 /BitsPerComponent 1 /ImageMatrix [1 0 0 2 0 0] /Decode [0 1] >> >> {image} stopped clear \
             /ZapfDingbats 25 selectfont -50 0 moveto (o) show 60 60 moveto (n) show \
             gsave 20 20 scale 1 1 8 [1 0 0 1 0 0] {<00>} image grestore showpage"
                .to_owned(),
            vec![vec![(0, 0), (3, 3)]],
        ),
        // A pattern that is made while the cell of another is drawn: each has its own drawing.
        (
            format!(
                "/in {} def /out {} matrix makepattern def out setpattern 0 0 20 20 rectfill showpage \
                 q setpattern 0 0 20 20 rectfill 1 1 s showpage",
                tile(""),
                tile("/q in matrix makepattern def 0 setgray 0 0 20 20 rectfill")
            ),
            vec![vec![(0, 0)], vec![]],
        ),
    ];
    for (program, wanted) in cases {
        assert_eq!(squares(&program), wanted, "{program}");
    }
    // A `save` from before a glyph's own procedure cannot be gone back to within it: its font would be gone.
    let back = "true setglobal /F << /FontType 3 /FontMatrix [1 0 0 1 0 0] /Encoding 256 array /BuildChar {pop pop sv restore} \
                >> definefont false setglobal /sv save def 10 scalefont setfont 0 0 moveto (a) show";
    let (_, end) = pages_of(back, small(), PLENTY);
    assert_eq!(end, End::Error(mainsheet_ps_lang::error::Error::InvalidRestore));
    // What is on the page is shown when the allowance ends within a glyph, too.
    let endless = format!("{SQUARE}1 1 s {}/f 9 selectfont 0 0 moveto (a) show", glyph("{} loop"));
    let (pages, end) = pages_of(&endless, small(), PLENTY);
    assert_eq!(end, End::PageWork);
    assert_eq!(pages.iter().map(dark).collect::<Vec<_>>(), [vec![(1, 1)]]);
}

#[test]
fn a_page_without_room_says_so() {
    // Nearly all of the paper is taken by an image; the drawing of a glyph, or of a pattern's cell, is too much for the rest.
    let fill = "400 400 8 [400 0 0 400 0 0] {400 string} image ";
    let glyph = "/f 9 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
                 /BuildChar {pop pop 1 0 0 0 1 1 setcachedevice 200 200 8 [1 0 0 1 0 0] {200 string} image} def end \
                 definefont pop /f 9 selectfont 0 0 moveto (a) show";
    let tile = "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 \
                /PaintProc {pop 200 200 8 [1 0 0 1 0 0] {200 string} image} >> matrix makepattern setpattern 0 0 9 9 rectfill";
    for last in [glyph, tile] {
        let (pages, end) = pages_of(format!("{fill}{last}"), small(), 180_000);
        assert_eq!((pages.len(), end), (1, End::PageFull), "{last}");
    }
}
