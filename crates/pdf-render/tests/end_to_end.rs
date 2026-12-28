//! The real helper under the viewer's real supervision: spawned, checked to be confined by its
//! own seccomp filter, and asked for every page. What the M2 fixtures and a few hostile pages
//! give, end to end.

use std::time::Duration;

use mainsheet_viewer::{Deadlines, Spec, check, render_png};

fn spec() -> Spec {
    Spec {
        format: "PDF",
        runner: None,
        program: env!("CARGO_BIN_EXE_mainsheet-pdf-render").into(),
        arena_mib: 256,
        deadlines: Deadlines { render: Duration::from_secs(60), ..Deadlines::default() },
    }
}

/// A PDF of `pages` content streams, each on a 200 × 200 page, with `resources` on every page.
fn pdf(pages: &[&str], resources: &str, extra: &[String]) -> Vec<u8> {
    let n = pages.len();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + 2 * i)).collect();
    let mut bodies = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")),
    ];
    for (i, content) in pages.iter().enumerate() {
        bodies.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {} 0 R /Resources {resources} >>",
            4 + 2 * i
        ));
        bodies.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    bodies.extend(extra.iter().cloned());
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            bodies.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn every_raster_fixture_renders_through_the_confined_helper() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raster");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "pdf") {
            continue;
        }
        #[expect(clippy::disallowed_methods, reason = "a test reads the committed fixtures")]
        let bytes = std::fs::read(&path).unwrap();
        let lines = check(spec(), &bytes, 72).unwrap();
        let summary = lines.last().unwrap();
        assert!(
            summary.starts_with("summary: ") && summary.contains(" 0 failed, 0 poisoned"),
            "{}: {lines:?}",
            path.display()
        );
        assert!(!summary.starts_with("summary: 0 ok"), "{}: {lines:?}", path.display());
        seen += 1;
    }
    assert!(seen >= 21, "only {seen} fixtures in {}", dir.display());
}

#[test]
fn several_pages_each_with_what_it_uses() {
    let bytes = pdf(
        &["0 0 10 10 re f", "BT /F1 12 Tf (x) Tj ET", "1 0 0 rg 0 0 200 200 re f"],
        "<< >>",
        &[],
    );
    let lines = check(spec(), &bytes, 72).unwrap();
    assert_eq!(
        lines,
        [
            "open: 3 pages",
            "page 1: ok 200x200",
            "page 2: ok 200x200 [font-substituted]",
            "page 3: ok 200x200",
            "summary: 3 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns",
        ]
    );
}

/// A dictionary of 40,000 strings of 400 letters, which a page looks into; and a picture of four million dots, in hexadecimal
/// digits, for these files are text.
fn strings_and_a_picture(first: usize) -> (String, [String; 2]) {
    let strings = format!("[{}]", format!("({})", "\\141".repeat(400)).repeat(40_000));
    let dots = miniz_oxide::deflate::compress_to_vec_zlib(&vec![200u8; 2500 * 1750], 6);
    let digit = |d: u8| char::from_digit(d.into(), 16).unwrap_or('0');
    let digits: String = dots.iter().flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect();
    let picture = format!(
        "<< /Subtype /Image /Width 2500 /Height 1750 /BitsPerComponent 8 /ColorSpace /DeviceGray \
         /Filter [/ASCIIHexDecode /FlateDecode] /Length {} >>\nstream\n{digits}>\nendstream",
        digits.len() + 1
    );
    let resources =
        format!("<< /Properties << /P {first} 0 R >> /XObject << /I {} 0 R >> >>", first + 1);
    (resources, [strings, picture])
}

#[test]
fn one_page_does_not_spoil_the_next() {
    // Millions of small blocks are given back and never joined: what they leave is too little in one piece for a picture
    // that has room enough by itself. More such pages than a helper may crash.
    let strings = "/OC /P BDC 0 0 9 9 re f EMC";
    let picture = "q 200 0 0 200 0 0 cm /I Do Q";
    let pages = [strings, picture].repeat(5);
    let (resources, extra) = strings_and_a_picture(3 + 2 * pages.len());
    let small = Spec { arena_mib: 32, ..spec() };
    let lines = check(small, &pdf(&pages, &resources, &extra), 72).unwrap();
    for (number, line) in lines[1..=pages.len()].iter().enumerate() {
        assert_eq!(*line, format!("page {}: ok 200x200", number + 1), "{lines:?}");
    }
    // Those that were replaced are not counted among those that crashed.
    assert!(lines[pages.len() + 1].ends_with(" 0 respawns"), "{lines:?}");
}

