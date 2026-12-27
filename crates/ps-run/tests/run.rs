//! The runner as a program, driven by the viewer's own supervision; and what it reads out of files before it runs them.

use mainsheet_ipc::run::{Allowance, Answer, ERRORS, End};
use mainsheet_ps_lang::error::Error;
use mainsheet_ps_page::Turn;
use mainsheet_ps_run::{Run, comments, program};
use mainsheet_viewer::is_postscript;

/// The files that are PostScript and those that are not, with what the program in each is: the viewer, which sees only
/// the beginning, and the runner have to judge them alike.
#[test]
fn a_file_is_judged_alike_everywhere() {
    let far = [&b"\x1b%-12345X@PJL COMMENT "[..], &[b'x'; 1024], b"\n%!PS\n"].concat();
    let dos = |start: u32, length: u32, rest: &[u8]| {
        let mut file = b"\xc5\xd0\xd3\xc6".to_vec();
        file.extend(start.to_le_bytes());
        file.extend(length.to_le_bytes());
        file.extend([0; 18]);
        file.extend_from_slice(rest);
        file
    };
    let cases: Vec<(Vec<u8>, Option<&[u8]>)> = vec![
        (b"%!PS\n1 2".to_vec(), Some(b"%!PS\n1 2")),
        (b"%!".to_vec(), Some(b"%!")),
        (b"\x04%!PS 1\n\x04".to_vec(), Some(b"%!PS 1")),
        (b"\x1b%-12345X@PJL SET X=1\r\n@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS 1\n\x04\x1b%-12345X\r\n".to_vec(),
         Some(b"%!PS 1")),
        (b"\x1b%-12345X%!PS 1".to_vec(), Some(b"%!PS 1")),
        (b"".to_vec(), None),
        (b"%".to_vec(), None),
        (b" %!PS".to_vec(), None),
        (b"%PDF-1.4".to_vec(), None),
        (b"\x04\x04%!PS".to_vec(), None),
        (b"\x1b%-12345X@PJL no end of the line".to_vec(), None),
        (far, None),
    ];
    for (file, expected) in &cases {
        assert_eq!(program(file), *expected, "{:?}", String::from_utf8_lossy(file));
        assert_eq!(is_postscript(file), expected.is_some(), "{:?}", String::from_utf8_lossy(file));
    }
    // The DOS header's numbers may lie, which only the runner finds out.
    let good = dos(30, 6, b"%!PS 1preview");
    assert_eq!(program(&good), Some(&b"%!PS 1"[..]));
    // One that promises more than there is does with that.
    assert_eq!(program(&dos(30, 60, b"%!PS 1")), Some(&b"%!PS 1"[..]));
    for bad in [dos(u32::MAX, 6, b"%!PS 1"), dos(31, 5, b"%!PS 1"), dos(30, 1, b"%!PS")] {
        assert_eq!(program(&bad), None);
        assert!(is_postscript(&bad));
    }
    assert_eq!(program(b"\xc5\xd0\xd3\xc6"), None);
}

