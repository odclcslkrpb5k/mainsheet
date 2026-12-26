//! Type 1: hand-built, encrypted fonts read as designed, and hostile ones refused or bounded.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "a test builds small fonts byte by byte"
)]

use mainsheet_font::type1::Font;
use mainsheet_font::{Error, Fuel, Op, Outline, Point};
use proptest::prelude::*;

/// Encrypts `plain` as Type 1 does, after `prefix` bytes of anything (they are dropped).
fn encrypt(plain: &[u8], key: u16, prefix: usize) -> Vec<u8> {
    let mut r = key;
    let mut out = Vec::new();
    for &p in std::iter::repeat_n(&0u8, prefix).chain(plain) {
        let c = p ^ (r >> 8) as u8;
        out.push(c);
        r = u16::from(c).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
    }
    out
}

/// A Type 1 charstring number.
fn n(v: i32) -> Vec<u8> {
    match v {
        -107..=107 => vec![(v + 139) as u8],
        108..=1131 => {
            let w = v - 108;
            vec![(w / 256 + 247) as u8, (w % 256) as u8]
        }
        -1131..=-108 => {
            let w = -v - 108;
            vec![(w / 256 + 251) as u8, (w % 256) as u8]
        }
        _ => {
            let mut o = vec![255];
            o.extend_from_slice(&v.to_be_bytes());
            o
        }
    }
}

fn cs(parts: &[&[u8]]) -> Vec<u8> {
    encrypt(&parts.concat(), 4330, 4)
}

// The charstring operators, by their codes in the Type 1 Font Format (chapter 6 and its table in
// appendix 1): one byte, or 12 then a second byte for the escaped ones.
const HSTEM: &[u8] = &[1];
const VSTEM: &[u8] = &[3];
const VMOVETO: &[u8] = &[4];
const RLINETO: &[u8] = &[5];
const HLINETO: &[u8] = &[6];
const VLINETO: &[u8] = &[7];
const RRCURVETO: &[u8] = &[8];
const CLOSEPATH: &[u8] = &[9];
const CALLSUBR: &[u8] = &[10];
const RETURN: &[u8] = &[11];
const HSBW: &[u8] = &[13];
const ENDCHAR: &[u8] = &[14];
const RMOVETO: &[u8] = &[21];
const HMOVETO: &[u8] = &[22];
const VHCURVETO: &[u8] = &[30];
const HVCURVETO: &[u8] = &[31];
const DOTSECTION: &[u8] = &[12, 0];
const VSTEM3: &[u8] = &[12, 1];
const HSTEM3: &[u8] = &[12, 2];
const SEAC: &[u8] = &[12, 6];
const SBW: &[u8] = &[12, 7];
const DIV: &[u8] = &[12, 12];
const CALLOTHERSUBR: &[u8] = &[12, 16];
const POP: &[u8] = &[12, 17];
const SETCURRENTPOINT: &[u8] = &[12, 33];

/// The matrix a font without a usable `/FontMatrix` gets: 1000 units to the em, the usual
/// Type 1 matrix.
const DEFAULT_MATRIX: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// The standard codes of the glyphs the accent tests compose: `A`, `B` and `acute` in
/// `StandardEncoding` (Type 1 Font Format, appendix 2; PDF 32000 annex D).
const CODE_A: i32 = 65;
const CODE_B: i32 = 66;
const CODE_ACUTE: i32 = 0xC2;

/// A charstring encrypted for `len_iv` (Type 1 Font Format §7.3): `len_iv` bytes of anything
/// first, or, for -1, not encrypted at all (Type 1 Font Format Supplement, `lenIV`).
fn cs_iv(plain: &[u8], len_iv: i32) -> Vec<u8> {
    match usize::try_from(len_iv) {
        Ok(skip) => encrypt(plain, 4330, skip),
        Err(_) => plain.to_vec(),
    }
}

/// How the encrypted part is written.
#[derive(Debug, Clone, Copy)]
enum Hex {
    Binary,
    /// Hex digits; with `Some(seed)`, whitespace and line breaks fall between digits (after the
    /// first four, which say the part is hex) wherever `seed` puts them.
    Digits(Option<u64>),
}

