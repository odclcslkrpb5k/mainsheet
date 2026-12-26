//! Text: what is drawn, where the pen moves, what is reported, and that hostile text stays
//! bounded.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{document, render, stream};

const HELVETICA: &[u8] =
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

/// A Letter page showing `content` with /F1 as Helvetica (substituted) and `/F2` as `extra`.
fn page(content: &str, extra: &[u8]) -> Rendered {
    let mut objects = vec![HELVETICA.to_vec()];
    if !extra.is_empty() {
        objects.push(extra.to_vec());
    }
    render(
        &document(content.as_bytes(), "<< /Font << /F1 5 0 R /F2 6 0 R >> >>", &objects),
        &Options::default(),
    )
}

/// Ink (darkness, summed over red) in the page's pixel rectangle `x0..x1 × y0..y1`.
fn ink(r: &Rendered, x0: u32, y0: u32, x1: u32, y1: u32) -> u64 {
    let mut sum = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += u64::from(255 - r.pixmap.pixel(x, y).unwrap().0[0]);
        }
    }
    sum
}

/// The leftmost column with ink in rows `y0..y1`.
fn left_edge(r: &Rendered, y0: u32, y1: u32) -> Option<u32> {
    (0..r.pixmap.width()).find(|&x| ink(r, x, y0, x + 1, y1) > 0)
}

// Page y is 792 at the top; text at y = 100 sits around pixel row 692.
const ROWS: (u32, u32) = (660, 700);

#[test]
fn a_substituted_font_draws_and_says_so() {
    let r = page("BT /F1 24 Tf 10 100 Td (Hello) Tj ET", b"");
    assert!(ink(&r, 0, ROWS.0, 200, ROWS.1) > 10_000);
    assert!(r.features.contains(Feature::FontSubstituted), "{}", r.features);
    assert!(!r.features.contains(Feature::Text));
}

#[test]
fn the_symbol_fonts_are_drawn_by_their_own_encodings() {
    // Code 0x61 is alpha in Symbol and a60 (a star) in ZapfDingbats, whatever /Encoding says.
    for name in ["Symbol", "ZapfDingbats"] {
        let font = |encoding: &str| {
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} {encoding} >>").into_bytes()
        };
        let own = page("BT /F2 24 Tf 10 100 Td (a) Tj ET", &font(""));
        assert!(ink(&own, 0, ROWS.0, 200, ROWS.1) > 1000, "{name}");
        assert!(!own.features.contains(Feature::FontMissing));
        let said = page("BT /F2 24 Tf 10 100 Td (a) Tj ET", &font("/Encoding /WinAnsiEncoding"));
        assert_eq!(own.pixmap.to_ppm(), said.pixmap.to_ppm(), "{name}");
        let letter = page("BT /F1 24 Tf 10 100 Td (a) Tj ET", b"");
        assert_ne!(own.pixmap.to_ppm(), letter.pixmap.to_ppm(), "{name}");
    }
}

/// The column where the visible part of `show` begins, after `setup`, at x = 0, y = 100: text
/// shown before the measured glyph uses mode 3 (invisible), so the edge found is where the pen
/// had moved to.
fn pen(setup: &str, show: &str, extra: &[u8]) -> u32 {
    let r = page(&format!("BT {setup} 0 100 Td {show} ET"), extra);
    left_edge(&r, ROWS.0, ROWS.1).unwrap()
}

#[test]
fn widths_from_the_dictionary_move_the_pen() {
    let zero = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 65 /Widths [0] >>";
    // A width of 0: the visible x starts where the hidden A did.
    assert_eq!(pen("/F2 20 Tf", "3 Tr (A) Tj 0 Tr (x) Tj", zero), pen("/F2 20 Tf", "(x) Tj", zero));
    // Helvetica's own width for A, 667: 13.34 pt further at 20 pt.
    let moved = pen("/F1 20 Tf", "3 Tr (A) Tj 0 Tr (x) Tj", b"");
    let unmoved = pen("/F1 20 Tf", "(x) Tj", b"");
    assert!((13..=14).contains(&(moved - unmoved)), "{moved} vs {unmoved}");
}

#[test]
fn spacing_scaling_and_adjustments_move_the_pen_as_specified() {
    let after_a = |setup: &str| pen(&format!("/F1 20 Tf {setup}"), "3 Tr (A) Tj 0 Tr (x) Tj", b"");
    let plain = after_a("");
    assert_eq!(after_a("10 Tc"), plain + 10, "character spacing");
    let adjusted = pen("/F1 20 Tf", "3 Tr (A) Tj 0 Tr [-500 (x)] TJ", b"");
    assert_eq!(adjusted, plain + 10, "a TJ adjustment of -500 at 20 pt");
    let spaced = |setup: &str| pen(&format!("/F1 20 Tf {setup}"), "3 Tr (A ) Tj 0 Tr (x) Tj", b"");
    assert_eq!(spaced("10 Tw"), spaced("") + 10, "word spacing applies to the space");
    assert_eq!(after_a("10 Tw"), plain, "no space, no word spacing");
    let wide = after_a("200 Tz");
    assert!((13..=15).contains(&(wide - plain)), "Tz 200 doubles A's advance: {wide} vs {plain}");
}