#[test]
fn comments_say_how_large_a_page_is() {
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n";
    let plain = "%!PS-Adobe-3.0\n";
    let letter = [0.0, 0.0, 612.0, 792.0];
    let a4 = [0.0, 0.0, 595.0, 842.0];
    for (header, area, turn, is_fixed) in [
        (
            format!("{eps}%%BoundingBox: 10 20 110 220\n"),
            [10.0, 20.0, 110.0, 220.0],
            Turn::None,
            true,
        ),
        (
            format!(
                "{eps}%%BoundingBox: -40 -40 40 40 \r%%HiResBoundingBox: -39.5 -39.5 39.5 39.5\r"
            ),
            [-39.5, -39.5, 39.5, 39.5],
            Turn::None,
            true,
        ),
        // One that says something else is not believed.
        (
            format!("{eps}%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 9 9\n"),
            [0.0, 0.0, 100.0, 100.0],
            Turn::None,
            true,
        ),
        (
            format!(
                "{eps}%%BoundingBox: (atend)\n%%EndComments\n1 2\n%%Trailer\n%%BoundingBox: 1 2 30 40\n%%EOF"
            ),
            [1.0, 2.0, 30.0, 40.0],
            Turn::None,
            true,
        ),
        // Of a document within the document nothing is taken.
        (
            format!(
                "{eps}%%BoundingBox: (atend)\n%%Trailer\n%%BoundingBox: 7 7 9 9\n%%Trailer\n%%BoundingBox: 1 2 30 40\n"
            ),
            [1.0, 2.0, 30.0, 40.0],
            Turn::None,
            true,
        ),
        (format!("{eps}%%EndComments\n%%BoundingBox: 1 2 30 40\n"), letter, Turn::None, false),
        (format!("{eps}%%BoundingBox: 0 0 0 0\n"), letter, Turn::None, false),
        (format!("{eps}%%BoundingBox: 0 0 nan inf\n"), letter, Turn::None, false),
        (format!("{eps}%%BoundingBox: 0 0 1e30 1e30\n"), letter, Turn::None, false),
        (format!("{eps}%%BoundingBox: 50 50 10 10\n"), letter, Turn::None, false),
        (plain.to_owned(), letter, Turn::None, false),
        (format!("{plain}%%BoundingBox: 100 100 300 400\n"), letter, Turn::None, false),
        (
            format!("{plain}%%BoundingBox: 0 0 596 842\n"),
            [0.0, 0.0, 596.0, 842.0],
            Turn::None,
            false,
        ),
        (format!("{plain}%%DocumentMedia: A4 595 842 0 white ()\n"), a4, Turn::None, false),
        (
            format!("{plain}%%DocumentPaperSizes: a4\n%%Orientation: Landscape\n"),
            a4,
            Turn::Quarter,
            false,
        ),
        (
            format!("{plain}%%DocumentMedia: x 842 595\n%%Orientation: Landscape\n"),
            [0.0, 0.0, 842.0, 595.0],
            Turn::None,
            false,
        ),
        (format!("{plain}%%PaperSize: nosuch\n"), letter, Turn::None, false),
    ] {
        let setup = comments::read(header.as_bytes());
        assert_eq!(
            (setup.sheet.area, setup.sheet.turn, setup.is_fixed),
            (area, turn, is_fixed),
            "{header}"
        );
    }
}

/// The viewer is told of errors by number, and knows their names by a list of its own.
#[test]
fn errors_have_the_same_names_on_both_sides() {
    let names: Vec<&str> = Error::ALL.iter().map(|e| e.name()).collect();
    assert_eq!(names, ERRORS);
    for (place, error) in Error::ALL.iter().enumerate() {
        assert_eq!(usize::try_from(error.number()).unwrap(), place + 1);
    }
}

/// The answers of a run until its end, but for those that say there is none yet.
fn answers(file: &[u8], room: usize) -> Vec<Answer> {
    let mut shared = vec![0; room];
    let mut run = Run::new(file, &mut shared, Allowance::Brief);
    let mut all = vec![run.size()];
    while !matches!(all.last(), Some(Answer::End(_))) {
        let answer = run.on();
        if answer != Answer::NotYet {
            all.push(answer);
        }
    }
    all
}

#[test]
fn a_document_is_run_to_its_end() {
    /// A page of these programs takes far less.
    const ROOM: usize = 1 << 16;
    let size = Answer::Size { width_milli: 612_000, height_milli: 792_000 };
    let is_page = |a: &Answer| matches!(a, Answer::Page { length } if *length > 300);
    let two = answers(b"%!\nshowpage 0 0 9 9 rectfill showpage", ROOM);
    assert_eq!(two[0], size);
    assert!(two.len() == 4 && is_page(&two[1]) && is_page(&two[2]));
    assert_eq!(two[3], Answer::End(End::Finished));
    let wrong = answers(b"%!\n0 0 9 9 rectfill nosuch", ROOM);
    assert!(is_page(&wrong[1]));
    let Answer::End(why) = wrong[2] else { panic!("{wrong:?}") };
    assert_eq!(why.to_string(), "the program stopped at an error: undefined");
    assert_eq!(answers(b"%PDF-1.4", ROOM)[1..], [Answer::End(End::NotThisFormat)]);
    let full = answers(b"%!\n{0 0 9 9 rectfill} loop", 1 << 20);
    assert!(is_page(&full[1]));
    assert_eq!(full[2..], [Answer::End(End::PageFull)]);
}
