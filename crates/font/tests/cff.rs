//! CFF: hand-built fonts read as designed, and hostile ones refused or bounded.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "a test builds small fonts byte by byte"
)]

use mainsheet_font::cff::Font;
use mainsheet_font::{Error, Fuel, Op, Outline, Point};
use proptest::prelude::*;

// Standard-string SIDs (Adobe TN #5176, Appendix A).
const SID_A: u16 = 34;
const SID_B: u16 = 35;
const SID_ACUTE: u16 = 125;

/// An INDEX with four-byte offsets.
fn index(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (objects.len() as u16).to_be_bytes().to_vec();
    if objects.is_empty() {
        return out;
    }
    out.push(4);
    let mut offset = 1u32;
    out.extend_from_slice(&offset.to_be_bytes());
    for o in objects {
        offset += o.len() as u32;
        out.extend_from_slice(&offset.to_be_bytes());
    }
    for o in objects {
        out.extend_from_slice(o);
    }
    out
}

/// A DICT integer, always five bytes (operator 29), so sizes are known before offsets.
fn int(v: i32) -> Vec<u8> {
    let mut out = vec![29];
    out.extend_from_slice(&v.to_be_bytes());
    out
}

/// A charstring number (operator 28: a 16-bit integer).
fn n(v: i16) -> Vec<u8> {
    let mut out = vec![28];
    out.extend_from_slice(&v.to_be_bytes());
    out
}