#[test]
fn invisible_text_moves_the_pen_without_ink() {
    let r = page("BT /F1 24 Tf 3 Tr 10 100 Td (Hidden) Tj 0 Tr (Shown) Tj ET", b"");
    let edge = left_edge(&r, ROWS.0, ROWS.1).unwrap();
    assert!(edge > 60, "the visible text starts after the hidden word: {edge}");
}

#[test]
fn clipping_text_clips_what_follows_until_restored() {
    // A page fill after a clip by "W" at 200 pt: ink only inside the letter's bounds.
    let r = page("q BT 7 Tr /F1 200 Tf 10 100 Td (W) Tj ET 0 0 612 792 re f Q", b"");
    assert!(ink(&r, 0, 0, 612, 400) == 0, "nothing far above the letter");
    assert!(ink(&r, 10, 560, 200, 700) > 100_000, "the letter's area is inked");
    // After Q the clip is gone.
    let r = page("q BT 7 Tr /F1 200 Tf 10 100 Td (W) Tj ET Q 0 0 612 792 re f", b"");
    assert!(ink(&r, 0, 0, 612, 100) > 0);
    // Letters without a shape let nothing through.
    let r = page("q BT 7 Tr /F1 200 Tf 10 100 Td ( ) Tj ET 0 0 612 792 re f Q", b"");
    assert_eq!(ink(&r, 0, 0, 612, 792), 0);
    // A clipping mode with nothing shown leaves the clip alone.
    let r = page("q BT 7 Tr ET 0 0 612 792 re f Q", b"");
    assert!(ink(&r, 0, 0, 612, 100) > 0);
}

#[test]
fn a_font_is_read_once_per_object() {
    let twice = page("BT /F1 12 Tf (a) Tj /F1 12 Tf (a) Tj ET", b"").work;
    let each = page("BT /F1 12 Tf (a) Tj /F2 12 Tf (a) Tj ET", HELVETICA).work;
    assert!(twice < each, "{twice} against {each}");
}

#[test]
fn fonts_not_drawn_yet_are_reported() {
    // A Type 3 font whose matrix is singular could place no glyph.
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontMatrix [0 0 0 0 0 0] /CharProcs << >> /Encoding << >> /FirstChar 0 /LastChar 0 /Widths [0] >>";
    assert!(page("BT /F2 12 Tf (a) Tj ET", type3).features.contains(Feature::Text));
    let type0 =
        b"<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [] >>";
    assert!(page("BT /F2 12 Tf (a) Tj ET", type0).features.contains(Feature::Text));
    // Text with no font selected at all.
    assert!(page("BT (a) Tj ET", b"").features.contains(Feature::Text));
}