#[test]
fn hostile_pages_end_in_the_helper_not_the_viewer() {
    // Thirty forms each drawing the next twice (2^30 leaves), and a page of a million segments.
    let forms: Vec<String> = (0..30usize)
        .map(|i| {
            let body = if i == 29 { "0 0 1 1 re f" } else { "/X Do /X Do" };
            format!(
                "<< /Subtype /Form /BBox [0 0 200 200] /Resources << /XObject << /X {} 0 R >> >> /Length {} >>\nstream\n{body}\nendstream",
                8 + i,
                body.len()
            )
        })
        .collect();
    let segments = format!("0 0 m {}f", "1 1 l ".repeat(1 << 20));
    let bytes = pdf(&["/X Do", &segments], "<< /XObject << /X 7 0 R >> >>", &forms);
    let lines = check(spec(), &bytes, 72).unwrap();
    // The form chain stops at the depth limit (16) or the budget, whichever comes first.
    let stopped = |l: &str| l.contains("damaged") || l.contains("exhausted");
    assert!(lines[1].starts_with("page 1: ok 200x200 [") && stopped(&lines[1]), "{lines:?}");
    assert!(lines[2].starts_with("page 2: ok 200x200 [") && stopped(&lines[2]), "{lines:?}");
}

#[test]
fn damaged_and_foreign_files_are_refused_cleanly() {
    let lines = check(spec(), b"%PDF-1.7\nnothing here at all", 72).unwrap();
    assert_eq!(lines, ["open: refused: the file is damaged beyond repair"]);
    let lines = check(spec(), b"PK\x03\x04 a zip, not a pdf", 72).unwrap();
    assert_eq!(lines, ["open: refused: this is not a PDF file"]);
}

#[test]
fn encrypted_files_open_or_say_what_they_need() {
    let shown = |bytes: &[u8]| check(spec(), bytes, 72).unwrap();
    // Both of the newest kind, whose key takes the most work to try.
    let open = shown(include_bytes!("../../../corpus/encrypted/aes-256.pdf"));
    assert_eq!(open[0], "open: 1 pages, encrypted");
    assert!(open.last().unwrap().starts_with("summary: 1 ok, 0 failed"), "{open:?}");
    let locked = shown(include_bytes!("../../../corpus/encrypted/aes-256-locked.pdf"));
    assert_eq!(locked, ["open: refused: the document needs a password"]);
    let unknown = b"%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
        trailer << /Root 1 0 R /Encrypt << /Filter /Ours >> >>";
    let lines = shown(unknown);
    let why = "open: refused: the document is encrypted in a way this viewer does not know";
    assert_eq!(lines, [why]);
}

/// A PNG's size and its RGB pixels, decoded independently of our encoder.
#[expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::as_conversions,
    reason = "a test helper: a failure is a test failure"
)]
fn decode_png(png: &[u8]) -> (u32, u32, Vec<u8>) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let mut at = 8;
    let (mut width, mut height, mut idat) = (0, 0, Vec::new());
    while at < png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let kind = &png[at + 4..at + 8];
        let data = &png[at + 8..at + 8 + len];
        match kind {
            b"IHDR" => {
                width = u32::from_be_bytes(data[..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                assert_eq!(&data[8..], [8, 2, 0, 0, 0], "8-bit RGB");
            }
            b"IDAT" => idat.extend_from_slice(data),
            _ => {}
        }
        at += 12 + len;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&idat).unwrap();
    let row = width as usize * 3;
    let rgb: Vec<u8> = raw
        .chunks(row + 1)
        .flat_map(|r| {
            assert_eq!(r[0], 0, "filter none");
            r[1..].to_vec()
        })
        .collect();
    assert_eq!(rgb.len(), row * height as usize);
    (width, height, rgb)
}

#[test]
fn a_page_renders_to_a_png_through_the_confined_helper() {
    // Left half red, right half white, 200 × 200 points; at 144 dpi, 400 × 400 pixels.
    let bytes = pdf(&["1 0 0 rg 0 0 100 200 re f"], "<< >>", &[]);
    let png = render_png(spec(), &bytes, 0, 144).unwrap();
    let (w, h, rgb) = decode_png(&png);
    assert_eq!((w, h), (400, 400));
    let px = |x: usize, y: usize| &rgb[(y * 400 + x) * 3..][..3];
    assert_eq!(px(20, 20), [255, 0, 0]);
    assert_eq!(px(380, 380), [255, 255, 255]);
    let err = render_png(spec(), &bytes, 1, 72).unwrap_err();
    assert_eq!(err, "there is no page 2: the document has 1");
}