/// A charstring: numbers and operators.
fn cs(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const RMOVETO: &[u8] = &[21];
const RLINETO: &[u8] = &[5];
const RRCURVETO: &[u8] = &[8];
const CALLSUBR: &[u8] = &[10];
const CALLGSUBR: &[u8] = &[29];
const RETURN: &[u8] = &[11];
const ENDCHAR: &[u8] = &[14];

/// A CFF font: `glyphs` charstrings (glyph 0 is .notdef), named by `sids` (glyphs 1 on),
/// with local and global subroutines.
fn font(glyphs: &[Vec<u8>], sids: &[u16], subrs: &[Vec<u8>], gsubrs: &[Vec<u8>]) -> Vec<u8> {
    let header = vec![1, 0, 4, 4];
    let names = index(&[b"Test".to_vec()]);
    let strings = index(&[]);
    let globals = index(gsubrs);
    let charstrings = index(glyphs);
    let local = index(subrs);
    // Private DICT: Subrs (19) at its own size (it is followed by the local INDEX).
    let private_size = 6;
    let private = [int(private_size), vec![19]].concat();
    assert_eq!(private.len(), private_size as usize);
    let mut charset = vec![0u8];
    for sid in sids {
        charset.extend_from_slice(&sid.to_be_bytes());
    }
    // Top DICT: CharStrings (17), Private (18) size and offset, charset (15).
    let top_len = 5 + 1 + 5 + 5 + 1 + 5 + 1;
    let top_index_len = 2 + 1 + 8 + top_len;
    let start = header.len() + names.len() + top_index_len + strings.len() + globals.len();
    let charstrings_at = start;
    let private_at = charstrings_at + charstrings.len();
    let charset_at = private_at + private.len() + local.len();
    let top = [
        int(charstrings_at as i32),
        vec![17],
        int(private.len() as i32),
        int(private_at as i32),
        vec![18],
        int(charset_at as i32),
        vec![15],
    ]
    .concat();
    assert_eq!(top.len(), top_len);
    let tops = index(&[top]);
    assert_eq!(tops.len(), top_index_len);
    [header, names, tops, strings, globals, charstrings, private, local, charset].concat()
}

/// .notdef, a box named A (with a width first), B drawn by subroutines, and an acute accent.
fn sample() -> Vec<u8> {
    let notdef = cs(&[ENDCHAR]);
    let a = cs(&[
        &n(600),
        &n(100),
        &n(0),
        RMOVETO,
        &n(0),
        &n(700),
        &n(500),
        &n(0),
        &n(0),
        &n(-700),
        RLINETO,
        ENDCHAR,
    ]);
    // B: a local subroutine draws a line, a global one a curve.
    let b = cs(&[&n(0), &n(0), RMOVETO, &n(-107), CALLSUBR, &n(-107), CALLGSUBR, ENDCHAR]);
    let acute = cs(&[
        &n(200),
        &n(800),
        RMOVETO,
        &n(100),
        &n(100),
        RLINETO,
        &n(-50),
        &n(0),
        RLINETO,
        ENDCHAR,
    ]);
    let subr = cs(&[&n(0), &n(300), RLINETO, RETURN]);
    let gsubr = cs(&[&n(100), &n(0), &n(100), &n(-100), &n(0), &n(-100), RRCURVETO, RETURN]);
    font(&[notdef, a, b, acute], &[SID_A, SID_B, SID_ACUTE], &[subr], &[gsubr])
}

fn fuel() -> Fuel {
    Fuel::new(1 << 20)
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

#[test]
fn a_hand_built_font_reads() {
    let data = sample();
    let font = Font::parse(&data).unwrap();
    assert!(!font.is_cid());
    assert_eq!(font.glyph_count(), 4);
    assert_eq!(font.matrix(), [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    assert_eq!(font.glyph_by_name(b"A"), Some(1));
    assert_eq!(font.glyph_by_name(b"acute"), Some(3));
    assert_eq!(font.glyph_by_name(b"Z"), None);
    // The built-in encoding is Standard: code 65 is A.
    assert_eq!(font.glyph_by_code(65), Some(1));
    let a = font.outline(1, &mut fuel()).unwrap();
    assert_eq!(
        points(&a),
        [
            Point::new(100.0, 0.0),
            Point::new(100.0, 700.0),
            Point::new(600.0, 700.0),
            Point::new(600.0, 0.0)
        ]
    );
    assert_eq!(a.ops.last(), Some(&Op::Close), "the width (600) was taken as a width, not a move");
}

#[test]
fn subroutines_local_and_global_draw_their_parts() {
    let data = sample();
    let font = Font::parse(&data).unwrap();
    let b = font.outline(2, &mut fuel()).unwrap();
    let p = points(&b);
    assert_eq!(p.first(), Some(&Point::new(0.0, 0.0)));
    assert_eq!(p.get(1), Some(&Point::new(0.0, 300.0)), "the local subroutine's line");
    assert_eq!(
        p.last(),
        Some(&Point::new(200.0, 100.0)),
        "the global subroutine's curve ends here"
    );
}

#[test]
fn an_accented_glyph_is_composed_from_two() {
    // endchar with four arguments: the acute (Standard code 0xC2) over A (65), moved by (50, 0).
    let notdef = cs(&[ENDCHAR]);
    let base = sample();
    let parsed = Font::parse(&base).unwrap();
    let a = parsed.outline(1, &mut fuel()).unwrap();
    let acute = parsed.outline(3, &mut fuel()).unwrap();
    let composed_cs = cs(&[&n(50), &n(0), &n(65), &n(0xC2), ENDCHAR]);
    let a_cs = cs(&[
        &n(100),
        &n(0),
        RMOVETO,
        &n(0),
        &n(700),
        &n(500),
        &n(0),
        &n(0),
        &n(-700),
        RLINETO,
        ENDCHAR,
    ]);
    let acute_cs = cs(&[
        &n(200),
        &n(800),
        RMOVETO,
        &n(100),
        &n(100),
        RLINETO,
        &n(-50),
        &n(0),
        RLINETO,
        ENDCHAR,
    ]);
    let data = font(&[notdef, a_cs, acute_cs, composed_cs], &[SID_A, SID_ACUTE, 171], &[], &[]);
    let font = Font::parse(&data).unwrap();
    let composed = font.outline(3, &mut fuel()).unwrap();
    let expected: Vec<Point> = points(&a)
        .into_iter()
        .chain(points(&acute).into_iter().map(|p| Point::new(p.x + 50.0, p.y)))
        .collect();
    assert_eq!(points(&composed), expected);
}

#[test]
fn recursion_and_overflow_are_refused() {
    let notdef = cs(&[ENDCHAR]);
    // A subroutine that calls itself.
    let looping = cs(&[&n(-107), CALLSUBR, RETURN]);
    let glyph = cs(&[&n(-107), CALLSUBR, ENDCHAR]);
    let data = font(&[notdef.clone(), glyph], &[SID_A], &[looping], &[]);
    assert_eq!(Font::parse(&data).unwrap().outline(1, &mut fuel()), Err(Error::TooDeep));
    // More than 48 arguments.
    let many: Vec<u8> = (0..49).flat_map(|_| n(1)).chain([14]).collect();
    let data = font(&[notdef.clone(), many], &[SID_A], &[], &[]);
    assert_eq!(Font::parse(&data).unwrap().outline(1, &mut fuel()), Err(Error::Malformed));
    // A subroutine number past the INDEX.
    let glyph = cs(&[&n(500), CALLSUBR, ENDCHAR]);
    let data = font(&[notdef.clone(), glyph], &[SID_A], &[], &[]);
    assert_eq!(Font::parse(&data).unwrap().outline(1, &mut fuel()), Err(Error::Malformed));
    // Fuel.
    let data = sample();
    assert_eq!(Font::parse(&data).unwrap().outline(1, &mut Fuel::new(3)), Err(Error::Exhausted));
}

#[test]
fn damaged_structures_are_refused() {
    let data = sample();
    assert!(Font::parse(&data[..40]).is_err(), "truncated");
    let mut bad = data.clone();
    bad[0] = 2;
    assert_eq!(Font::parse(&bad).err(), Some(Error::Unsupported), "a major version 2");
    // An INDEX whose offsets go backwards.
    let mut back = vec![1, 0, 4, 4];
    back.extend_from_slice(&[0, 2, 1, 1, 5, 3]);
    assert!(Font::parse(&back).is_err());
    // An INDEX claiming 65535 objects in a few bytes.
    let mut huge = vec![1, 0, 4, 4];
    huge.extend_from_slice(&[0xff, 0xff, 4, 0, 0, 0, 1]);
    assert_eq!(Font::parse(&huge).err(), Some(Error::Truncated));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_damaged_font_never_panics(flips in proptest::collection::vec((0usize..4096, any::<u8>()), 1..12), gid in 0u16..6) {
        let mut data = sample();
        let len = data.len();
        for (at, byte) in flips {
            data[at % len] = byte;
        }
        if let Ok(font) = Font::parse(&data) {
            std::hint::black_box(font.outline(gid, &mut Fuel::new(1 << 14)).is_ok());
            std::hint::black_box(font.glyph_by_code(65));
        }
    }

    #[test]
    fn any_charstring_never_panics(code in proptest::collection::vec(any::<u8>(), 0..200)) {
        let data = font(&[cs(&[ENDCHAR]), code], &[SID_A], &[cs(&[RETURN])], &[cs(&[RETURN])]);
        if let Ok(font) = Font::parse(&data) {
            std::hint::black_box(font.outline(1, &mut Fuel::new(1 << 12)).is_ok());
        }
    }
}