#[test]
fn a_damaged_embedded_program_falls_back_to_a_substitute() {
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 7 0 R >>";
    let mut objects = vec![HELVETICA.to_vec(), font.to_vec()];
    objects.push(b"<< /Type /FontDescriptor /Flags 32 /FontFile2 8 0 R >>".to_vec());
    objects.push(stream("", b"\x00\x01\x00\x00 not really a font"));
    let r = render(
        &document(
            b"BT /F2 24 Tf 10 100 Td (Arial) Tj ET",
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    );
    assert!(ink(&r, 0, ROWS.0, 200, ROWS.1) > 0);
    assert!(r.features.contains(Feature::FontSubstituted));
}

#[test]
fn hostile_sizes_and_floods_stay_bounded() {
    for size in ["1e30", "-1e30", "0", "99999999999999999999"] {
        let r = page(&format!("BT /F1 {size} Tf 10 100 Td (Big) Tj ET"), b"");
        assert!(!r.features.contains(Feature::Damaged), "{size}: {}", r.features);
    }
    // A million glyphs on a small budget: stops, says so.
    let content = format!("BT /F1 12 Tf 10 100 Td ({}) Tj ET", "W".repeat(1 << 20));
    let doc = document(content.as_bytes(), "<< /Font << /F1 5 0 R >> >>", &[HELVETICA.to_vec()]);
    let r = render(&doc, &Options { budget: 1 << 22, budget_per_pixel: 0, ..Options::default() });
    assert!(r.features.contains(Feature::Exhausted));
}

// --- composite fonts ------------------------------------------------------------------------

static SANS: &[u8] = include_bytes!("../../../fonts/liberation/LiberationSans-Regular.ttf");

/// The glyph index of `c` in Liberation Sans.
fn gid(c: char) -> u16 {
    use mainsheet_font::truetype::{CmapKind, Font};
    Font::parse(SANS).unwrap().lookup(CmapKind::WindowsUnicode, u32::from(c)).unwrap()
}

/// A page with /F2 a Type0 font over Liberation Sans as a `CIDFontType2`, whose `/Encoding` is
/// `encoding` (a name, or `10 0 R` for `cmap_stream`, object 10), with `cid_extra` in the CID
/// font.
fn composite(content: &str, encoding: &str, cid_extra: &str, cmap_stream: &[u8]) -> Rendered {
    let mut objects = vec![
        HELVETICA.to_vec(),
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /S /Encoding {encoding} /DescendantFonts [7 0 R] >>").into_bytes(),
        format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /S /FontDescriptor 8 0 R {cid_extra} >>").into_bytes(),
        b"<< /Type /FontDescriptor /FontName /S /Flags 32 /FontFile2 9 0 R >>".to_vec(),
        stream("", SANS),
    ];
    if !cmap_stream.is_empty() {
        objects.push(stream("/Type /CMap", cmap_stream));
    }
    render(
        &document(content.as_bytes(), "<< /Font << /F1 5 0 R /F2 6 0 R >> >>", &objects),
        &Options::default(),
    )
}

/// The visible edge after `content` at x = 0, y = 100 (text before the measured glyph uses mode 3).
fn composite_pen(show: &str, encoding: &str, cid_extra: &str, cmap_stream: &[u8]) -> u32 {
    let r =
        composite(&format!("BT /F2 20 Tf 0 100 Td {show} ET"), encoding, cid_extra, cmap_stream);
    left_edge(&r, ROWS.0, ROWS.1).unwrap()
}

fn hex2(glyphs: &[u16]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("<");
    for g in glyphs {
        // Writing to a String cannot fail.
        let _ignored = write!(out, "{g:04X}");
    }
    out.push('>');
    out
}

#[test]
fn identity_codes_are_glyphs_and_widths_come_from_w() {
    let (a, x) = (gid('A'), gid('x'));
    let shown = composite(
        &format!("BT /F2 24 Tf 10 100 Td {} Tj ET", hex2(&[a, x])),
        "/Identity-H",
        "/CIDToGIDMap /Identity",
        b"",
    );
    assert!(ink(&shown, 0, ROWS.0, 200, ROWS.1) > 10_000);
    assert!(!shown.features.contains(Feature::Text), "{}", shown.features);
    // W in its list form, its range form, and DW: A's width moves x by 20 · width / 1000.
    let after_a = |extra: &str| {
        composite_pen(
            &format!("3 Tr {} Tj 0 Tr {} Tj", hex2(&[a]), hex2(&[x])),
            "/Identity-H",
            extra,
            b"",
        )
    };
    let alone = composite_pen(&format!("{} Tj", hex2(&[x])), "/Identity-H", "", b"");
    assert_eq!(after_a(&format!("/W [{a} [1000]]")), alone + 20, "W list form");
    assert_eq!(after_a(&format!("/W [{a} {a} 500]")), alone + 10, "W range form");
    assert_eq!(after_a("/DW 250"), alone + 5, "DW");
    assert_eq!(after_a(""), alone + 20, "DW's default is 1000");
}

#[test]
fn the_missing_glyph_is_drawn_where_a_code_selects_it() {
    // Glyph 0 of Liberation Sans is an empty box; a glyph past the font's end is nothing.
    let shown = |codes: &str| {
        let r = composite(&format!("BT /F2 24 Tf 10 100 Td {codes} Tj ET"), "/Identity-H", "", b"");
        ink(&r, 0, ROWS.0, 200, ROWS.1)
    };
    assert!(shown("<0000>") > 1000);
    assert_eq!(shown("<FFFE>"), 0);
}

#[test]
fn reading_a_fonts_own_advances_is_charged() {
    // The same glyph with and without /Widths: without, 217 advances are read from the program,
    // at three operators or more each.
    let dictionary = |widths: &str| {
        format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding {widths} >>"
        )
    };
    let work =
        |widths: &str| page("BT /F2 24 Tf 10 100 Td (A) Tj ET", dictionary(widths).as_bytes()).work;
    let widths = format!("/FirstChar 0 /Widths [{}]", "667 ".repeat(256));
    let (listed, read) = (work(&widths), work(""));
    assert!(read > listed + 600, "{read} against {listed}");
}

/// A page showing `codes` in a composite font that embeds nothing, named `name`, its Type0
/// dictionary with `extra` and object 8 a stream of `to_unicode`.
fn unembedded(name: &str, codes: &str, extra: &str, to_unicode: &[u8]) -> Rendered {
    let objects = vec![
        HELVETICA.to_vec(),
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [7 0 R] {extra} >>").into_bytes(),
        format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /DW 667 >>").into_bytes(),
        stream("", to_unicode),
    ];
    let content = format!("BT /F2 24 Tf 10 100 Td {codes} Tj ET");
    render(
        &document(content.as_bytes(), "<< /Font << /F1 5 0 R /F2 6 0 R >> >>", &objects),
        &Options::default(),
    )
}

