//! Type 1: hand-built, encrypted fonts read as designed, and hostile ones refused or bounded.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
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

const HSBW: &[u8] = &[13];
const RMOVETO: &[u8] = &[21];
const RLINETO: &[u8] = &[5];
const CLOSEPATH: &[u8] = &[9];
const ENDCHAR: &[u8] = &[14];
const CALLSUBR: &[u8] = &[10];
const RETURN: &[u8] = &[11];
const CALLOTHERSUBR: &[u8] = &[12, 16];
const POP: &[u8] = &[12, 17];
const SETCURRENTPOINT: &[u8] = &[12, 33];
const SEAC: &[u8] = &[12, 6];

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
        cs(&[&n(3), &n(1), &n(3), CALLOTHERSUBR, POP, CALLSUBR, RETURN]),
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
    let font = Font::parse(&pfb, None).unwrap();
    assert!(font.outline(font.glyph_by_name(b"A").unwrap(), &mut fuel()).is_ok());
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
        let data = font("StandardEncoding def", &standard_subrs(), &[(".notdef", encrypt(&code, 4330, 4))], false);
        if let Ok(font) = Font::parse(&data, None) {
            std::hint::black_box(font.outline(0, &mut Fuel::new(1 << 12)).is_ok());
        }
    }
}
