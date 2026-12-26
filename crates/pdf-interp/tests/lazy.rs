//! The predefined `CMaps` are half a megabyte that few documents need: until one names a `CMap`, none of it
//! is brought into memory (owner, 2026-12-26). So with the 5 MB of the font for characters that no other has.
//! Asked of the kernel, which knows what a process has.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]
#![expect(
    clippy::disallowed_methods,
    reason = "a test reads committed files, and what the kernel says of itself"
)]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use std::io::Write;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::Path;

use mainsheet_pdf_interp::{Options, PageText, render_page};
use mainsheet_pdf_syntax::{Document, Limits};

/// What the kernel gives and takes memory by.
const PAGE: usize = 4096;

/// The kernel brings up to this many pages along with one that is asked for (its "fault around"), so
/// that many at each end may be there for what lies beside. This holds where it keeps the file in single
/// pages ([`in_single_pages`]).
const AROUND: usize = 16;

/// Set where this program is its own copy.
const COPY: &str = "MAINSHEET_LAZY_COPY";

/// Runs `test` in a copy of this program that was written page by page. The kernel keeps a file in pieces
/// as large as it was written or read in, and brings a whole piece at once: with those of a program just
/// linked, dozens of pages come along with one of their neighbours.
fn in_single_pages(test: &str) {
    // One at a time: a program that is still being written cannot be run, and one started meanwhile by another
    // thread would hold it open.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap();
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lazy-{}", std::process::id()));
    let program = std::fs::read("/proc/self/exe").unwrap();
    {
        let mut file = std::fs::File::create(&copy).unwrap();
        for page in program.chunks(PAGE) {
            file.write_all(page).unwrap();
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let done = std::process::Command::new(&copy).args(["--exact", test]).env(COPY, "1").output();
    std::fs::remove_file(&copy).unwrap();
    let done = done.unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success() && said.contains("1 passed"), "{said}");
}

/// Where the data of `file`, of those in fonts/, lies in this process: the program's own file holds it once.
fn place(file: &str) -> std::ops::Range<usize> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fonts").join(file);
    let data = std::fs::read(root).unwrap();
    let program = std::fs::read("/proc/self/exe").unwrap();
    let mut found = places(&program, &data);
    let (offset, none) = (found.next().unwrap(), found.next());
    assert_eq!(none, None, "{file} is in the program twice");
    // A line is: from-to, rights, offset, device, inode, file.
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let program = std::fs::read_link("/proc/self/exe").unwrap();
    let hex = |digits: &str| usize::from_str_radix(digits, 16).unwrap();
    let start = maps.lines().filter(|l| l.ends_with(program.to_str().unwrap())).find_map(|line| {
        let mut parts = line.split_whitespace();
        let (from, to) = parts.next()?.split_once('-')?;
        let begins = hex(parts.nth(1)?);
        let length = hex(to) - hex(from);
        (begins..begins + length).contains(&offset).then(|| hex(from) + offset - begins)
    });
    let start = start.unwrap();
    start..start + data.len()
}

/// Where `what` begins in `all`.
fn places<'a>(all: &'a [u8], what: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    // By its beginning first, which is quick to compare.
    let head = what.get(..64).unwrap();
    let found = all.windows(head.len()).enumerate().filter(move |(_, w)| *w == head);
    found.map(|(at, _)| at).filter(move |at| all.get(*at..).is_some_and(|a| a.starts_with(what)))
}

/// How many pages of `place` this process has in memory, but for those at its ends.
fn present(place: &std::ops::Range<usize>) -> usize {
    let map = std::fs::File::open("/proc/self/pagemap").unwrap();
    let pages = place.start / PAGE + 1 + AROUND..place.end / PAGE - AROUND;
    pages
        .filter(|page| {
            // Eight bytes for each page; the highest bit says that it is there.
            let mut entry = [0; 8];
            map.read_exact_at(&mut entry, u64::try_from(page * 8).unwrap()).unwrap();
            u64::from_ne_bytes(entry) >> 63 == 1
        })
        .count()
}

fn use_document(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raster").join(name);
    use_bytes(&std::fs::read(path).unwrap());
}

fn use_bytes(bytes: &[u8]) {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    for page in doc.pages().unwrap() {
        let _drawn = render_page(&doc, &page, &Options::default()).unwrap();
        let _read = PageText::of(&doc, &page);
    }
}

#[test]
fn the_predefined_cmaps_stay_out_of_memory_until_a_document_names_one() {
    if std::env::var_os(COPY).is_none() {
        return in_single_pages(
            "the_predefined_cmaps_stay_out_of_memory_until_a_document_names_one",
        );
    }
    let place = place("cmaps/cmaps.bin");
    assert_eq!(present(&place), 0, "before any document");
    // Fonts of every other kind, in the document and not.
    for name in [
        "text-truetype.pdf",
        "text-cid.pdf",
        "text-cmap.pdf",
        "text-vertical.pdf",
        "annotations.pdf",
    ] {
        use_document(name);
        assert_eq!(present(&place), 0, "after {name}");
    }
    use_document("text-predefined.pdf");
    let (there, all) = (present(&place), place.len() / PAGE);
    assert!(there > 0, "a document that names two brought none");
    // The two it names and what the letters say, of 59.
    assert!(there < all / 2, "{there} of {all} pages");
}

#[test]
fn the_font_for_what_no_other_has_stays_out_of_memory_until_a_document_shows_that() {
    if std::env::var_os(COPY).is_none() {
        return in_single_pages(
            "the_font_for_what_no_other_has_stays_out_of_memory_until_a_document_shows_that",
        );
    }
    let place = place("droid/DroidSansFallbackFull.ttf");
    assert_eq!(present(&place), 0, "before any document");
    // `letters` in a font that is not in the document, by their Unicode values.
    let showing = |letters: &str| {
        let font = "<< /Type /Font /Subtype /Type0 /BaseFont /A /Encoding /UniGB-UCS2-H /DescendantFonts [<< /Type /Font /Subtype /CIDFontType0 /BaseFont /A /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 0 >> /DW 1000 >>] >>";
        let content = format!("BT /F 20 Tf 10 50 Td <{letters}> Tj ET");
        support::document(content.as_bytes(), &format!("<< /Font << /F {font} >> >>"), &[])
    };
    // Letters that the usual fonts have, a, and that Liberation has, zhe.
    for name in ["text-truetype.pdf", "text-cid.pdf", "annotations.pdf", "fields.pdf"] {
        use_document(name);
    }
    use_bytes(&showing("00610436"));
    assert_eq!(present(&place), 0, "nothing needed it");
    use_bytes(&showing("4E004E8C"));
    let there = present(&place);
    // Its lists of characters and places, and two glyphs, each with what the kernel brings along.
    assert!((1..200).contains(&there), "{there} of {} pages", place.len() / PAGE);
}