/// A Type 1 font's parts, as `build` writes them.
#[derive(Debug, Clone)]
struct Layout {
    /// The clear text, up to and including `currentfile eexec` and its line end.
    clear: String,
    len_iv: i32,
    /// The words around binary data: `RD ND NP`, or the other spelling `-| |- |`.
    tokens: [&'static str; 3],
    /// Subroutines, already encrypted, with their indices, in the order they are written.
    subrs: Vec<(usize, Vec<u8>)>,
    /// Charstrings, already encrypted, by name.
    charstrings: Vec<(String, Vec<u8>)>,
    hex: Hex,
}

/// The usual words around binary data, and the other spelling fonts use.
const RD_TOKENS: [&str; 3] = ["RD", "ND", "NP"];
const BAR_TOKENS: [&str; 3] = ["-|", "|-", "|"];

/// The clear text: a header, the font matrix if given, the encoding, then `eexec`.
fn clear(matrix: Option<&str>, encoding: &str) -> String {
    let matrix = matrix.map_or_else(String::new, |m| format!("/FontMatrix {m} readonly def\n"));
    format!("%!PS-AdobeFont-1.0: Test\n{matrix}/Encoding {encoding}\ncurrentfile eexec\n")
}

/// The multiplier and increment of Knuth's MMIX linear congruential generator: a cheap,
/// deterministic spread of whitespace for the hex layout.
const LCG_MUL: u64 = 6_364_136_223_846_793_005;
const LCG_INC: u64 = 1_442_695_040_888_963_407;

fn build(l: &Layout) -> Vec<u8> {
    let [rd, nd, np] = l.tokens;
    let count = l.subrs.iter().map(|(i, _)| i + 1).max().unwrap_or(0);
    let mut private =
        format!("dup /Private 8 dict dup begin /lenIV {} def /Subrs {count} array\n", l.len_iv)
            .into_bytes();
    for (i, s) in &l.subrs {
        private.extend_from_slice(format!("dup {i} {} {rd} ", s.len()).as_bytes());
        private.extend_from_slice(s);
        private.extend_from_slice(format!(" {np}\n").as_bytes());
    }
    private.extend_from_slice(
        format!("{nd}\n2 index /CharStrings {} dict dup begin\n", l.charstrings.len()).as_bytes(),
    );
    for (name, s) in &l.charstrings {
        private.extend_from_slice(format!("/{name} {} {rd} ", s.len()).as_bytes());
        private.extend_from_slice(s);
        private.extend_from_slice(format!(" {nd}\n").as_bytes());
    }
    private.extend_from_slice(b"end\nend\nmark currentfile closefile\n");
    let encrypted = encrypt(&private, 55665, 4);
    let mut out = l.clear.clone().into_bytes();
    match l.hex {
        Hex::Binary => out.extend_from_slice(&encrypted),
        Hex::Digits(seed) => {
            let mut r = seed.unwrap_or(0);
            // Either case of digit is hex; an odd seed writes upper case.
            let upper = r % 2 == 1;
            let digits = encrypted.iter().flat_map(|b| {
                if upper { format!("{b:02X}") } else { format!("{b:02x}") }.into_bytes()
            });
            for (i, d) in digits.enumerate() {
                if i >= 4 && seed.is_some() {
                    r = r.wrapping_mul(LCG_MUL).wrapping_add(LCG_INC);
                    // The top three bits: whitespace before half the digits, of four kinds.
                    match r >> 61 {
                        0 => out.push(b' '),
                        1 => out.push(b'\n'),
                        2 => out.extend_from_slice(b"\r\n"),
                        3 => out.push(b'\t'),
                        _ => {}
                    }
                }
                out.push(d);
            }
        }
    }
    out
}

/// A Type 1 font: clear text naming `encoding`, then the private part, encrypted (binary or
/// hex), with `subrs` and named `charstrings`.
fn font(encoding: &str, subrs: &[Vec<u8>], charstrings: &[(&str, Vec<u8>)], hex: bool) -> Vec<u8> {
    let mut clear = format!("%!PS-AdobeFont-1.0: Test\n/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/Encoding {encoding}\ncurrentfile eexec\n").into_bytes();
    let mut private =
        format!("dup /Private 8 dict dup begin /lenIV 4 def /Subrs {} array\n", subrs.len())
            .into_bytes();
    for (i, s) in subrs.iter().enumerate() {
        private.extend_from_slice(format!("dup {i} {} RD ", s.len()).as_bytes());
        private.extend_from_slice(s);
        private.extend_from_slice(b" NP\n");
    }
    private.extend_from_slice(
        format!("ND\n2 index /CharStrings {} dict dup begin\n", charstrings.len()).as_bytes(),
    );
    for (name, s) in charstrings {
        private.extend_from_slice(format!("/{name} {} RD ", s.len()).as_bytes());
        private.extend_from_slice(s);
        private.extend_from_slice(b" ND\n");
    }
    private.extend_from_slice(b"end\nend\nmark currentfile closefile\n");
    let encrypted = encrypt(&private, 55665, 4);
    if hex {
        for b in &encrypted {
            clear.extend_from_slice(format!("{b:02x}").as_bytes());
        }
    } else {
        clear.extend_from_slice(&encrypted);
    }
    clear
}

/// The four standard subroutines (flex and hint replacement), as fonts carry them.
fn standard_subrs() -> Vec<Vec<u8>> {
    vec![
        cs(&[&n(3), &n(0), CALLOTHERSUBR, POP, POP, SETCURRENTPOINT, RETURN]),
        cs(&[&n(0), &n(1), CALLOTHERSUBR, RETURN]),
        cs(&[&n(0), &n(2), CALLOTHERSUBR, RETURN]),
        // 3: hint replacement's subroutine is just `return` (Type 1 Font Format, §8.1).
        cs(&[RETURN]),
        // 4: a line, for a glyph that draws through a subroutine.
        cs(&[&n(0), &n(300), RLINETO, RETURN]),
    ]
}

fn box_glyph() -> Vec<u8> {
    cs(&[
        &n(50),
        &n(600),
        HSBW,
        &n(0),
        &n(0),
        RMOVETO,
        &n(0),
        &n(700),
        RLINETO,
        &n(400),
        &n(0),
        RLINETO,
        &n(0),
        &n(-700),
        RLINETO,
        CLOSEPATH,
        ENDCHAR,
    ])
}

fn acute() -> Vec<u8> {
    cs(&[
        &n(100),
        &n(300),
        HSBW,
        &n(100),
        &n(800),
        RMOVETO,
        &n(100),
        &n(100),
        RLINETO,
        CLOSEPATH,
        ENDCHAR,
    ])
}

fn sample(hex: bool) -> Vec<u8> {
    let sub =
        cs(&[&n(0), &n(400), HSBW, &n(0), &n(0), RMOVETO, &n(4), CALLSUBR, CLOSEPATH, ENDCHAR]);
    // Flex: subr 1 starts it, seven moves each followed by subr 2, subr 0 ends it.
    let mut flex =
        vec![n(0), n(500), HSBW.to_vec(), n(0), n(0), RMOVETO.to_vec(), n(1), CALLSUBR.to_vec()];
    for (dx, dy) in [(100, 0), (50, 50), (50, 0), (50, -50), (50, -50), (50, 0), (50, 50)] {
        flex.extend([n(dx), n(dy), RMOVETO.to_vec(), n(2), CALLSUBR.to_vec()]);
    }
    flex.extend([
        n(50),
        n(400),
        n(0),
        n(0),
        CALLSUBR.to_vec(),
        CLOSEPATH.to_vec(),
        ENDCHAR.to_vec(),
    ]);
    let flex: Vec<&[u8]> = flex.iter().map(Vec::as_slice).collect();
    let accented = cs(&[&n(0), &n(600), HSBW, &n(100), &n(50), &n(0), &n(65), &n(0xC2), SEAC]);
    font(
        "StandardEncoding def",
        &standard_subrs(),
        &[
            (".notdef", cs(&[&n(0), &n(0), HSBW, ENDCHAR])),
            ("A", box_glyph()),
            ("acute", acute()),
            ("B", sub),
            ("F", cs(&flex)),
            ("Aacute", accented),
        ],
        hex,
    )
}

fn points(o: &Outline) -> Vec<Point> {
    o.ops
        .iter()
        .flat_map(|op| match op {
            Op::MoveTo(p) | Op::LineTo(p) => vec![*p],
            Op::QuadTo(a, p) => vec![*a, *p],
            Op::CurveTo(a, b, p) => vec![*a, *b, *p],
            Op::Close => vec![],
        })
        .collect()
}

fn fuel() -> Fuel {
    Fuel::new(1 << 20)
}

/// Whether the reader reads the plain box font as built. The properties below damage or vary
/// fonts like it, and mean nothing if the reader already misreads the plain one; it is worked out
/// once, so a reader that misreads it (and may take long over every font) fails each case at
/// once instead of running out the clock.
fn sample_reads() -> bool {
    static READS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READS.get_or_init(|| {
        let data = build(&box_layout(clear(None, "StandardEncoding def")));
        let Ok(font) = Font::parse(&data, None) else { return false };
        let ops = font.glyph_by_name(b"A").and_then(|a| font.outline(a, &mut fuel()).ok());
        ops.is_some_and(|o| o.ops == box_outline())
    })
}

#[test]
fn an_encrypted_font_reads_in_binary_and_in_hex() {
    for hex in [false, true] {
        let data = sample(hex);
        let font = Font::parse(&data, None).unwrap();
        assert_eq!(font.matrix(), [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
        let a = font.glyph_by_name(b"A").unwrap();
        assert_eq!(font.glyph_by_code(65), Some(a), "StandardEncoding: 65 is A");
        let o = font.outline(a, &mut fuel()).unwrap();
        // hsbw puts the start at the side bearing (50, 0).
        assert_eq!(
            points(&o),
            [
                Point::new(50.0, 0.0),
                Point::new(50.0, 700.0),
                Point::new(450.0, 700.0),
                Point::new(450.0, 0.0)
            ]
        );
        assert_eq!(o.ops.last(), Some(&Op::Close));
    }
}

#[test]
fn subroutines_flex_and_accents() {
    let data = sample(false);
    let font = Font::parse(&data, None).unwrap();
    let b = font.outline(font.glyph_by_name(b"B").unwrap(), &mut fuel()).unwrap();
    assert_eq!(points(&b), [Point::new(0.0, 0.0), Point::new(0.0, 300.0)], "the subroutine's line");
    // Flex: two curves through the six points after the reference.
    let f = font.outline(font.glyph_by_name(b"F").unwrap(), &mut fuel()).unwrap();
    let curves = f.ops.iter().filter(|op| matches!(op, Op::CurveTo(..))).count();
    assert_eq!(curves, 2, "{:?}", f.ops);
    assert_eq!(points(&f).last(), Some(&Point::new(400.0, 0.0)), "ends where the flex ends");
    // seac: the acute over A, its origin moved by (adx − asb, ady) = (50 − 100, 0).
    let composed = font.outline(font.glyph_by_name(b"Aacute").unwrap(), &mut fuel()).unwrap();
    let a = font.outline(font.glyph_by_name(b"A").unwrap(), &mut fuel()).unwrap();
    let acute = font.outline(font.glyph_by_name(b"acute").unwrap(), &mut fuel()).unwrap();
    let expected: Vec<Point> = points(&a)
        .into_iter()
        .chain(points(&acute).into_iter().map(|p| Point::new(p.x - 50.0, p.y)))
        .collect();
    assert_eq!(points(&composed), expected);
}

#[test]
fn a_pfb_file_reads_like_the_plain_one() {
    let plain = sample(false);
    let split = plain.windows(5).position(|w| w == b"eexec").unwrap() + 6;
    let mut pfb = Vec::new();
    for (kind, part) in [(1u8, &plain[..split]), (2u8, &plain[split..])] {
        pfb.extend_from_slice(&[0x80, kind]);
        pfb.extend_from_slice(&(part.len() as u32).to_le_bytes());
        pfb.extend_from_slice(part);
    }
    pfb.extend_from_slice(&[0x80, 3]);
    let reads = |pfb: &[u8], clear: Option<usize>| {
        let font = Font::parse(pfb, clear).unwrap();
        assert!(font.outline(font.glyph_by_name(b"A").unwrap(), &mut fuel()).is_ok());
    };
    reads(&pfb, None);
    // The length of the clear part is found, whatever is said of it.
    reads(&pfb, Some(split + 6));
    reads(&pfb, Some(3));
    // The last segment may promise more than there is.
    let second = 6 + split;
    let len = (plain.len() - split) as u32 + 1000;
    pfb[second + 2..second + 6].copy_from_slice(&len.to_le_bytes());
    reads(&pfb, None);
}

#[test]
fn a_dup_put_encoding_names_its_codes() {
    let data = font(
        "256 array 0 1 255 {1 index exch /.notdef put} for dup 66 /A put readonly def",
        &[],
        &[(".notdef", cs(&[&n(0), &n(0), HSBW, ENDCHAR])), ("A", box_glyph())],
        false,
    );
    let font = Font::parse(&data, None).unwrap();
    assert_eq!(font.glyph_by_code(66), font.glyph_by_name(b"A"));
    assert_eq!(font.glyph_by_code(65), None);
}

#[test]
fn a_long_subroutine_called_often_costs_its_calls_not_its_length() {
    // A 4 MB subroutine that returns at once, called 2,000 times: decrypting it per call was
    // 8 GB of work for 6,000 fuel (minutes); decrypted once at parse, it is the calls alone.
    let mut long = vec![RETURN[0]];
    long.resize(4 << 20, 0);
    let mut glyph = vec![n(0), n(0), HSBW.to_vec()];
    for _ in 0..2000 {
        glyph.extend([n(0), CALLSUBR.to_vec()]);
    }
    glyph.push(ENDCHAR.to_vec());
    let glyph: Vec<&[u8]> = glyph.iter().map(Vec::as_slice).collect();
    let data =
        font("StandardEncoding def", &[encrypt(&long, 4330, 4)], &[("A", cs(&glyph))], false);
    let font_ = Font::parse(&data, None).unwrap();
    #[expect(clippy::disallowed_types, reason = "a test measures its own duration")]
    let started = std::time::Instant::now();
    let outline = font_.outline(font_.glyph_by_name(b"A").unwrap(), &mut fuel());
    assert!(outline.is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn hostile_fonts_are_refused_or_bounded() {
    let notdef = (".notdef", cs(&[&n(0), &n(0), HSBW, ENDCHAR]));
    // A subroutine calling itself.
    let looping = cs(&[&n(0), CALLSUBR, RETURN]);
    let glyph = cs(&[&n(0), &n(0), HSBW, &n(0), CALLSUBR, ENDCHAR]);
    let data = font("StandardEncoding def", &[looping], &[notdef.clone(), ("A", glyph)], false);
    let font_ = Font::parse(&data, None).unwrap();
    assert_eq!(font_.outline(font_.glyph_by_name(b"A").unwrap(), &mut fuel()), Err(Error::TooDeep));
    // A charstring claiming more bytes than follow.
    let mut data = sample(false);
    let at = data.windows(5).position(|w| w == b"eexec").unwrap() + 6;
    let mut private =
        encrypt(b"/lenIV 4 def /CharStrings 1 dict dup begin /A 999999 RD xyz", 55665, 4);
    data.truncate(at);
    data.append(&mut private);
    assert_eq!(Font::parse(&data, None).err(), Some(Error::Malformed));
    // No eexec at all.
    assert_eq!(Font::parse(b"%!PS-AdobeFont just text", None).err(), Some(Error::Malformed));
    // Fuel.
    let data = sample(false);
    let font_ = Font::parse(&data, None).unwrap();
    assert_eq!(
        font_.outline(font_.glyph_by_name(b"A").unwrap(), &mut Fuel::new(3)),
        Err(Error::Exhausted)
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_damaged_font_never_panics(flips in proptest::collection::vec((0usize..4096, any::<u8>()), 1..12), glyph in 0u16..8) {
        prop_assert!(sample_reads(), "the undamaged sample is misread");
        let mut data = sample(false);
        let len = data.len();
        for (at, byte) in flips {
            data[at % len] = byte;
        }
        if let Ok(font) = Font::parse(&data, None) {
            std::hint::black_box(font.outline(glyph, &mut Fuel::new(1 << 14)).is_ok());
        }
    }

    #[test]
    fn any_charstring_never_panics(code in proptest::collection::vec(any::<u8>(), 0..200)) {
        prop_assert!(sample_reads(), "the undamaged sample is misread");
        let data = font("StandardEncoding def", &standard_subrs(), &[(".notdef", encrypt(&code, 4330, 4))], false);
        if let Ok(font) = Font::parse(&data, None) {
            std::hint::black_box(font.outline(0, &mut Fuel::new(1 << 12)).is_ok());
        }
    }
}

/// The box `box_glyph` draws, as an outline.
fn box_outline() -> Vec<Op> {
    vec![
        Op::MoveTo(Point::new(50.0, 0.0)),
        Op::LineTo(Point::new(50.0, 700.0)),
        Op::LineTo(Point::new(450.0, 700.0)),
        Op::LineTo(Point::new(450.0, 0.0)),
        Op::Close,
    ]
}

/// A font of `box_glyph` named A, laid out the usual way, to vary one part of.
fn box_layout(clear: String) -> Layout {
    Layout {
        clear,
        len_iv: 4,
        tokens: RD_TOKENS,
        subrs: Vec::new(),
        charstrings: vec![
            (".notdef".into(), cs(&[&n(0), &n(0), HSBW, ENDCHAR])),
            ("A".into(), box_glyph()),
        ],
        hex: Hex::Binary,
    }
}

fn outline_of(data: &[u8], name: &[u8]) -> Result<Vec<Op>, Error> {
    let font = Font::parse(data, None)?;
    Ok(font.outline(font.glyph_by_name(name).ok_or(Error::Malformed)?, &mut fuel())?.ops)
}

#[test]
fn the_font_matrix_reads_in_either_bracket_and_falls_back_when_unusable() {
    let matrix = |m: Option<&str>| {
        let data = build(&box_layout(clear(m, "StandardEncoding def")));
        Font::parse(&data, None).unwrap().matrix()
    };
    let wanted = [0.002, 0.0, 0.5, 0.002, 10.0, -20.0];
    assert_eq!(matrix(Some("[0.002 0 0.5 0.002 10 -20]")), wanted);
    assert_eq!(matrix(Some("{0.002 0 0.5 0.002 10 -20}")), wanted, "a procedure is read too");
    assert_eq!(matrix(Some("[ 0.002 0 0.5 0.002 10 -20 ]")), wanted);
    assert_eq!(matrix(Some("[0.002 0 0.5 0.002 10]")), DEFAULT_MATRIX, "five numbers");
    assert_eq!(matrix(Some("[1e999 0 0.5 0.002 10 -20]")), DEFAULT_MATRIX, "infinite");
    assert_eq!(matrix(Some("[0.002 0 NaN 0.002 10 -20]")), DEFAULT_MATRIX, "not a number");
    assert_eq!(matrix(None), DEFAULT_MATRIX, "no matrix at all");
}

#[test]
fn a_dup_put_encoding_is_read_between_its_neighbours_and_no_further() {
    // A procedure and `for` before the entries; one entry written `69/E`; after `def`, another
    // array's `dup .. put`, which is not the encoding.
    let encoding = "256 array 0 1 255 {1 index exch /.notdef put} for dup 66 /A put\n\
                    dup 67 /B put dup 69/E put readonly def\n/Other 2 array dup 68 /A put def";
    let mut layout = box_layout(clear(None, encoding));
    layout.charstrings.push(("B".into(), acute()));
    layout.charstrings.push(("E".into(), acute()));
    let data = build(&layout);
    let font = Font::parse(&data, None).unwrap();
    assert_eq!(font.glyph_by_code(66), font.glyph_by_name(b"A"));
    assert_eq!(font.glyph_by_code(67), font.glyph_by_name(b"B"));
    assert_eq!(font.glyph_by_code(69), font.glyph_by_name(b"E"));
    assert!(font.glyph_by_code(66).is_some() && font.glyph_by_code(69).is_some());
    assert_eq!(font.glyph_by_code(68), None, "after the encoding's def");
    assert_eq!(font.glyph_by_code(65), None);
}

/// The words of a `dup .. put` encoding the reader takes, at most: 256 entries of four words
/// with room to spare (five each, plus eight), so a hostile encoding cannot run on.
const ENCODING_WORDS: usize = 256 * 5 + 8;

#[test]
fn a_dup_put_encoding_is_read_up_to_its_bound() {
    // Entries of four words fill the bound but the last; A's entry is the last four words read,
    // B's the four after.
    let filler = "dup 0 /.notdef put\n".repeat(ENCODING_WORDS / 4 - 1);
    let encoding = format!("{filler}dup 66 /A put dup 67 /B put readonly def");
    let mut layout = box_layout(clear(None, &encoding));
    layout.charstrings.push(("B".into(), acute()));
    let data = build(&layout);
    let font = Font::parse(&data, None).unwrap();
    assert_eq!(font.glyph_by_code(66), font.glyph_by_name(b"A"));
    assert!(font.glyph_by_code(66).is_some());
    assert_eq!(font.glyph_by_code(67), None, "beyond the bound");
}

#[test]
fn the_clear_text_length_is_used_in_range_and_ignored_otherwise() {
    let data = build(&box_layout(clear(None, "StandardEncoding def")));
    let clear_len = data.windows(6).position(|w| w == b"eexec\n").unwrap() + 6;
    for given in [None, Some(clear_len), Some(0), Some(data.len()), Some(data.len() + 1)] {
        let font = Font::parse(&data, given).unwrap();
        let ops = font.outline(font.glyph_by_name(b"A").unwrap(), &mut fuel()).unwrap().ops;
        assert_eq!(ops, box_outline(), "Length1 {given:?}");
    }
    // A comment that mentions eexec: searching finds it, so only /Length1 finds the real start.
    let header = "%!PS-AdobeFont-1.0: Test\n% the private part follows eexec\n";
    let tricky =
        build(&box_layout(format!("{header}/Encoding StandardEncoding def\ncurrentfile eexec\n")));
    let clear_len = header.len() + "/Encoding StandardEncoding def\ncurrentfile eexec\n".len();
    assert!(Font::parse(&tricky, None).is_err());
    let font = Font::parse(&tricky, Some(clear_len)).unwrap();
    let ops = font.outline(font.glyph_by_name(b"A").unwrap(), &mut fuel()).unwrap().ops;
    assert_eq!(ops, box_outline());
}

#[test]
fn hex_eexec_reads_with_whitespace_and_line_breaks_between_digits() {
    for seed in [1, 2, 0xDEAD_BEEF, u64::MAX] {
        let mut layout = box_layout(clear(None, "StandardEncoding def"));
        layout.hex = Hex::Digits(Some(seed));
        let data = build(&layout);
        assert!(data.iter().filter(|b| b.is_ascii_whitespace()).count() > 100, "spread out");
        assert_eq!(outline_of(&data, b"A"), Ok(box_outline()), "seed {seed}");
    }
}

#[test]
fn charstrings_decrypt_with_the_stated_len_iv() {
    // The box again, its top edge drawn by subroutine 0.
    let glyph: Vec<u8> = [
        &n(50)[..],
        &n(600),
        HSBW,
        &n(0),
        &n(0),
        RMOVETO,
        &n(0),
        &n(700),
        RLINETO,
        &n(0),
        CALLSUBR,
        &n(0),
        &n(-700),
        RLINETO,
        CLOSEPATH,
        ENDCHAR,
    ]
    .concat();
    let subr = [&n(400)[..], &n(0), RLINETO, RETURN].concat();
    // -1: charstrings not encrypted; 0 and 16: no random bytes, and the most there are.
    for len_iv in [-1, 0, 1, 4, 16] {
        let data = build(&Layout {
            len_iv,
            subrs: vec![(0, cs_iv(&subr, len_iv))],
            charstrings: vec![("A".into(), cs_iv(&glyph, len_iv))],
            ..box_layout(clear(None, "StandardEncoding def"))
        });
        assert_eq!(outline_of(&data, b"A"), Ok(box_outline()), "lenIV {len_iv}");
    }
}

#[test]
fn subroutines_are_found_by_index_whatever_their_order_and_spelling() {
    let line = |dx: i32, dy: i32| cs(&[&n(dx), &n(dy), RLINETO, RETURN]);
    let glyph = cs(&[
        &n(50),
        &n(600),
        HSBW,
        &n(0),
        &n(0),
        RMOVETO,
        &n(0),
        CALLSUBR,
        &n(1),
        CALLSUBR,
        &n(2),
        CALLSUBR,
        CLOSEPATH,
        ENDCHAR,
    ]);
    for tokens in [RD_TOKENS, BAR_TOKENS] {
        let data = build(&Layout {
            tokens,
            subrs: vec![(2, line(0, -700)), (0, line(0, 700)), (1, line(400, 0))],
            charstrings: vec![("A".into(), glyph.clone())],
            ..box_layout(clear(None, "StandardEncoding def"))
        });
        assert_eq!(outline_of(&data, b"A"), Ok(box_outline()), "{tokens:?}");
    }
}

fn seac(asb: i32, adx: i32, ady: i32, base: i32, accent: i32) -> Vec<u8> {
    cs(&[&n(0), &n(600), HSBW, &n(asb), &n(adx), &n(ady), &n(base), &n(accent), SEAC])
}

#[test]
fn an_accent_inside_an_accent_is_refused() {
    let notdef = (".notdef", cs(&[&n(0), &n(0), HSBW, ENDCHAR]));
    let data = font(
        "StandardEncoding def",
        &[],
        &[
            notdef,
            ("A", box_glyph()),
            ("acute", acute()),
            // B is itself composed, and C puts an accent over B.
            ("B", seac(100, 50, 0, CODE_A, CODE_ACUTE)),
            ("C", seac(100, 50, 0, CODE_B, CODE_ACUTE)),
        ],
        false,
    );
    assert!(outline_of(&data, b"B").is_ok_and(|ops| ops.len() > 5));
    assert_eq!(outline_of(&data, b"C"), Err(Error::TooDeep));
}

#[test]
fn an_accent_is_moved_whole_flex_included() {
    // The accent in its own space: a line, a curve, a flex, a line.
    let mut accent = vec![n(100), n(300), HSBW.to_vec(), n(100), n(800), RMOVETO.to_vec()];
    accent.extend([n(50), n(60), RLINETO.to_vec()]);
    accent.extend([n(10), n(20), n(30), n(40), n(50), n(60), RRCURVETO.to_vec()]);
    accent.extend([n(1), CALLSUBR.to_vec()]);
    for (dx, dy) in [(10, 0), (20, 10), (20, 10), (20, 0), (20, -10), (20, -10), (20, 0)] {
        accent.extend([n(dx), n(dy), RMOVETO.to_vec(), n(2), CALLSUBR.to_vec()]);
    }
    accent.extend([n(50), n(470), n(980), n(0), CALLSUBR.to_vec()]);
    accent.extend([n(0), n(-100), RLINETO.to_vec(), CLOSEPATH.to_vec(), ENDCHAR.to_vec()]);
    let accent: Vec<&[u8]> = accent.iter().map(Vec::as_slice).collect();
    let data = font(
        "StandardEncoding def",
        &standard_subrs(),
        &[
            (".notdef", cs(&[&n(0), &n(0), HSBW, ENDCHAR])),
            ("A", box_glyph()),
            ("acute", cs(&accent)),
            // The accent's origin goes to (adx − asb, ady) = (130 − 100, 70).
            ("Aacute", seac(100, 130, 70, CODE_A, CODE_ACUTE)),
        ],
        false,
    );
    let p = Point::new;
    let accent_ops = |dx: f64, dy: f64| {
        let q = |x: f64, y: f64| p(x + dx, y + dy);
        vec![
            Op::MoveTo(q(200.0, 800.0)),
            Op::LineTo(q(250.0, 860.0)),
            Op::CurveTo(q(260.0, 880.0), q(290.0, 920.0), q(340.0, 980.0)),
            Op::CurveTo(q(370.0, 990.0), q(390.0, 1000.0), q(410.0, 1000.0)),
            Op::CurveTo(q(430.0, 990.0), q(450.0, 980.0), q(470.0, 980.0)),
            Op::LineTo(q(470.0, 880.0)),
            Op::Close,
        ]
    };
    assert_eq!(outline_of(&data, b"acute"), Ok(accent_ops(0.0, 0.0)));
    let mut composed = box_outline();
    composed.extend(accent_ops(30.0, 70.0));
    assert_eq!(outline_of(&data, b"Aacute"), Ok(composed));
}

/// A glyph that calls subroutine 0 of a chain `depth` long, the last drawing a line.
fn nested(depth: usize) -> Vec<u8> {
    let mut subrs: Vec<Vec<u8>> =
        (1..depth).map(|i| cs(&[&n(i as i32), CALLSUBR, RETURN])).collect();
    subrs.push(cs(&[&n(0), &n(300), RLINETO, RETURN]));
    let glyph = cs(&[&n(0), &n(400), HSBW, &n(0), &n(0), RMOVETO, &n(0), CALLSUBR, ENDCHAR]);
    font("StandardEncoding def", &subrs, &[("A", glyph)], false)
}

/// Type 1 Font Format §6.5: subroutines nest at most ten deep.
const SUBR_NESTING: usize = 10;

#[test]
fn subroutines_nest_ten_deep_and_no_deeper() {
    let line =
        vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::LineTo(Point::new(0.0, 300.0)), Op::Close];
    assert_eq!(outline_of(&nested(SUBR_NESTING), b"A"), Ok(line));
    assert_eq!(outline_of(&nested(SUBR_NESTING + 1), b"A"), Err(Error::TooDeep));
}

#[test]
fn endchar_in_a_subroutine_ends_the_glyph() {
    let subr = cs(&[&n(0), &n(300), RLINETO, ENDCHAR]);
    // What follows the call is never reached.
    let glyph = cs(&[
        &n(0),
        &n(400),
        HSBW,
        &n(0),
        &n(0),
        RMOVETO,
        &n(0),
        CALLSUBR,
        &n(300),
        &n(0),
        RLINETO,
        ENDCHAR,
    ]);
    let data = font("StandardEncoding def", &[subr], &[("A", glyph)], false);
    let line =
        vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::LineTo(Point::new(0.0, 300.0)), Op::Close];
    assert_eq!(outline_of(&data, b"A"), Ok(line));
}

#[test]
fn a_charstring_without_endchar_keeps_what_it_drew() {
    let glyph = cs(&[&n(0), &n(400), HSBW, &n(0), &n(0), RMOVETO, &n(0), &n(300), RLINETO]);
    let data = font("StandardEncoding def", &[], &[("A", glyph)], false);
    let line =
        vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::LineTo(Point::new(0.0, 300.0)), Op::Close];
    assert_eq!(outline_of(&data, b"A"), Ok(line));
}

// An independent charstring encoder, from the Type 1 Font Format (chapter 6, the charstring
// operators; chapter 8, flex and hint replacement through the standard OtherSubrs). It writes a
// generated path through every operator and number form, and works out alongside the outline
// the spec says the charstring draws.

/// A charstring number `k / d`: `d` is 1 (a plain integer) or a power of two (written
/// `k d div`), so every coordinate the test adds up is exact in an f64.
#[derive(Debug, Clone, Copy)]
struct Num {
    k: i32,
    d: i32,
    /// Chooses among the encodings that can hold `k` (low nibble) and `d` (high nibble).
    form: u8,
}

/// The denominators `Num` uses: powers of two, so sums stay exact.
const DENOMINATORS: [i32; 5] = [1, 2, 4, 8, 16];

impl Num {
    fn value(self) -> f64 {
        f64::from(self.k) / f64::from(self.d)
    }

    /// `v`, a multiple of 1/16 that fits, with the smallest denominator.
    fn of(v: f64, form: u8) -> Self {
        let d = DENOMINATORS.into_iter().find(|&d| (v * f64::from(d)).fract() == 0.0).unwrap_or(16);
        Self { k: (v * f64::from(d)) as i32, d, form }
    }

    fn write(self, out: &mut Vec<u8>) {
        int(self.k, self.form & 0xF, out);
        if self.d != 1 {
            int(self.d, self.form >> 4, out);
            out.extend_from_slice(DIV);
        }
    }
}

/// Type 1 Font Format §6.2: an integer in one of the forms that can hold it, chosen by `pick`.
/// 32 to 246 is −107 to 107; 247 to 250 and a byte, 108 to 1131; 251 to 254 and a byte, −108
/// to −1131; 255 and four bytes, any 32-bit two's complement value.
fn int(v: i32, pick: u8, out: &mut Vec<u8>) {
    let mut forms = Vec::new();
    if (-107..=107).contains(&v) {
        forms.push(vec![(v + 139) as u8]);
    }
    if (108..=1131).contains(&v) {
        let w = v - 108;
        forms.push(vec![(247 + w / 256) as u8, (w % 256) as u8]);
    }
    if (-1131..=-108).contains(&v) {
        let w = -v - 108;
        forms.push(vec![(251 + w / 256) as u8, (w % 256) as u8]);
    }
    let mut long = vec![255];
    long.extend_from_slice(&v.to_be_bytes());
    forms.push(long);
    if let Some(chosen) = forms.get(usize::from(pick) % forms.len()) {
        out.extend_from_slice(chosen);
    }
}

#[derive(Debug, Clone)]
enum Hint {
    HStem(Num, Num),
    VStem(Num, Num),
    Dotsection,
    HStem3([Num; 6]),
    VStem3([Num; 6]),
    /// Hint replacement (§8.1) with one of the two hint subroutines.
    Replace(bool),
}

#[derive(Debug, Clone)]
enum Seg {
    /// rlineto; hlineto (dy unused); vlineto (dx unused). `via_subr` draws it in a subroutine.
    Line { form: u8, dx: Num, dy: Num, via_subr: bool },
    /// rrcurveto; vhcurveto (dx1 and dy3 unused); hvcurveto (dy1 and dx3 unused).
    Curve { form: u8, d: [Num; 6] },
    /// Flex (§8.3): a reference point, then the two curves' six points, each a relative move.
    Flex { moves: [(Num, Num); 7], height: Num },
}

#[derive(Debug, Clone)]
struct Subpath {
    /// rmoveto; hmoveto (dy unused); vmoveto (dx unused).
    form: u8,
    dx: Num,
    dy: Num,
    segs: Vec<(Option<Hint>, Seg)>,
    close: bool,
}

#[derive(Debug, Clone)]
struct Glyph {
    sbx: Num,
    /// With a vertical side bearing, `sbw`; without, `hsbw`.
    sby: Option<Num>,
    wx: Num,
    hint: Option<Hint>,
    subpaths: Vec<Subpath>,
}

/// The subroutines the generated glyphs call by number: the four §8.4 asks for (flex end, flex
/// start, flex point, hint replacement's placeholder), then two of hints for replacement.
fn spec_subrs() -> Vec<Vec<u8>> {
    let w = |parts: &[&[u8]]| parts.concat();
    vec![
        w(&[&n(3), &n(0), CALLOTHERSUBR, POP, POP, SETCURRENTPOINT, RETURN]),
        w(&[&n(0), &n(1), CALLOTHERSUBR, RETURN]),
        w(&[&n(0), &n(2), CALLOTHERSUBR, RETURN]),
        w(&[RETURN]),
        w(&[&n(10), &n(20), HSTEM, &n(30), &n(40), VSTEM, RETURN]),
        w(&[&n(0), &n(10), &n(50), &n(10), &n(100), &n(10), HSTEM3, DOTSECTION, RETURN]),
    ]
}

/// The charstring being written, its extra subroutines, and the outline the spec says it draws.
#[derive(Debug, Default)]
struct Writer {
    code: Vec<u8>,
    subrs: Vec<Vec<u8>>,
    expected: Vec<Op>,
    x: f64,
    y: f64,
}

impl Writer {
    fn here(&self) -> Point {
        Point::new(self.x, self.y)
    }

    fn nums(&mut self, nums: &[Num]) {
        for v in nums {
            v.write(&mut self.code);
        }
    }

    fn hint(&mut self, h: &Hint) {
        match h {
            Hint::HStem(a, b) => {
                self.nums(&[*a, *b]);
                self.code.extend_from_slice(HSTEM);
            }
            Hint::VStem(a, b) => {
                self.nums(&[*a, *b]);
                self.code.extend_from_slice(VSTEM);
            }
            Hint::Dotsection => self.code.extend_from_slice(DOTSECTION),
            Hint::HStem3(v) => {
                self.nums(v);
                self.code.extend_from_slice(HSTEM3);
            }
            Hint::VStem3(v) => {
                self.nums(v);
                self.code.extend_from_slice(VSTEM3);
            }
            Hint::Replace(second) => {
                // `subr# 1 3 callothersubr pop callsubr`
                let subr = if *second { 5 } else { 4 };
                for part in [n(subr), n(1), n(3), CALLOTHERSUBR.to_vec(), POP.to_vec()] {
                    self.code.extend_from_slice(&part);
                }
                self.code.extend_from_slice(CALLSUBR);
            }
        }
    }

    fn glyph(g: &Glyph) -> Self {
        let mut w = Self::default();
        if let Some(sby) = g.sby {
            w.nums(&[g.sbx, sby, g.wx, g.wx]);
            w.code.extend_from_slice(SBW);
            w.y = sby.value();
        } else {
            w.nums(&[g.sbx, g.wx]);
            w.code.extend_from_slice(HSBW);
        }
        w.x = g.sbx.value();
        if let Some(h) = &g.hint {
            w.hint(h);
        }
        for s in &g.subpaths {
            w.subpath(s);
        }
        w.code.extend_from_slice(ENDCHAR);
        w
    }

    fn subpath(&mut self, s: &Subpath) {
        let (dx, dy) = match s.form % 3 {
            0 => {
                self.nums(&[s.dx, s.dy]);
                self.code.extend_from_slice(RMOVETO);
                (s.dx.value(), s.dy.value())
            }
            1 => {
                self.nums(&[s.dx]);
                self.code.extend_from_slice(HMOVETO);
                (s.dx.value(), 0.0)
            }
            _ => {
                self.nums(&[s.dy]);
                self.code.extend_from_slice(VMOVETO);
                (0.0, s.dy.value())
            }
        };
        self.x += dx;
        self.y += dy;
        self.expected.push(Op::MoveTo(self.here()));
        for (hint, seg) in &s.segs {
            if let Some(h) = hint {
                self.hint(h);
            }
            self.seg(seg);
        }
        if s.close {
            self.code.extend_from_slice(CLOSEPATH);
        }
        // Closed by closepath, or by the next moveto or endchar: an outline's subpaths close.
        self.expected.push(Op::Close);
    }

    fn seg(&mut self, seg: &Seg) {
        match seg {
            Seg::Line { form, dx, dy, via_subr } => {
                let mut bytes = Vec::new();
                let (ddx, ddy) = match form % 3 {
                    0 => {
                        dx.write(&mut bytes);
                        dy.write(&mut bytes);
                        bytes.extend_from_slice(RLINETO);
                        (dx.value(), dy.value())
                    }
                    1 => {
                        dx.write(&mut bytes);
                        bytes.extend_from_slice(HLINETO);
                        (dx.value(), 0.0)
                    }
                    _ => {
                        dy.write(&mut bytes);
                        bytes.extend_from_slice(VLINETO);
                        (0.0, dy.value())
                    }
                };
                if *via_subr {
                    bytes.extend_from_slice(RETURN);
                    let index = spec_subrs().len() + self.subrs.len();
                    self.subrs.push(bytes);
                    int(index as i32, dx.form, &mut self.code);
                    self.code.extend_from_slice(CALLSUBR);
                } else {
                    self.code.extend_from_slice(&bytes);
                }
                self.x += ddx;
                self.y += ddy;
                self.expected.push(Op::LineTo(self.here()));
            }
            Seg::Curve { form, d } => {
                let [dx1, dy1, dx2, dy2, dx3, dy3] = *d;
                let zero = Num { k: 0, d: 1, form: 0 };
                let used = match form % 3 {
                    0 => {
                        self.nums(d);
                        self.code.extend_from_slice(RRCURVETO);
                        *d
                    }
                    1 => {
                        self.nums(&[dy1, dx2, dy2, dx3]);
                        self.code.extend_from_slice(VHCURVETO);
                        [zero, dy1, dx2, dy2, dx3, zero]
                    }
                    _ => {
                        self.nums(&[dx1, dx2, dy2, dy3]);
                        self.code.extend_from_slice(HVCURVETO);
                        [dx1, zero, dx2, dy2, zero, dy3]
                    }
                };
                let mut points = used.as_chunks::<2>().0.iter().map(|&[a, b]| {
                    self.x += a.value();
                    self.y += b.value();
                    Point::new(self.x, self.y)
                });
                let (Some(c1), Some(c2), Some(p)) = (points.next(), points.next(), points.next())
                else {
                    return;
                };
                self.expected.push(Op::CurveTo(c1, c2, p));
            }
            Seg::Flex { moves, height } => {
                self.code.extend_from_slice(&[n(1), CALLSUBR.to_vec()].concat());
                let mut points = Vec::new();
                for (dx, dy) in moves {
                    self.nums(&[*dx, *dy]);
                    self.code
                        .extend_from_slice(&[RMOVETO.to_vec(), n(2), CALLSUBR.to_vec()].concat());
                    self.x += dx.value();
                    self.y += dy.value();
                    points.push(self.here());
                }
                // The end point again, absolute, for `pop pop setcurrentpoint`.
                let end = [Num::of(self.x, height.form), Num::of(self.y, height.form >> 1)];
                self.nums(&[*height, end[0], end[1]]);
                self.code.extend_from_slice(&[n(0), CALLSUBR.to_vec()].concat());
                if let [_, c1, c2, p1, c3, c4, p2] = points.as_slice() {
                    self.expected.push(Op::CurveTo(*c1, *c2, *p1));
                    self.expected.push(Op::CurveTo(*c3, *c4, *p2));
                }
            }
        }
    }
}

fn num() -> BoxedStrategy<Num> {
    let k = prop_oneof![-107..=107i32, 108..=1131i32, -1131..=-108i32, -100_000..=100_000i32];
    let d = prop_oneof![3 => Just(1), 1 => Just(2), 1 => Just(4), 1 => Just(8), 1 => Just(16)];
    (k, d, any::<u8>()).prop_map(|(k, d, form)| Num { k, d, form }).boxed()
}

fn hint() -> BoxedStrategy<Hint> {
    prop_oneof![
        (num(), num()).prop_map(|(a, b)| Hint::HStem(a, b)),
        (num(), num()).prop_map(|(a, b)| Hint::VStem(a, b)),
        Just(Hint::Dotsection),
        proptest::array::uniform6(num()).prop_map(Hint::HStem3),
        proptest::array::uniform6(num()).prop_map(Hint::VStem3),
        any::<bool>().prop_map(Hint::Replace),
    ]
    .boxed()
}

fn seg() -> BoxedStrategy<Seg> {
    prop_oneof![
        3 => (0u8..3, num(), num(), any::<bool>())
            .prop_map(|(form, dx, dy, via_subr)| Seg::Line { form, dx, dy, via_subr }),
        3 => (0u8..3, proptest::array::uniform6(num())).prop_map(|(form, d)| Seg::Curve { form, d }),
        1 => (proptest::array::uniform7((num(), num())), num())
            .prop_map(|(moves, height)| Seg::Flex { moves, height }),
    ]
    .boxed()
}

fn subpath() -> BoxedStrategy<Subpath> {
    (
        0u8..3,
        num(),
        num(),
        proptest::collection::vec((proptest::option::of(hint()), seg()), 0..6),
        any::<bool>(),
    )
        .prop_map(|(form, dx, dy, segs, close)| Subpath { form, dx, dy, segs, close })
        .boxed()
}

fn glyph() -> BoxedStrategy<Glyph> {
    (
        num(),
        proptest::option::of(num()),
        num(),
        proptest::option::of(hint()),
        proptest::collection::vec(subpath(), 1..5),
    )
        .prop_map(|(sbx, sby, wx, hint, subpaths)| Glyph { sbx, sby, wx, hint, subpaths })
        .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The reader's outline is exactly the one the spec gives for any path, written through
    /// any operator and number form, in a font of any lenIV, subroutine order and eexec form.
    #[test]
    fn an_independently_encoded_glyph_draws_exactly(
        g in glyph(),
        len_iv in prop_oneof![Just(-1), Just(0), Just(1), Just(4), Just(16)],
        order in any::<u64>(),
        hex in prop_oneof![Just(Hex::Binary), Just(Hex::Digits(None)), any::<u64>().prop_map(|s| Hex::Digits(Some(s)))],
    ) {
        prop_assert!(sample_reads(), "the undamaged sample is misread");
        let w = Writer::glyph(&g);
        let mut subrs: Vec<(usize, Vec<u8>)> = spec_subrs()
            .into_iter()
            .chain(w.subrs)
            .enumerate()
            .map(|(i, s)| (i, cs_iv(&s, len_iv)))
            .collect();
        // Written in an order of `order`'s choosing, not by index.
        subrs.sort_by_key(|(i, _)| (*i as u64).wrapping_mul(order | 1).rotate_left(17));
        let data = build(&Layout {
            len_iv,
            subrs,
            charstrings: vec![
                (".notdef".into(), cs_iv(&[&n(0)[..], &n(0), HSBW, ENDCHAR].concat(), len_iv)),
                ("g".into(), cs_iv(&w.code, len_iv)),
            ],
            hex,
            ..box_layout(clear(None, "StandardEncoding def"))
        });
        prop_assert_eq!(outline_of(&data, b"g"), Ok(w.expected));
    }
}

/// A two-master font (light, bold), three quarters light. Its A takes its side bearing, 0 and its
/// advance from `blend`, whose last value `pop` has left to take, and is a box 100 wide and 700
/// high, 100 higher in bold.
fn two_masters(blend: &[u8]) -> Vec<u8> {
    let a = cs(&[
        blend,
        POP,
        POP,
        &n(0),
        SBW,
        &n(0),
        &n(0),
        RMOVETO,
        &n(100),
        HLINETO,
        &n(700),
        &n(100),
        &n(2),
        &n(14),
        CALLOTHERSUBR,
        POP,
        VLINETO,
        &n(-100),
        HLINETO,
        CLOSEPATH,
        ENDCHAR,
    ]);
    font(
        "StandardEncoding def /WeightVector [0.75 0.25 ] def",
        &[],
        &[(".notdef", cs(&[ENDCHAR])), ("A", a)],
        false,
    )
}

#[test]
fn a_multiple_master_font_blends_its_designs() {
    // Three values at once: a side bearing of 10 (20 more in bold), its height 0, and an advance
    // of 500 (200 more in bold).
    let three =
        [&n(10)[..], &n(0), &n(500), &n(20), &n(0), &n(200), &n(6), &n(16), CALLOTHERSUBR, POP]
            .concat();
    let font = Font::parse(&two_masters(&three), None).unwrap();
    assert_eq!(font.weights(), [0.75, 0.25]);
    let a = font.glyph_by_name(b"A").unwrap();
    assert_eq!(font.advance(a, &mut fuel()), Ok(550.0));
    assert_eq!(font.advance_at(a, &[0.0, 1.0], &mut fuel()), Ok(700.0));
    let height = |weights: &[f64]| {
        let outline = font.outline_at(a, weights, &mut fuel()).unwrap();
        let p = points(&outline);
        (p[0].x, p.iter().map(|p| p.y).fold(0.0, f64::max))
    };
    assert_eq!(height(&[0.75, 0.25]), (15.0, 725.0));
    assert_eq!(height(&[1.0, 0.0]), (10.0, 700.0));
    // Deltas that are not one a value and master are refused, not read past.
    let short = [&n(10)[..], &n(0), &n(500), &n(20), &n(4), &n(16), CALLOTHERSUBR, POP].concat();
    let font = Font::parse(&two_masters(&short), None).unwrap();
    assert_eq!(font.outline(a, &mut fuel()), Err(Error::Malformed));
}

#[test]
fn an_advance_is_read_without_drawing_the_glyph() {
    let font = Font::parse(&sample(false), None).unwrap();
    let a = font.glyph_by_name(b"A").unwrap();
    assert!(font.advance(a, &mut Fuel::new(4)).unwrap() > 0.0, "hsbw is a glyph's first operator");
}