#[test]
fn a_composite_font_that_is_not_embedded_is_read_by_what_its_codes_stand_for() {
    let letter = page("BT /F1 24 Tf 10 100 Td (A) Tj ET", b"").pixmap.to_ppm();
    let said = b"2 beginbfchar <0007> <0041> <0008> <0915> endbfchar
        2 beginbfrange <0010> <0012> <003F> <0020> <0021> [<0041> <0042> <0041>] endbfrange";
    let by_map = |codes: &str| unembedded("Arial", codes, "/ToUnicode 8 0 R", said);
    for codes in ["<0007>", "<0012>", "<0020>"] {
        let r = by_map(codes);
        assert_eq!(r.pixmap.to_ppm(), letter, "{codes}");
        assert!(r.features.contains(Feature::FontSubstituted));
        assert!(!r.features.contains(Feature::FontMissing), "{codes}");
    }
    // A range's list goes no further than the range: 0x22 is not A, but glyph 34 of Arial, '?'.
    assert_ne!(by_map("<0022>").pixmap.to_ppm(), letter);
    // A character no bundled font has (a Devanagari one) is reported, not passed over.
    assert!(by_map("<0008>").features.contains(Feature::FontMissing));
    // Nothing said: glyph numbers in Arial's order, where A is 36.
    assert_eq!(unembedded("Arial", "<0024>", "", b"").pixmap.to_ppm(), letter);
}

#[test]
fn a_cff_font_where_a_truetype_one_belongs_is_read() {
    // An OpenType font with CFF outlines in FontFile2, here the least of one: a table directory
    // and the CFF table, PDFium's stand-in for Times.
    let cff = include_bytes!("../../../fonts/foxit/FoxitSerif.cff");
    let mut otf = b"OTTO\0\x01\0\x10\0\0\0\0CFF \0\0\0\0\0\0\0\x1c".to_vec();
    otf.extend_from_slice(&u32::try_from(cff.len()).unwrap().to_be_bytes());
    otf.extend_from_slice(cff);
    let objects = vec![
        HELVETICA.to_vec(),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /S /FontDescriptor 7 0 R >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /S /Flags 32 /FontFile2 8 0 R >>".to_vec(),
        stream("", &otf),
    ];
    let r = render(
        &document(
            b"BT /F2 24 Tf 10 100 Td (Ag) Tj ET",
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    );
    assert!(r.features.is_empty(), "{}", r.features);
    let times = b"<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>";
    let same = page("BT /F2 24 Tf 10 100 Td (Ag) Tj ET", times);
    assert_eq!(r.pixmap.to_ppm(), same.pixmap.to_ppm());
}

#[test]
fn widths_may_be_indirect_numbers() {
    // Object 10 is the number 500: W's width and DW given through it.
    let (a, x) = (gid('A'), gid('x'));
    let pen_with = |extra: &str| {
        let objects = vec![
            HELVETICA.to_vec(),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /S /Encoding /Identity-H /DescendantFonts [7 0 R] >>".to_vec(),
            format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /S /FontDescriptor 8 0 R {extra} >>").into_bytes(),
            b"<< /Type /FontDescriptor /FontName /S /Flags 32 /FontFile2 9 0 R >>".to_vec(),
            stream("", SANS),
            b"500".to_vec(),
        ];
        let content =
            format!("BT /F2 20 Tf 0 100 Td 3 Tr {} Tj 0 Tr {} Tj ET", hex2(&[a]), hex2(&[x]));
        let r = render(
            &document(content.as_bytes(), "<< /Font << /F1 5 0 R /F2 6 0 R >> >>", &objects),
            &Options::default(),
        );
        left_edge(&r, ROWS.0, ROWS.1).unwrap()
    };
    let zero = pen_with("/DW 0");
    assert_eq!(pen_with(&format!("/W [{a} [10 0 R]] /DW 0")), zero + 10, "a W entry");
    assert_eq!(pen_with(&format!("/W [{a} {a} 10 0 R] /DW 0")), zero + 10, "a W range's width");
    assert_eq!(pen_with("/DW 10 0 R"), zero + 10, "DW");
}

#[test]
fn an_embedded_cmap_splits_mixed_length_codes() {
    // Codes 00–7F are one byte, 8000–FFFF two; 41 is CID 10 and 8041 is CID 20; CIDs map to
    // glyphs through the identity, so CID 10 and 20 are glyphs 10 and 20, widths 1000 and 500.
    let cmap = b"1 begincodespacerange <00> <7F> endcodespacerange 1 begincodespacerange <8000> <FFFF> endcodespacerange 1 begincidchar <41> 10 endcidchar 1 begincidrange <8041> <8041> 20 endcidrange";
    let extra = "/W [10 [1000] 20 [500]] /DW 0";
    let x = gid('x');
    let measure = |hidden: &str| {
        // The hidden codes in mode 3, then x, shown through the identity glyph... x is not in
        // this CMap, so the visible part is drawn by a second, Identity-H font: /F1 is Helvetica.
        let r = composite(
            &format!("BT /F2 20 Tf 0 100 Td 3 Tr {hidden} Tj 0 Tr /F1 20 Tf (x) Tj ET"),
            "10 0 R",
            extra,
            cmap,
        );
        left_edge(&r, ROWS.0, ROWS.1).unwrap()
    };
    let start = measure("<>");
    assert_eq!(measure("<41>"), start + 20, "one one-byte code: width 1000");
    assert_eq!(measure("<8041>"), start + 10, "one two-byte code: width 500");
    assert_eq!(measure("<418041>"), start + 30, "both, split correctly");
    let _ = x;
}

/// The work a page does selecting `n` direct font dictionaries that share one embedded
/// program (Liberation Sans, ~400 KB).
fn shared_program_work(n: usize) -> u64 {
    use std::fmt::Write as _;
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /S /FontDescriptor 5 0 R >>";
    let (mut content, mut names) = (String::new(), String::new());
    for i in 0..n {
        // Writing to a String cannot fail.
        let _ignored = write!(content, "BT /F{i} 12 Tf (a) Tj ET ");
        let _ignored = write!(names, "/F{i} {font} ");
    }
    let objects = vec![
        b"<< /Type /FontDescriptor /FontName /S /Flags 32 /FontFile2 6 0 R >>".to_vec(),
        stream("", SANS),
    ];
    let rendered = render(
        &document(content.as_bytes(), &format!("<< /Font << {names}>> >>"), &objects),
        &Options::default(),
    );
    assert!(rendered.features.is_empty(), "the embedded program is used: {}", rendered.features);
    rendered.work
}

#[test]
fn a_program_shared_by_many_fonts_is_read_and_charged_once() {
    // Each further font costs its selection (8192 units) and a glyph, but not the program's
    // bytes again (~6,000 units a read at one unit per 64 bytes).
    let one = shared_program_work(1);
    let fifty = shared_program_work(50);
    assert!(one > u64::try_from(SANS.len() / 64).unwrap(), "the first read is charged: {one}");
    let per_font = (fifty - one) / 49;
    assert!(per_font < 8192 + 2000, "{per_font} units per further font");
}

/// Liberation Sans with its `cmap` replaced by format 0 subtables, one per `(platform,
/// encoding, glyph for code 0x41)`. (Table checksums are not checked by readers.)
#[expect(
    clippy::indexing_slicing,
    reason = "a test rewrites a font it knows; a bad index is a test failure"
)]
fn sans_with_cmaps(maps: &[(u16, u16, u16)]) -> Vec<u8> {
    let mut cmap = [0u16.to_be_bytes(), u16::try_from(maps.len()).unwrap().to_be_bytes()].concat();
    // The header (4 bytes), then 8 bytes a record, then the 262-byte format 0 subtables.
    let first = 4 + 8 * maps.len();
    for (i, (platform, encoding, _)) in maps.iter().enumerate() {
        cmap.extend_from_slice(&platform.to_be_bytes());
        cmap.extend_from_slice(&encoding.to_be_bytes());
        cmap.extend_from_slice(&u32::try_from(first + 262 * i).unwrap().to_be_bytes());
    }
    for (_, _, glyph) in maps {
        cmap.extend_from_slice(&[0, 0, 1, 6, 0, 0]);
        let mut glyphs = [0u8; 256];
        glyphs[0x41] = u8::try_from(*glyph).unwrap();
        cmap.extend_from_slice(&glyphs);
    }
    let mut font = SANS.to_vec();
    while !font.len().is_multiple_of(4) {
        font.push(0);
    }
    let at = font.len();
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let record = (0..tables).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == b"cmap").unwrap();
    font[record + 8..record + 12].copy_from_slice(&u32::try_from(at).unwrap().to_be_bytes());
    font[record + 12..record + 16]
        .copy_from_slice(&u32::try_from(cmap.len()).unwrap().to_be_bytes());
    font.extend_from_slice(&cmap);
    font
}

/// The ink of `(A)` shown 40 pt in a symbolic (`/Flags 4`) TrueType font with `program`.
fn symbolic_ink(program: &[u8]) -> u64 {
    let objects = vec![
        HELVETICA.to_vec(),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /S /FontDescriptor 7 0 R >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /S /Flags 4 /FontFile2 8 0 R >>".to_vec(),
        stream("", program),
    ];
    let r = render(
        &document(
            b"BT /F2 40 Tf 10 100 Td (A) Tj ET",
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    );
    ink(&r, 0, 600, 300, 700)
}

#[test]
fn a_symbolic_font_prefers_the_windows_symbol_map() {
    let (a, x) = (gid('A'), gid('x'));
    let as_a = symbolic_ink(&sans_with_cmaps(&[(3, 0, a)]));
    let as_x = symbolic_ink(&sans_with_cmaps(&[(1, 0, x)]));
    assert_ne!(as_a, as_x, "A and x differ in ink");
    // Both present, in either order: (3,0) wins for a symbolic font (§9.6.6.4).
    assert_eq!(symbolic_ink(&sans_with_cmaps(&[(1, 0, x), (3, 0, a)])), as_a);
    assert_eq!(symbolic_ink(&sans_with_cmaps(&[(3, 0, a), (1, 0, x)])), as_a);
}

/// The ink of `(A)` shown 40 pt in a TrueType font with `program`, its dictionary's `entries` and `flags`.
fn embedded_ink(program: &[u8], flags: u32, entries: &str) -> u64 {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /S /FontDescriptor 7 0 R {entries} >>"
    );
    let descriptor =
        format!("<< /Type /FontDescriptor /FontName /S /Flags {flags} /FontFile2 8 0 R >>");
    let objects = [HELVETICA.to_vec(), font.into(), descriptor.into(), stream("", program)];
    let r = render(
        &document(
            b"BT /F2 40 Tf 10 100 Td (A) Tj ET",
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    );
    assert!(r.features.is_empty(), "{}", r.features);
    ink(&r, 0, 600, 300, 700)
}

#[test]
fn a_code_is_looked_for_by_every_way_its_font_has() {
    let (a, x) = (gid('A'), gid('x'));
    let (as_a, as_x) = (
        symbolic_ink(&sans_with_cmaps(&[(3, 0, a)])),
        symbolic_ink(&sans_with_cmaps(&[(3, 0, x)])),
    );
    let win = "/Encoding /WinAnsiEncoding";
    // Called symbolic, and with an encoding: its Unicode map goes by that before the symbols do.
    assert_eq!(embedded_ink(&sans_with_cmaps(&[(3, 0, x), (3, 1, a)]), 4, win), as_a);
    assert_eq!(embedded_ink(&sans_with_cmaps(&[(3, 0, x), (3, 1, a)]), 4, ""), as_x);
    // No map that has the code: by the name the font gives a glyph (Liberation has them in post).
    let named = "/Encoding << /Differences [65 /x] >>";
    assert_eq!(embedded_ink(&sans_with_cmaps(&[]), 32, named), as_x);
    // Symbols named after characters are found by them: B is /A, which the map has at 0x41.
    let shown_as_a = "/Encoding << /Differences [66 /x 65 /A] >>";
    assert_eq!(embedded_ink(&sans_with_cmaps(&[(3, 0, a)]), 32, shown_as_a), as_a);
}

#[test]
fn a_code_its_font_has_nothing_for_shows_the_fonts_first_glyph() {
    // Liberation's is a box.
    let boxed = embedded_ink(&sans_with_cmaps(&[(3, 0, 0)]), 4, "");
    let zero = composite("BT /F2 40 Tf 10 100 Td <0000> Tj ET", "/Identity-H", "", b"");
    assert!(boxed > 0);
    assert_eq!(boxed, ink(&zero, 0, 600, 300, 700));
}

#[test]
fn text_whose_font_the_document_lacks_is_drawn_in_helvetica() {
    let expected = page("BT /F1 24 Tf 10 100 Td (Hello) Tj ET", b"").pixmap.to_ppm();
    for missing in ["/F9", "/F2"] {
        // No such name; a name for nothing.
        let r = page(&format!("BT {missing} 24 Tf 10 100 Td (Hello) Tj ET"), b"null");
        assert_eq!(r.pixmap.to_ppm(), expected, "{missing}");
        assert!(r.features.contains(Feature::FontSubstituted), "{}", r.features);
    }
}

#[test]
fn a_code_that_a_stand_in_has_nothing_for_leaves_a_spaces_room() {
    let bare = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let after = |hidden: &str| pen("", &format!("/F2 20 Tf 3 Tr ({hidden}) Tj 0 Tr (x) Tj"), bare);
    assert!(after(" ") > after(""));
    assert_eq!(after("\\t"), after(" "));
    // Where the document gives widths, one it leaves out is none.
    let listed =
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /Widths [500] >>";
    let after =
        |hidden: &str| pen("", &format!("/F2 20 Tf 3 Tr ({hidden}) Tj 0 Tr (x) Tj"), listed);
    assert_eq!(after("\\t"), after(""));
}

#[test]
fn overlapping_cid_ranges_resolve_as_defined_later_wins() {
    // A broad range over every code, then exceptions: 41 is CID 10 (width 1000), and 42 keeps
    // the broad range's CID 0x42 = 66 (width 500). Nearest-start lookup gave it CID 0 (DW 0).
    let cmap = b"1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> <FFFF> 0 endcidrange 1 begincidchar <0041> 10 endcidchar";
    let extra = "/W [10 [1000] 66 [500]] /DW 0";
    let measure = |hidden: &str| {
        let r = composite(
            &format!("BT /F2 20 Tf 0 100 Td 3 Tr {hidden} Tj 0 Tr /F1 20 Tf (x) Tj ET"),
            "10 0 R",
            extra,
            cmap,
        );
        left_edge(&r, ROWS.0, ROWS.1).unwrap()
    };
    let start = measure("<>");
    assert_eq!(measure("<0041>"), start + 20, "the exception");
    assert_eq!(measure("<0042>"), start + 10, "past the exception: the broad range again");
    // A later broad range overrides an earlier exception.
    let cmap = b"1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidchar <0041> 10 endcidchar 1 begincidrange <0000> <FFFF> 0 endcidrange";
    let r = composite(
        "BT /F2 20 Tf 0 100 Td 3 Tr <0041> Tj 0 Tr /F1 20 Tf (x) Tj ET",
        "10 0 R",
        "/W [65 [250] 10 [1000]] /DW 0",
        cmap,
    );
    assert_eq!(left_edge(&r, ROWS.0, ROWS.1).unwrap(), start + 5, "CID 65, width 250");
}

#[test]
fn unknown_cmaps_are_reported() {
    let r = composite("BT /F2 20 Tf 0 100 Td <0041> Tj ET", "/UniJIS-UCS9-H", "", b"");
    assert!(r.features.contains(Feature::Text), "no such CMap: {}", r.features);
    assert_eq!(ink(&r, 0, ROWS.0, 200, ROWS.1), 0);
}

/// The first column and row with ink, and the last row, of `show` written downwards from (100, 700) with
/// letters of 20 points and `measures` in the font.
fn downwards(show: &str, measures: &str) -> (u32, u32, u32) {
    let content = format!("BT /F2 20 Tf 100 700 Td {show} ET");
    let r = composite(&content, "/Identity-V", &format!("/DW 1000 {measures}"), b"");
    assert!(r.features.is_empty(), "{}", r.features);
    let row = |y: &u32| ink(&r, 0, *y, 612, y + 1) > 0;
    (left_edge(&r, 0, 792).unwrap(), (0..792).find(row).unwrap(), (0..792).rfind(row).unwrap())
}

#[test]
fn vertical_writing_runs_down_from_the_middle_top_of_each_letter() {
    let x = hex2(&[gid('x')]);
    let one = |measures: &str| downwards(&format!("{x} Tj"), measures);
    let (left, top, bottom) = one("");
    // By half the width to the left (10 points), and 880 thousandths (17.6 points) down from row 92.
    let plain = composite(&format!("BT /F2 20 Tf 100 700 Td {x} Tj ET"), "/Identity-H", "", b"");
    assert_eq!(left + 10, left_edge(&plain, 0, 792).unwrap());
    assert!(bottom == 109 || bottom == 110, "the line of the letter is at row 109.6: {bottom}");
    // /DW2, then /W2 in both its forms: along, and where the middle top is.
    assert_eq!(one("/DW2 [480 -1000]"), (left, top - 8, bottom - 8));
    let of = gid('x');
    assert_eq!(one(&format!("/W2 [{of} [-500 0 880]]")), (left + 10, top, bottom));
    assert_eq!(one(&format!("/W2 [{of} {of} -500 0 480]")), (left + 10, top - 8, bottom - 8));
    // The second letter: 20 points below the first, more with spacing or a number between them, which
    // the scale across does not change; less far by the font's own measure.
    let second = |show: &str, measures: &str| downwards(show, measures).2 - bottom;
    let pair = format!("{x} Tj {x} Tj");
    assert_eq!(second(&pair, ""), 20);
    assert_eq!(second(&format!("3 Tc 50 Tz {pair}"), ""), 17);
    assert_eq!(second(&format!("50 Tz [{x} 500 {x}] TJ"), ""), 30);
    assert_eq!(second(&pair, "/DW2 [880 -500]"), 10);
}

#[test]
fn hostile_cmaps_and_width_arrays_stay_bounded() {
    // 200,000 single mappings: past the CMap's entry limit, refused (and reported).
    let mut cmap =
        b"1 begincodespacerange <0000> <FFFF> endcodespacerange 200000 begincidchar ".to_vec();
    for i in 0..200_000u32 {
        cmap.extend_from_slice(format!("<{:04X}> {i} ", i % 65536).as_bytes());
    }
    cmap.extend_from_slice(b"endcidchar");
    let r = composite("BT /F2 20 Tf 0 100 Td <0041> Tj ET", "10 0 R", "", &cmap);
    assert!(r.features.contains(Feature::Text));
    // Thousands of code-space ranges (each code would be checked against all): refused.
    let mut cmap = b"5000 begincodespacerange ".to_vec();
    for i in 0..5000u32 {
        cmap.extend_from_slice(format!("<{i:04X}> <{i:04X}> ").as_bytes());
    }
    cmap.extend_from_slice(b"endcodespacerange");
    let r = composite("BT /F2 20 Tf 0 100 Td <0041> Tj ET", "10 0 R", "", &cmap);
    assert!(r.features.contains(Feature::Text), "{}", r.features);
    // A W array of a million entries: read up to its limit, no more.
    let w = format!("/W [0 [{}]]", "1 ".repeat(1_000_000));
    let r = composite("BT /F2 20 Tf 0 100 Td <0024> Tj ET", "/Identity-H", &w, b"");
    assert!(!r.features.contains(Feature::Damaged));
    // A CIDToGIDMap stream too short for the CID: no glyph, no failure.
    let r = composite(
        "BT /F2 20 Tf 0 100 Td <7FFF> Tj ET",
        "/Identity-H",
        "/CIDToGIDMap 10 0 R",
        b"\x00\x24",
    );
    assert!(!r.features.contains(Feature::Damaged));
}

/// A page whose /F2 is a Type 3 font (object 6) with glyphs A (procedure 7) and B (8), each
/// 1000 units wide, its own resources naming itself as /F2. The page paints in red.
fn type3(content: &str, a: &str, b: &str) -> Rendered {
    let font = b"<< /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] /FontBBox [0 0 1000 1000] \
        /CharProcs << /a 7 0 R /b 8 0 R >> /Encoding << /Differences [65 /a /b] >> \
        /FirstChar 65 /LastChar 66 /Widths [1000 1000] /Resources << /Font << /F2 6 0 R >> >> >>";
    let objects =
        vec![HELVETICA.to_vec(), font.to_vec(), stream("", a.as_bytes()), stream("", b.as_bytes())];
    render(
        &document(
            format!("1 0 0 rg {content}").as_bytes(),
            "<< /Font << /F1 5 0 R /F2 6 0 R >> >>",
            &objects,
        ),
        &Options::default(),
    )
}

/// The red channel and the blue channel at page point (x, y).
fn colour_at(r: &Rendered, x: u32, y: u32) -> (u8, u8) {
    let p = r.pixmap.pixel(x, 792 - y).unwrap().0;
    (p[0], p[2])
}

/// An uncoloured (d1) glyph filling its 1000-unit cell: a 1 × 1 text-space square.
const SQUARE: &str = "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";

#[test]
fn type3_glyphs_are_drawn_under_the_font_matrix_and_advance_by_their_widths() {
    // 100 pt: each A is a 100 pt square; the second starts where the first's width ends.
    let r = type3("BT /F2 100 Tf 10 100 Td (AA) Tj ET", SQUARE, "");
    assert!(!r.features.contains(Feature::Text), "{}", r.features);
    for x in [20, 100, 120, 200] {
        assert_eq!(colour_at(&r, x, 150), (255, 0), "red ink at {x}");
    }
    assert_eq!(colour_at(&r, 220, 150), (255, 255), "nothing past the second glyph");
    assert_eq!(colour_at(&r, 50, 220), (255, 255), "nothing above the glyph");
}

#[test]
fn an_uncoloured_glyph_takes_the_shown_colour_and_a_coloured_one_keeps_its_own() {
    // d1: the glyph's own blue is ignored; the page's red shows.
    let uncoloured = type3(
        "BT /F2 100 Tf 10 100 Td (A) Tj ET",
        "1000 0 0 0 1000 1000 d1 0 0 1 rg 0 0 1000 1000 re f",
        "",
    );
    assert_eq!(colour_at(&uncoloured, 50, 150), (255, 0), "red");
    // d0: the glyph's blue shows, and the page's red is back after it.
    let coloured = "1000 0 d0 0 0 1 rg 0 0 1000 1000 re f";
    let r = type3("BT /F2 100 Tf 10 100 Td (B) Tj ET 300 100 50 50 re f", SQUARE, coloured);
    assert_eq!(colour_at(&r, 50, 150), (0, 255), "blue");
    assert_eq!(colour_at(&r, 320, 120), (255, 0), "red again");
}

#[test]
fn an_uncoloured_glyphs_lines_are_the_texts_colour_too() {
    let lines = "1000 0 0 0 1000 1000 d1 1000 w 0 500 m 1000 500 l S";
    let r = type3("0 0 1 RG BT /F2 100 Tf 10 100 Td (A) Tj ET", lines, "");
    assert_eq!(colour_at(&r, 50, 150), (255, 0), "the text's red, not the lines' blue");
    let r = type3(
        "0 0 1 RG BT /F2 100 Tf 10 100 Td (B) Tj ET",
        SQUARE,
        "1000 0 d0 1000 w 0 500 m 1000 500 l S",
    );
    assert_eq!(colour_at(&r, 50, 150), (0, 255), "a coloured one keeps the lines'");
}

#[test]
fn the_pictures_a_type3_font_is_made_of_are_not_grown() {
    // A picture of 10.5 by 10.5 pixels at (10.25, 100.25): its edges are half there, where one on the page
    // is put on whole pixels.
    let picture = "1000 0 0 0 1000 1000 d1 1050 0 0 1050 25 25 cm BI /W 1 /H 1 /IM true ID \0 EI";
    let r = type3("0 g BT /F2 10 Tf 10 100 Td (A) Tj ET", picture, "");
    let edge = r.pixmap.pixel(10, 686).unwrap().0[0];
    assert!((1..255).contains(&edge), "{edge}");
    assert_eq!(r.pixmap.pixel(15, 686).unwrap().0[0], 0);
}

#[test]
fn a_coloured_glyph_inside_an_uncoloured_one_keeps_its_own_colour() {
    // A (d1) shows B (d0, blue) through the font's own resources: B is blue, not the red the
    // outer glyph was shown with.
    // Glyph space is 1000 units a cell: size 1000 fills it.
    let a = "1000 0 0 0 1000 1000 d1 BT /F2 1000 Tf 0 0 Td (B) Tj ET";
    let b = "1000 0 d0 0 0 1 rg 0 0 1000 1000 re f";
    let r = type3("BT /F2 100 Tf 10 100 Td (A) Tj ET", a, b);
    assert_eq!(colour_at(&r, 50, 150), (0, 255), "blue");
}

#[test]
fn a_type3_glyph_showing_itself_stops_and_is_reported() {
    let selfish = "1000 0 d0 0 0 100 100 re f BT /F2 1000 Tf (BB) Tj ET";
    // Black (the ink measure reads the red channel).
    let r = type3("0 g BT /F2 100 Tf 10 100 Td (B) Tj ET", SQUARE, selfish);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    // The outer glyph's square was drawn.
    assert!(ink(&r, 10, 692 - 12, 22, 692) > 0);
    // A glyph procedure that is not a stream, or a code with none, draws nothing.
    let r = type3("BT /F2 100 Tf 10 100 Td (Z) Tj ET", SQUARE, "");
    assert_eq!(ink(&r, 0, 0, 612, 792), 0);
}
