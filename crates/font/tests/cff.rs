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

// ---------------------------------------------------------------------------------------------
// A general CFF builder: simple or CID-keyed, with any charset, encoding and top DICT extras.
// ---------------------------------------------------------------------------------------------

/// A Private DICT here is always `int(PRIVATE_LEN) Subrs`: one five-byte integer and the
/// one-byte Subrs operator (19), with the local INDEX right after it.
const PRIVATE_LEN: usize = 6;

/// A CID font's per-font-DICT parts.
struct Cid {
    /// Each font DICT's local subroutines.
    fd_subrs: Vec<Vec<Vec<u8>>>,
    /// The raw `FDSelect` (format byte included).
    fd_select: Vec<u8>,
    /// Raw bytes put first in each font DICT (one entry per DICT; missing ones are empty).
    extra: Vec<Vec<u8>>,
}

/// What a font holds; `assemble` lays it out with every offset right.
#[derive(Default)]
struct Spec {
    glyphs: Vec<Vec<u8>>,
    strings: Vec<Vec<u8>>,
    gsubrs: Vec<Vec<u8>>,
    subrs: Vec<Vec<u8>>,
    /// A raw local-subroutine INDEX, used instead of `subrs` (for damaged ones).
    subrs_raw: Option<Vec<u8>>,
    /// A raw charset (format byte included); none means the predefined `ISOAdobe` one.
    charset: Option<Vec<u8>>,
    /// Put the charset after the `CharStrings`, at the very end of the data.
    charset_last: bool,
    /// A raw encoding (format byte included); none means Standard.
    encoding: Option<Vec<u8>>,
    /// Raw top DICT bytes put before the ones the builder writes.
    top_extra: Vec<u8>,
    cid: Option<Cid>,
}

/// Where the builder put each part, from its previous pass.
#[derive(Default, PartialEq, Debug)]
struct Layout {
    charstrings: usize,
    charset: usize,
    encoding: usize,
    fd_select: usize,
    fd_array: usize,
    privates: Vec<usize>,
}

fn private_dict(subrs: &[u8]) -> Vec<u8> {
    [int(PRIVATE_LEN as i32), vec![19], subrs.to_vec()].concat()
}

fn lay_out(spec: &Spec, at: &Layout) -> (Vec<u8>, Layout) {
    let o = |v: usize| int(v as i32);
    let private_at = |i: usize| at.privates.get(i).copied().unwrap_or(0);
    let mut top = spec.top_extra.clone();
    top.extend(o(at.charstrings));
    top.push(17);
    if spec.charset.is_some() {
        top.extend(o(at.charset));
        top.push(15);
    }
    if spec.encoding.is_some() {
        top.extend(o(at.encoding));
        top.push(16);
    }
    if spec.cid.is_some() {
        // ROS (12 30): registry and ordering, here the first two strings there are, and a supplement.
        top.extend([int(1), int(2), int(0), vec![12, 30]].concat());
        top.extend([o(at.fd_array), vec![12, 36], o(at.fd_select), vec![12, 37]].concat());
    } else {
        top.extend([o(PRIVATE_LEN), o(private_at(0)), vec![18]].concat());
    }
    let mut out =
        [vec![1, 0, 4, 4], index(&[b"Test".to_vec()]), index(&[top]), index(&spec.strings)]
            .concat();
    out.extend(index(&spec.gsubrs));
    let mut new = Layout::default();
    if let (Some(charset), false) = (&spec.charset, spec.charset_last) {
        new.charset = out.len();
        out.extend(charset);
    }
    if let Some(encoding) = &spec.encoding {
        new.encoding = out.len();
        out.extend(encoding);
    }
    let local = |subrs: &[Vec<u8>]| index(subrs);
    if let Some(cid) = &spec.cid {
        new.fd_select = out.len();
        out.extend(&cid.fd_select);
        let fds: Vec<Vec<u8>> = (0..cid.fd_subrs.len())
            .map(|i| {
                let extra = cid.extra.get(i).cloned().unwrap_or_default();
                [extra, o(PRIVATE_LEN), o(private_at(i)), vec![18]].concat()
            })
            .collect();
        new.fd_array = out.len();
        out.extend(index(&fds));
        for subrs in &cid.fd_subrs {
            new.privates.push(out.len());
            out.extend(private_dict(&local(subrs)));
        }
    } else {
        new.privates.push(out.len());
        let subrs = spec.subrs_raw.clone().unwrap_or_else(|| local(&spec.subrs));
        out.extend(private_dict(&subrs));
    }
    new.charstrings = out.len();
    out.extend(index(&spec.glyphs));
    if let (Some(charset), true) = (&spec.charset, spec.charset_last) {
        new.charset = out.len();
        out.extend(charset);
    }
    (out, new)
}

/// Lays the font out twice: every DICT integer is five bytes, so the second pass's offsets are
/// the first pass's positions.
fn assemble(spec: &Spec) -> Vec<u8> {
    let (_, first) = lay_out(spec, &Layout::default());
    let (out, second) = lay_out(spec, &first);
    assert_eq!(first, second, "the layout is stable");
    out
}

/// A format 0 charset naming glyphs 1 on.
fn charset0(ids: &[u16]) -> Vec<u8> {
    let mut out = vec![0];
    for id in ids {
        out.extend_from_slice(&id.to_be_bytes());
    }
    out
}

/// Wraps a CFF table in an OpenType (`OTTO`) font, behind another table.
fn otto(cff: &[u8]) -> Vec<u8> {
    // Header (12 bytes), two table records (16 each), then four bytes of the other table.
    let cff_at = 12 + 2 * 16 + 4;
    let mut out = b"OTTO".to_vec();
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    for (tag, at, len) in [(b"head", 44u32, 4u32), (b"CFF ", cff_at as u32, cff.len() as u32)] {
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&at.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
    }
    out.extend_from_slice(&[1, 0, 4, 4]);
    assert_eq!(out.len(), cff_at);
    out.extend_from_slice(cff);
    out
}

/// A DICT real, written from #5176 Table 5: digits, `.`, `E`, `E-` and `-` as nibbles.
fn real(text: &str) -> Vec<u8> {
    assert!(text.chars().all(|c| "0123456789.E-".contains(c)), "not a real: {text}");
    let mut nibbles = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        nibbles.push(match c {
            '0'..='9' => c as u8 - b'0',
            '.' => 0xa,
            'E' if chars.peek() == Some(&'-') => {
                chars.next();
                0xc
            }
            'E' => 0xb,
            // '-', the only character left.
            _ => 0xe,
        });
    }
    nibbles.push(0xf);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xf);
    }
    let mut out = vec![30];
    out.extend(nibbles.chunks(2).map(|p| p.iter().fold(0u8, |acc, n| (acc << 4) | n)));
    out
}

/// A DICT or charstring integer in one of the short forms (#5176 Table 3, #5177 Table 1):
/// one byte for -107..=107, two bytes for 108..=1131 and -1131..=-108.
fn short(v: i32) -> Vec<u8> {
    assert!((-1131..=1131).contains(&v), "{v} has no short form");
    if (-107..=107).contains(&v) {
        vec![(v + 139) as u8]
    } else if v > 0 {
        vec![(247 + (v - 108) / 256) as u8, ((v - 108) % 256) as u8]
    } else {
        vec![(251 + (-v - 108) / 256) as u8, ((-v - 108) % 256) as u8]
    }
}

/// The `FontMatrix` operator (12 7).
const FONT_MATRIX: [u8; 2] = [12, 7];

/// A simple font with glyphs .notdef and A, and `top_extra` in its top DICT.
fn with_top(top_extra: Vec<u8>) -> Result<Font<Vec<u8>>, Error> {
    Font::parse(assemble(&Spec {
        glyphs: vec![cs(&[ENDCHAR]), cs(&[ENDCHAR])],
        top_extra,
        ..Spec::default()
    }))
}

#[test]
fn dict_operands_in_every_encoding_reach_the_font_matrix() {
    let mut top = real("1.5E-3");
    top.extend(short(-5));
    top.extend(short(300));
    top.extend(short(-1000));
    top.extend(n(-20000));
    top.extend(int(100_000));
    top.extend(FONT_MATRIX);
    assert_eq!(
        with_top(top).unwrap().matrix(),
        [0.0015, -5.0, 300.0, -1000.0, -20000.0, 100_000.0]
    );
    // The ends of each short form.
    let mut top = Vec::new();
    for v in [107, -107, 108, 1131, -108, -1131] {
        top.extend(short(v));
    }
    top.extend(FONT_MATRIX);
    assert_eq!(with_top(top).unwrap().matrix(), [107.0, -107.0, 108.0, 1131.0, -108.0, -1131.0]);
    // Reals with every nibble: digits, point, E, E-, minus.
    let mut top = Vec::new();
    for r in ["0.001", "-2.5E2", "2.5E2", "-7.25E-1", "9876543210", ".5"] {
        top.extend(real(r));
    }
    top.extend(FONT_MATRIX);
    assert_eq!(
        with_top(top).unwrap().matrix(),
        [0.001, -250.0, 250.0, -0.725, 9_876_543_210.0, 0.5]
    );
}

#[test]
fn the_expert_charsets_name_their_glyphs() {
    // (charset, glyph, the name TN 5176 Appendix C gives it, its code in the Expert encoding)
    for (charset, glyph, name, code) in [
        (1, 2, "exclamsmall", 0x21),
        (1, 4, "dollaroldstyle", 0x24),
        (2, 2, "dollaroldstyle", 0x24),
        (2, 3, "dollarsuperior", 0x25),
    ] {
        let top_extra = [int(charset), vec![15], int(1), vec![16]].concat();
        let glyphs = vec![cs(&[ENDCHAR]); 5];
        let font = Font::parse(assemble(&Spec { glyphs, top_extra, ..Spec::default() })).unwrap();
        assert_eq!(font.glyph_by_name(name.as_bytes()), Some(glyph), "{charset}: {name}");
        assert_eq!(font.glyph_by_code(code), Some(glyph), "{charset}: {code:#x}");
    }
    // More glyphs than the charset has names: the rest have none, and nothing else goes wrong.
    let top_extra = [int(2), vec![15]].concat();
    let glyphs = vec![cs(&[ENDCHAR]); 200];
    let font = Font::parse(assemble(&Spec { glyphs, top_extra, ..Spec::default() })).unwrap();
    assert_eq!(font.glyph_by_name(b"Ydieresissmall"), None);
    assert_eq!(font.glyph_by_name(b"commainferior"), Some(86));
}

#[test]
fn a_font_matrix_needs_six_finite_numbers() {
    let default = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];
    let five: Vec<u8> =
        [short(1), short(0), short(0), short(1), short(0), FONT_MATRIX.to_vec()].concat();
    assert_eq!(with_top(five).unwrap().matrix(), default, "five numbers");
    let infinite: Vec<u8> =
        [real("1E999"), short(0), short(0), short(1), short(0), short(0), FONT_MATRIX.to_vec()]
            .concat();
    assert_eq!(with_top(infinite).unwrap().matrix(), default, "an infinite number");
}

#[test]
fn dict_limits_sit_at_their_bounds() {
    // UniqueID (13): an operator the reader ignores, to carry operands.
    let unique_id = 13;
    let digits = |count: usize| "0".repeat(count - 1) + "1";
    let long = [real(&digits(64)), vec![unique_id]].concat();
    assert!(with_top(long).is_ok(), "a 64-character real");
    let longer = [real(&digits(65)), vec![unique_id]].concat();
    assert!(with_top(longer).is_err(), "a 65-character real");
    let operands = |count: usize| [vec![139; count], vec![unique_id]].concat();
    assert!(with_top(operands(48)).is_ok(), "48 operands, the Type 2 stack's size");
    assert!(with_top(operands(49)).is_err(), "49 operands");
}

#[test]
fn an_opentype_wrapper_is_looked_through() {
    let data = otto(&sample());
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.glyph_count(), 4);
    assert_eq!(font.glyph_by_name(b"B"), Some(2));
    let bare = Font::parse(sample()).unwrap();
    assert_eq!(font.outline(2, &mut fuel()), bare.outline(2, &mut fuel()));
}

#[test]
fn index_offsets_are_checked_at_their_bounds() {
    let glyph = cs(&[&n(-107), CALLSUBR, &n(0), &n(0), RMOVETO, ENDCHAR]);
    let with_subrs = |raw: Vec<u8>| {
        let data = assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]), glyph.clone()],
            subrs_raw: Some(raw),
            ..Spec::default()
        });
        Font::parse(data).unwrap().outline(1, &mut fuel())
    };
    // A well-formed one-byte-offset INDEX holding `return`: the call works.
    assert!(with_subrs(vec![0, 1, 1, 1, 2, 11]).is_ok());
    // Offsets that go down (1, 3, 2): the INDEX is refused, so subroutine 0 is missing.
    assert_eq!(with_subrs(vec![0, 2, 1, 1, 3, 2, 11, 11]), Err(Error::Malformed));
    // A first offset of 0 (it must be 1).
    let mut zero = vec![0, 1, 1, 0, 139, 11];
    zero.resize(5 + 138, 0);
    assert_eq!(with_subrs(zero), Err(Error::Malformed));
    // An empty object is fine: equal offsets.
    let font = Font::parse(assemble(&Spec {
        glyphs: vec![cs(&[ENDCHAR]), cs(&[ENDCHAR])],
        strings: vec![vec![], b"Named".to_vec()],
        charset: Some(charset0(&[392])),
        ..Spec::default()
    }))
    .unwrap();
    assert_eq!(font.glyph_by_name(b"Named"), Some(1), "SID 392 is the second string");
    // An INDEX that ends exactly at the end of the data, its offsets filling what remains.
    let data = assemble(&Spec { glyphs: vec![vec![]], ..Spec::default() });
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.glyph_count(), 1);
    assert_eq!(font.outline(0, &mut fuel()), Ok(Outline { ops: vec![] }));
}

#[test]
fn glyph_counts_from_one_to_65535_are_accepted() {
    assert_eq!(Font::parse(assemble(&Spec::default())).err(), Some(Error::Malformed), "no glyphs");
    let glyphs = vec![cs(&[ENDCHAR]); usize::from(u16::MAX)];
    let font = Font::parse(assemble(&Spec { glyphs, ..Spec::default() })).unwrap();
    assert_eq!(font.glyph_count(), u16::MAX);
}

#[test]
fn charset_formats_name_their_glyphs() {
    // Format 1 (one-byte counts) and 2 (two-byte counts): A alone, then C, D, E; the last range
    // runs past the glyphs. The charset ends the data, so reading past it would fail.
    let format1 = vec![1, 0, 34, 0, 0, 36, 9];
    let format2 = vec![2, 0, 34, 0, 0, 0, 36, 0, 9];
    for charset in [format1, format2] {
        let font = Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]); 5],
            charset: Some(charset),
            charset_last: true,
            ..Spec::default()
        }))
        .unwrap();
        assert_eq!(font.glyph_by_name(b"A"), Some(1));
        assert_eq!(font.glyph_by_name(b"B"), None);
        assert_eq!(font.glyph_by_name(b"C"), Some(2));
        assert_eq!(font.glyph_by_name(b"E"), Some(4));
        assert_eq!(font.glyph_by_name(b"F"), None);
    }
}

#[test]
fn custom_encodings_and_supplements_map_codes() {
    let parse = |encoding: Vec<u8>| {
        Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]); 4],
            charset: Some(charset0(&[SID_A, SID_B, 36])),
            encoding: Some(encoding),
            ..Spec::default()
        }))
        .unwrap()
    };
    // Format 0: codes 10 and 20 for glyphs 1 and 2. What follows would be a supplement (code 30
    // for C) if the format said so; it does not.
    let font = parse(vec![0, 2, 10, 20, 1, 30, 0, 36]);
    assert_eq!(font.glyph_by_code(10), Some(1));
    assert_eq!(font.glyph_by_code(20), Some(2));
    assert_eq!(font.glyph_by_code(30), None);
    assert_eq!(font.glyph_by_code(65), None, "not Standard any more");
    // Format 1: one range, codes 40 to 42.
    let font = parse(vec![1, 1, 40, 2]);
    assert_eq!([40, 41, 42, 43].map(|c| font.glyph_by_code(c)), [Some(1), Some(2), Some(3), None]);
    // Format 0 with a supplement: code 50 is also C.
    let font = parse(vec![0x80, 1, 10, 1, 50, 0, 36]);
    assert_eq!(font.glyph_by_code(10), Some(1));
    assert_eq!(font.glyph_by_code(50), Some(3));
}

#[test]
fn a_simple_font_takes_cids_as_glyph_indices() {
    let font = Font::parse(sample()).unwrap();
    assert!(!font.is_cid());
    assert_eq!(font.glyph_by_code(66), Some(2), "Standard code 66 is B");
    assert_eq!(font.glyph_by_cid(0), Some(0), "the missing glyph is a glyph");
    assert_eq!(font.glyph_by_cid(1), Some(1));
    assert_eq!(font.glyph_by_cid(3), Some(3));
    assert_eq!(font.glyph_by_cid(4), None, "one past the glyphs");
}

#[test]
fn cid_fonts_select_a_font_dict_per_glyph() {
    let line = |dx: i16, dy: i16| vec![cs(&[&n(dx), &n(dy), RLINETO, RETURN])];
    let glyph = cs(&[&n(0), &n(0), RMOVETO, &n(-107), CALLSUBR, ENDCHAR]);
    let drawn = |p: Point| {
        Ok(Outline { ops: vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::LineTo(p), Op::Close] })
    };
    let (fd0, fd1) = (Point::new(10.0, 0.0), Point::new(0.0, 20.0));
    // FDSelect format 0 (one byte per glyph), and format 3 (ranges 0..2 and 2..4).
    let format0 = vec![0, 0, 0, 1, 0];
    let format3 = vec![3, 0, 2, 0, 0, 1, 0, 2, 0, 0, 4];
    for (fd_select, expected) in [(format0, [fd0, fd1, fd0]), (format3, [fd1, fd0, fd0])] {
        let font = Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]), glyph.clone(), glyph.clone(), glyph.clone()],
            charset: Some(charset0(&[5, 9, 700])),
            cid: Some(Cid { fd_subrs: vec![line(10, 0), line(0, 20)], fd_select, extra: vec![] }),
            ..Spec::default()
        }))
        .unwrap();
        assert_eq!(font.name(), b"Test");
        assert_eq!(font.collection(), Some((&b"space"[..], &b"exclam"[..])));
        assert!(font.is_cid());
        for (gid, p) in (1u16..).zip(expected) {
            assert_eq!(font.outline(gid, &mut fuel()), drawn(p), "glyph {gid}");
        }
        assert_eq!(font.glyph_by_cid(0), Some(0), "the missing glyph is a glyph");
        assert_eq!(font.glyph_by_cid(5), Some(1));
        assert_eq!(font.glyph_by_cid(700), Some(3));
        assert_eq!(font.glyph_by_cid(1), None, "CID 1 is not in the charset");
    }
}

#[test]
fn a_font_dict_matrix_comes_before_the_top_one() {
    // One glyph through FD 0: a move to (0, 3) and a line of (10, 0), from FD 0's subroutine.
    let glyph = cs(&[&n(0), &n(3), RMOVETO, &n(-107), CALLSUBR, ENDCHAR]);
    let line = vec![cs(&[&n(10), &n(0), RLINETO, RETURN])];
    // `a b c d e f FontMatrix` (12 7) with each operand a real.
    let matrix =
        |m: [&str; 6]| [m.iter().flat_map(|v| real(v)).collect::<Vec<u8>>(), vec![12, 7]].concat();
    let end_of_line = |top: Vec<u8>, fd: Vec<u8>| {
        let font = Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]), glyph.clone()],
            charset: Some(charset0(&[5])),
            top_extra: top,
            cid: Some(Cid {
                fd_subrs: vec![line.clone()],
                fd_select: vec![0, 0, 0],
                extra: vec![fd],
            }),
            ..Spec::default()
        }))
        .unwrap();
        let ops = font.outline(1, &mut fuel()).unwrap().ops;
        let Some(Op::LineTo(p)) = ops.get(1) else { panic!("{ops:?}") };
        (font.matrix(), *p)
    };
    let identity = ["1", "0", "0", "1", "0", "0"];
    let thousandth = ["0.001", "0", "0", "0.001", "0", "0"];
    // Adobe's layout: identity at the top, the scale in the font DICT. The font reports the
    // top matrix; the glyph comes in the FD's scale.
    let (m, p) = end_of_line(matrix(identity), matrix(thousandth));
    assert_eq!(m, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert!((p.x - 0.01).abs() < 1e-9 && (p.y - 0.003).abs() < 1e-9, "{p:?}");
    // No top matrix: the font reports the default 0.001; an FD of 0.002 doubles the glyph.
    let (m, p) = end_of_line(vec![], matrix(["0.002", "0", "0", "0.002", "0", "0"]));
    assert_eq!(m, [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    assert!((p.x - 20.0).abs() < 1e-9, "{p:?}");
    // No FD matrix: unchanged.
    assert_eq!(end_of_line(vec![], vec![]).1, Point::new(10.0, 3.0));
    // Every term: (10, 3) under [2 1 3 4 5000 7000] (× 1000 of the FD's) is
    // (2·10 + 3·3 + 5000, 1·10 + 4·3 + 7000).
    let (_, p) = end_of_line(vec![], matrix(["0.002", "0.001", "0.003", "0.004", "5", "7"]));
    assert!((p.x - 5029.0).abs() < 1e-6 && (p.y - 7022.0).abs() < 1e-6, "{p:?}");
}

#[test]
fn fdselect_ranges_must_increase() {
    let line = |dx: i16, dy: i16| vec![cs(&[&n(dx), &n(dy), RLINETO, RETURN])];
    let parse = |fd_select: Vec<u8>| {
        Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR]), cs(&[ENDCHAR]), cs(&[ENDCHAR]), cs(&[ENDCHAR])],
            charset: Some(charset0(&[5, 9, 700])),
            cid: Some(Cid { fd_subrs: vec![line(10, 0), line(0, 20)], fd_select, extra: vec![] }),
            ..Spec::default()
        }))
    };
    // Format 3 with ranges starting 0, 2: read.
    assert!(parse(vec![3, 0, 2, 0, 0, 1, 0, 2, 0, 0, 4]).is_ok());
    // Starting at 1: glyph 0 goes by the first DICT.
    assert!(parse(vec![3, 0, 2, 0, 1, 1, 0, 2, 0, 0, 4]).is_ok());
    // Going back from 2 to 0 (each range refilled what came before: a quadratic read), refused.
    assert_eq!(parse(vec![3, 0, 3, 0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 4]).err(), Some(Error::Malformed));
}

/// A font of .notdef, A (a box), acute, and `composed` named Aacute.
fn accented(acute: Vec<u8>, composed: Vec<u8>) -> Result<Font<Vec<u8>>, Error> {
    let a = cs(&[&n(100), &n(0), RMOVETO, &n(0), &n(700), RLINETO, ENDCHAR]);
    // Aacute is SID 171 (#5176 Appendix A).
    Font::parse(font(&[cs(&[ENDCHAR]), a, acute, composed], &[SID_A, SID_ACUTE, 171], &[], &[]))
}

#[test]
fn an_accent_with_a_width_and_a_vertical_offset() {
    let acute = cs(&[&n(200), &n(800), RMOVETO, &n(100), &n(100), RLINETO, ENDCHAR]);
    // endchar: width 600, then the accent's offset (50, 30), base A (65), accent acute (0xC2).
    let composed = cs(&[&n(600), &n(50), &n(30), &n(65), &n(0xC2), ENDCHAR]);
    let font = accented(acute, composed).unwrap();
    let ops = font.outline(3, &mut fuel()).unwrap().ops;
    let p = |x: f64, y: f64| Point::new(x, y);
    assert_eq!(
        ops,
        [
            Op::MoveTo(p(100.0, 0.0)),
            Op::LineTo(p(100.0, 700.0)),
            Op::Close,
            Op::MoveTo(p(250.0, 830.0)),
            Op::LineTo(p(350.0, 930.0)),
            Op::Close
        ]
    );
}

#[test]
fn an_accent_that_is_itself_accented_is_refused() {
    // acute is drawn as A over A; Aacute puts that acute over A: one level too many.
    let acute = cs(&[&n(0), &n(0), &n(65), &n(65), ENDCHAR]);
    let composed = cs(&[&n(0), &n(0), &n(65), &n(0xC2), ENDCHAR]);
    let font = accented(acute, composed).unwrap();
    assert!(font.outline(2, &mut fuel()).is_ok(), "the acute alone is a plain accented glyph");
    assert_eq!(font.outline(3, &mut fuel()), Err(Error::TooDeep));
}

#[test]
fn subroutines_nest_ten_deep_and_no_deeper() {
    let chain = |levels: i16| -> Result<Outline, Error> {
        // Subroutine k calls k + 1; the last draws.
        let mut subrs: Vec<Vec<u8>> =
            (1..levels).map(|k| cs(&[&n(k - 107), CALLSUBR, RETURN])).collect();
        subrs.push(cs(&[&n(10), &n(0), RLINETO, RETURN]));
        let glyph = cs(&[&n(0), &n(0), RMOVETO, &n(-107), CALLSUBR, ENDCHAR]);
        Font::parse(font(&[cs(&[ENDCHAR]), glyph], &[SID_A], &subrs, &[]))
            .unwrap()
            .outline(1, &mut fuel())
    };
    assert!(chain(10).is_ok(), "ten nested calls");
    assert_eq!(chain(11), Err(Error::TooDeep));
}

#[test]
fn nothing_after_endchar_runs() {
    let glyph = cs(&[&n(0), &n(0), RMOVETO, ENDCHAR, &n(5), &n(5), RLINETO]);
    let font = Font::parse(font(&[cs(&[ENDCHAR]), glyph], &[SID_A], &[], &[])).unwrap();
    assert_eq!(
        font.outline(1, &mut fuel()),
        Ok(Outline { ops: vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::Close] })
    );
}

// ---------------------------------------------------------------------------------------------
// An independent Type 2 charstring encoder, written from #5177.
// ---------------------------------------------------------------------------------------------

/// Type 2 operators (#5177 Appendix A); two-byte ones start with the escape, 12.
mod t2 {
    /// hstem: horizontal stem hints, pairs of numbers.
    pub(crate) const HSTEM: u8 = 1;
    /// vstem: vertical stem hints.
    pub(crate) const VSTEM: u8 = 3;
    /// vmoveto: a vertical move.
    pub(crate) const VMOVETO: u8 = 4;
    /// rlineto: lines by (dx, dy) pairs.
    pub(crate) const RLINETO: u8 = 5;
    /// hlineto: alternating lines, horizontal first.
    pub(crate) const HLINETO: u8 = 6;
    /// vlineto: alternating lines, vertical first.
    pub(crate) const VLINETO: u8 = 7;
    /// rrcurveto: curves by six numbers each.
    pub(crate) const RRCURVETO: u8 = 8;
    /// callsubr: call a local subroutine.
    pub(crate) const CALLSUBR: u8 = 10;
    /// return: end of a subroutine.
    pub(crate) const RETURN: u8 = 11;
    /// endchar: the end of a glyph.
    pub(crate) const ENDCHAR: u8 = 14;
    /// hstemhm: horizontal stems in a font with hint masks.
    pub(crate) const HSTEMHM: u8 = 18;
    /// hintmask: a mask of stems follows.
    pub(crate) const HINTMASK: u8 = 19;
    /// cntrmask: a counter mask of stems follows.
    pub(crate) const CNTRMASK: u8 = 20;
    /// rmoveto: a move by (dx, dy).
    pub(crate) const RMOVETO: u8 = 21;
    /// hmoveto: a horizontal move.
    pub(crate) const HMOVETO: u8 = 22;
    /// vstemhm: vertical stems in a font with hint masks.
    pub(crate) const VSTEMHM: u8 = 23;
    /// rcurveline: curves, then a line.
    pub(crate) const RCURVELINE: u8 = 24;
    /// rlinecurve: lines, then a curve.
    pub(crate) const RLINECURVE: u8 = 25;
    /// vvcurveto: curves that start and end vertical.
    pub(crate) const VVCURVETO: u8 = 26;
    /// hhcurveto: curves that start and end horizontal.
    pub(crate) const HHCURVETO: u8 = 27;
    /// callgsubr: call a global subroutine.
    pub(crate) const CALLGSUBR: u8 = 29;
    /// vhcurveto: alternating curves, vertical start first.
    pub(crate) const VHCURVETO: u8 = 30;
    /// hvcurveto: alternating curves, horizontal start first.
    pub(crate) const HVCURVETO: u8 = 31;
    /// A 16.16 fixed-point number follows.
    pub(crate) const FIXED: u8 = 255;

    /// dotsection (12 0): deprecated, does nothing.
    pub(crate) const DOTSECTION: [u8; 2] = [12, 0];
    /// and (12 3).
    pub(crate) const AND: [u8; 2] = [12, 3];
    /// or (12 4).
    pub(crate) const OR: [u8; 2] = [12, 4];
    /// not (12 5).
    pub(crate) const NOT: [u8; 2] = [12, 5];
    /// abs (12 9).
    pub(crate) const ABS: [u8; 2] = [12, 9];
    /// add (12 10).
    pub(crate) const ADD: [u8; 2] = [12, 10];
    /// sub (12 11).
    pub(crate) const SUB: [u8; 2] = [12, 11];
    /// div (12 12).
    pub(crate) const DIV: [u8; 2] = [12, 12];
    /// neg (12 14).
    pub(crate) const NEG: [u8; 2] = [12, 14];
    /// eq (12 15).
    pub(crate) const EQ: [u8; 2] = [12, 15];
    /// drop (12 18).
    pub(crate) const DROP: [u8; 2] = [12, 18];
    /// put (12 20): into the transient array.
    pub(crate) const PUT: [u8; 2] = [12, 20];
    /// get (12 21): from the transient array.
    pub(crate) const GET: [u8; 2] = [12, 21];
    /// ifelse (12 22).
    pub(crate) const IFELSE: [u8; 2] = [12, 22];
    /// random (12 23): a number in (0, 1].
    pub(crate) const RANDOM: [u8; 2] = [12, 23];
    /// mul (12 24).
    pub(crate) const MUL: [u8; 2] = [12, 24];
    /// sqrt (12 26).
    pub(crate) const SQRT: [u8; 2] = [12, 26];
    /// dup (12 27).
    pub(crate) const DUP: [u8; 2] = [12, 27];
    /// exch (12 28).
    pub(crate) const EXCH: [u8; 2] = [12, 28];
    /// index (12 29).
    pub(crate) const INDEX: [u8; 2] = [12, 29];
    /// roll (12 30).
    pub(crate) const ROLL: [u8; 2] = [12, 30];
    /// hflex (12 34).
    pub(crate) const HFLEX: [u8; 2] = [12, 34];
    /// flex (12 35).
    pub(crate) const FLEX: [u8; 2] = [12, 35];
    /// hflex1 (12 36).
    pub(crate) const HFLEX1: [u8; 2] = [12, 36];
    /// flex1 (12 37).
    pub(crate) const FLEX1: [u8; 2] = [12, 37];
}

/// A small deterministic generator (xorshift64*), seeded by proptest.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        // The xorshift64* multiplier (Vigna, 2016).
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn coin(&mut self) -> bool {
        self.below(2) == 0
    }

    /// An integer in `lo..=hi`.
    fn int(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo + 1) as u64) as i32
    }

    /// One of `from` (which is not empty).
    fn pick(&mut self, from: &[Vec<u8>]) -> Vec<u8> {
        let i = self.below(from.len() as u64) as usize;
        from.get(i).cloned().unwrap_or_default()
    }
}

/// Bytes `v` can be written as in a charstring (#5177 Table 1): the one- and two-byte forms and
/// shortint for integers in their ranges, and 16.16 fixed for anything.
fn number_forms(v: f64) -> Vec<Vec<u8>> {
    let mut forms = Vec::new();
    if v.fract() == 0.0 && v.abs() <= 32767.0 {
        let i = v as i32;
        if (-1131..=1131).contains(&i) {
            forms.push(short(i));
        }
        forms.push(n(i as i16));
    }
    let fixed = (v * 65536.0) as i32;
    assert_eq!(f64::from(fixed) / 65536.0, v, "{v} is a 16.16 number");
    let mut bytes = vec![t2::FIXED];
    bytes.extend_from_slice(&fixed.to_be_bytes());
    forms.push(bytes);
    forms
}

/// The largest coordinate delta the encoder draws: past the two-byte forms (1131), so shortint
/// and 16.16 carry it, and small enough that five of them stay inside 16.16's ±32767.
const MAX_COORD: i32 = 4000;

/// A charstring under construction, and the outline it must draw.
struct Encoder {
    rng: Rng,
    /// The program, a token at a time: subroutine boundaries may fall between any two.
    tokens: Vec<Vec<u8>>,
    ops: Vec<Op>,
    x: f64,
    y: f64,
    open: bool,
    stems: usize,
    /// The width, until the first stack-clearing operator takes it.
    width: Option<f64>,
}

impl Encoder {
    fn plain(&mut self, v: f64) {
        let forms = number_forms(v);
        let form = self.rng.pick(&forms);
        self.tokens.push(form);
    }

    fn op(&mut self, code: &[u8]) {
        self.tokens.push(code.to_vec());
    }

    /// A small integer, for scratch values.
    fn junk(&mut self) -> f64 {
        f64::from(self.rng.int(-60, 60))
    }

    /// Pushes `v`, written plainly or computed by the arithmetic and storage operators.
    #[expect(clippy::too_many_lines, reason = "one arm per way of computing a number")]
    fn num(&mut self, v: f64) {
        // Computed forms scale `v` by up to 5, which stays inside 16.16's ±32767 up to here.
        const COMPUTABLE: f64 = 6000.0;
        if self.rng.below(4) != 0 || v.abs() > COMPUTABLE {
            self.plain(v);
            return;
        }
        match self.rng.below(15) {
            0 => {
                let k = self.junk();
                self.plain(v - k);
                self.plain(k);
                self.op(&t2::ADD);
            }
            1 => {
                let k = self.junk();
                self.plain(v + k);
                self.plain(k);
                self.op(&t2::SUB);
            }
            2 => {
                self.plain(-v);
                self.op(&t2::NEG);
            }
            3 => {
                if v >= 0.0 {
                    self.plain(-v);
                    self.op(&t2::ABS);
                } else {
                    self.plain(v);
                    self.op(&t2::ABS);
                    self.op(&t2::NEG);
                }
            }
            4 => {
                let k = f64::from(self.rng.int(2, 5));
                self.plain(v * k);
                self.plain(k);
                self.op(&t2::DIV);
            }
            5 => {
                self.plain(v / 4.0);
                self.plain(4.0);
                self.op(&t2::MUL);
            }
            6 => {
                let j = self.junk();
                self.plain(j);
                self.plain(v);
                self.op(&t2::EXCH);
                self.op(&t2::DROP);
            }
            7 => {
                self.plain(v / 2.0);
                self.op(&t2::DUP);
                self.op(&t2::ADD);
            }
            8 => {
                // a j 1 index -> a j a; add -> a (j + a); exch drop -> j + a.
                let mut j = self.junk();
                if (v - j).total_cmp(&j).is_eq() {
                    j += 1.0;
                }
                self.plain(v - j);
                self.plain(j);
                self.plain(1.0);
                self.op(&t2::INDEX);
                self.op(&t2::ADD);
                self.op(&t2::EXCH);
                self.op(&t2::DROP);
            }
            9 => {
                // A negative index copies the top.
                self.plain(v / 2.0);
                let i = f64::from(self.rng.int(-3, -1));
                self.plain(i);
                self.op(&t2::INDEX);
                self.op(&t2::ADD);
            }
            10 => {
                // Three values rolled by `j`: each moves `j` places toward the top, wrapping;
                // `v` is put where the roll brings it to the bottom, then the two above dropped.
                let j = self.rng.int(-5, 5);
                let shift = j.rem_euclid(3);
                let at = (3 - shift) % 3;
                for slot in 0..3 {
                    let value = if slot == at { v } else { self.junk() };
                    self.plain(value);
                }
                self.plain(3.0);
                self.plain(f64::from(j));
                self.op(&t2::ROLL);
                self.op(&t2::DROP);
                self.op(&t2::DROP);
            }
            11 => {
                // The transient array has 32 elements.
                let i = f64::from(self.rng.int(0, 31));
                self.plain(v);
                self.plain(i);
                self.op(&t2::PUT);
                self.plain(i);
                self.op(&t2::GET);
            }
            12 => {
                // s1 s2 v1 v2 ifelse: s1 when v1 <= v2.
                let a = self.junk();
                let b = if self.rng.coin() { a } else { self.junk() };
                let other = self.junk();
                let (s1, s2) = if a <= b { (v, other) } else { (other, v) };
                for x in [s1, s2, a, b] {
                    self.plain(x);
                }
                self.op(&t2::IFELSE);
            }
            13 => {
                // A truth value from and, or, not or eq, observed through ifelse against 0.
                let p = if self.rng.coin() { 0.0 } else { self.junk() };
                let q = if self.rng.coin() { 0.0 } else { self.junk() };
                let (truth, operands, code) = match self.rng.below(4) {
                    0 => (p != 0.0 && q != 0.0, vec![p, q], t2::AND),
                    1 => (p != 0.0 || q != 0.0, vec![p, q], t2::OR),
                    2 => (p == 0.0, vec![p], t2::NOT),
                    _ => {
                        let q = if self.rng.coin() { p } else { q };
                        (p.total_cmp(&q).is_eq(), vec![p, q], t2::EQ)
                    }
                };
                let other = self.junk();
                let (s1, s2) = if truth { (other, v) } else { (v, other) };
                self.plain(s1);
                self.plain(s2);
                for x in operands {
                    self.plain(x);
                }
                self.op(&code);
                self.plain(0.0);
                self.op(&t2::IFELSE);
            }
            14 if v.abs() <= 181.0 => {
                self.plain(v * v);
                self.op(&t2::SQRT);
                if v < 0.0 {
                    self.op(&t2::NEG);
                }
            }
            _ => {
                // random's value is unknown, so it is multiplied by zero.
                self.plain(v);
                self.op(&t2::RANDOM);
                self.plain(0.0);
                self.op(&t2::MUL);
                self.op(&t2::ADD);
            }
        }
    }

    /// Arguments for a stack-clearing operator: the width goes first if it is still pending.
    fn clearing_args(&mut self, args: &[f64]) {
        if let Some(w) = self.width.take() {
            self.num(w);
        }
        self.args(args);
    }

    fn args(&mut self, args: &[f64]) {
        for &a in args {
            self.num(a);
        }
    }

    /// A coordinate: zero, each number form's range, or a fraction only 16.16 can carry.
    fn value(&mut self) -> f64 {
        let sign = if self.rng.coin() { 1 } else { -1 };
        match self.rng.below(6) {
            0 => 0.0,
            1 | 2 => f64::from(self.rng.int(-107, 107)),
            3 => f64::from(sign * self.rng.int(108, 1131)),
            4 => f64::from(sign * self.rng.int(1132, MAX_COORD)),
            _ => f64::from(self.rng.int(-2000, 2000)) + f64::from(self.rng.int(1, 3)) / 4.0,
        }
    }

    /// How many times an operator's argument group repeats: 1 to `most`.
    fn count(&mut self, most: i32) -> usize {
        self.rng.int(1, most) as usize
    }

    fn values(&mut self, count: usize) -> Vec<f64> {
        (0..count).map(|_| self.value()).collect()
    }

    fn here(&self) -> Point {
        Point::new(self.x, self.y)
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        if self.open {
            self.ops.push(Op::Close);
        }
        self.x += dx;
        self.y += dy;
        self.ops.push(Op::MoveTo(self.here()));
        self.open = true;
    }

    fn line_by(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        self.ops.push(Op::LineTo(self.here()));
    }

    fn curve_by(&mut self, d: [f64; 6]) {
        let [dx1, dy1, dx2, dy2, dx3, dy3] = d;
        self.x += dx1;
        self.y += dy1;
        let c1 = self.here();
        self.x += dx2;
        self.y += dy2;
        let c2 = self.here();
        self.x += dx3;
        self.y += dy3;
        self.ops.push(Op::CurveTo(c1, c2, self.here()));
    }

    fn curves_by(&mut self, d: &[f64]) {
        for &six in d.as_chunks::<6>().0 {
            self.curve_by(six);
        }
    }

    /// hintmask or cntrmask, with one bit per stem declared so far, rounded up to bytes.
    fn mask(&mut self) {
        let code = if self.rng.coin() { t2::HINTMASK } else { t2::CNTRMASK };
        let mut token = vec![code];
        token.extend((0..self.stems.div_ceil(8)).map(|_| self.rng.below(256) as u8));
        self.tokens.push(token);
    }

    /// Stems and masks before the first move: hstem(hm), vstem(hm), and vstems left implicit
    /// before a first mask.
    fn hints(&mut self) {
        let horizontal = self.rng.int(0, 12) as usize;
        if horizontal > 0 {
            let args = self.values(2 * horizontal);
            self.clearing_args(&args);
            let code = if self.rng.coin() { t2::HSTEM } else { t2::HSTEMHM };
            self.op(&[code]);
            self.stems += horizontal;
        }
        let vertical = self.rng.int(0, 12) as usize;
        let implicit = vertical > 0 && self.rng.coin();
        if vertical > 0 && !implicit {
            let args = self.values(2 * vertical);
            self.clearing_args(&args);
            let code = if self.rng.coin() { t2::VSTEM } else { t2::VSTEMHM };
            self.op(&[code]);
            self.stems += vertical;
        }
        if implicit || self.rng.coin() {
            let args = if implicit { self.values(2 * vertical) } else { vec![] };
            self.clearing_args(&args);
            if implicit {
                self.stems += vertical;
            }
            self.mask();
        }
    }

    fn move_to(&mut self) {
        let (dx, dy) = (self.value(), self.value());
        match self.rng.below(3) {
            0 => {
                self.clearing_args(&[dx, dy]);
                self.op(&[t2::RMOVETO]);
                self.move_by(dx, dy);
            }
            1 => {
                self.clearing_args(&[dx]);
                self.op(&[t2::HMOVETO]);
                self.move_by(dx, 0.0);
            }
            _ => {
                self.clearing_args(&[dy]);
                self.op(&[t2::VMOVETO]);
                self.move_by(0.0, dy);
            }
        }
    }

    /// One drawing operator, in one of its argument forms.
    #[expect(clippy::too_many_lines, reason = "one arm per operator")]
    fn draw(&mut self) {
        match self.rng.below(12) {
            0 => {
                let k = self.count(8);
                let d = self.values(2 * k);
                for &[dx, dy] in d.as_chunks::<2>().0 {
                    self.line_by(dx, dy);
                }
                self.args(&d);
                self.op(&[t2::RLINETO]);
            }
            1 => {
                // hlineto / vlineto: alternating, odd and even counts.
                let horizontal_first = self.rng.coin();
                let k = self.count(8);
                let d = self.values(k);
                for (i, &v) in d.iter().enumerate() {
                    if (i % 2 == 0) == horizontal_first {
                        self.line_by(v, 0.0);
                    } else {
                        self.line_by(0.0, v);
                    }
                }
                self.args(&d);
                self.op(&[if horizontal_first { t2::HLINETO } else { t2::VLINETO }]);
            }
            2 => {
                let k = self.count(3);
                let d = self.values(6 * k);
                self.curves_by(&d);
                self.args(&d);
                self.op(&[t2::RRCURVETO]);
            }
            3 | 4 => {
                // hhcurveto: {dy1} {dxa dxb dyb dxc}+; vvcurveto: {dx1} {dya dxb dyb dyc}+.
                let hh = self.rng.coin();
                let lead = if self.rng.coin() { Some(self.value()) } else { None };
                let k = self.count(3);
                let d = self.values(4 * k);
                let mut first = lead.unwrap_or(0.0);
                for &[a, b, c, e] in d.as_chunks::<4>().0 {
                    if hh {
                        self.curve_by([a, first, b, c, e, 0.0]);
                    } else {
                        self.curve_by([first, a, b, c, 0.0, e]);
                    }
                    first = 0.0;
                }
                let args: Vec<f64> = lead.into_iter().chain(d).collect();
                self.args(&args);
                self.op(&[if hh { t2::HHCURVETO } else { t2::VVCURVETO }]);
            }
            5 => {
                // hvcurveto / vhcurveto: tangents alternate; an optional last df.
                let horizontal_first = self.rng.coin();
                let curves = self.count(4);
                let d = self.values(4 * curves);
                let df = if self.rng.coin() { Some(self.value()) } else { None };
                for (i, &[a, b, c, e]) in d.as_chunks::<4>().0.iter().enumerate() {
                    let last = if i + 1 == curves { df.unwrap_or(0.0) } else { 0.0 };
                    if (i % 2 == 0) == horizontal_first {
                        self.curve_by([a, 0.0, b, c, last, e]);
                    } else {
                        self.curve_by([0.0, a, b, c, e, last]);
                    }
                }
                let args: Vec<f64> = d.into_iter().chain(df).collect();
                self.args(&args);
                self.op(&[if horizontal_first { t2::HVCURVETO } else { t2::VHCURVETO }]);
            }
            6 => {
                let k = self.count(3);
                let d = self.values(6 * k + 2);
                let (curves, line) = d.split_at(d.len() - 2);
                self.curves_by(curves);
                if let [dx, dy] = line {
                    self.line_by(*dx, *dy);
                }
                self.args(&d);
                self.op(&[t2::RCURVELINE]);
            }
            7 => {
                let k = self.count(4);
                let d = self.values(2 * k + 6);
                let (lines, curve) = d.split_at(d.len() - 6);
                for &[dx, dy] in lines.as_chunks::<2>().0 {
                    self.line_by(dx, dy);
                }
                self.curves_by(curve);
                self.args(&d);
                self.op(&[t2::RLINECURVE]);
            }
            8 => {
                // flex: two curves and a depth that only hinting uses.
                let mut d = self.values(12);
                self.curves_by(&d);
                d.push(f64::from(self.rng.int(0, 100)));
                self.args(&d);
                self.op(&t2::FLEX);
            }
            9 => {
                let d = self.values(7);
                if let [dx1, dx2, dy2, dx3, dx4, dx5, dx6] = d[..] {
                    self.curve_by([dx1, 0.0, dx2, dy2, dx3, 0.0]);
                    self.curve_by([dx4, 0.0, dx5, -dy2, dx6, 0.0]);
                }
                self.args(&d);
                self.op(&t2::HFLEX);
            }
            10 => {
                let d = self.values(9);
                if let [dx1, dy1, dx2, dy2, dx3, dx4, dx5, dy5, dx6] = d[..] {
                    self.curve_by([dx1, dy1, dx2, dy2, dx3, 0.0]);
                    self.curve_by([dx4, 0.0, dx5, dy5, dx6, -(dy1 + dy2 + dy5)]);
                }
                self.args(&d);
                self.op(&t2::HFLEX1);
            }
            _ => self.flex1(),
        }
    }

    /// flex1: the last point moves along whichever axis the first five moved further on, and
    /// returns to the start on the other; a tie counts as vertical.
    fn flex1(&mut self) {
        let mut d = self.values(11);
        if self.rng.coin() {
            // Force a tie: |sum dx| == |sum dy|.
            let dx4: f64 = d.iter().step_by(2).take(4).sum();
            let dy: f64 = d.iter().skip(1).step_by(2).take(5).sum();
            let target = if self.rng.coin() { dy.abs() } else { -dy.abs() };
            // Only when the fifth delta stays a coordinate-sized number.
            let dx5 = target - dx4;
            if let (Some(slot), true) = (d.get_mut(8), dx5.abs() <= f64::from(MAX_COORD)) {
                *slot = dx5;
            }
        }
        let dx: f64 = d.iter().step_by(2).take(5).sum();
        let dy: f64 = d.iter().skip(1).step_by(2).take(5).sum();
        if let [a1, a2, a3, a4, a5, a6, b1, b2, b3, b4, d6] = d[..] {
            let (lx, ly) = if dx.abs() > dy.abs() { (d6, -dy) } else { (-dx, d6) };
            self.curve_by([a1, a2, a3, a4, a5, a6]);
            self.curve_by([b1, b2, b3, b4, lx, ly]);
        }
        self.args(&d);
        self.op(&t2::FLEX1);
    }

    /// A whole glyph: width or not, hints, one to three contours, endchar.
    fn glyph(&mut self) {
        self.width = if self.rng.coin() { Some(self.value()) } else { None };
        if self.rng.coin() {
            self.hints();
        }
        for _ in 0..self.rng.int(1, 3) {
            self.move_to();
            for _ in 0..self.rng.int(1, 4) {
                self.draw();
                match self.rng.below(6) {
                    0 => self.mask(),
                    1 => self.op(&t2::DOTSECTION),
                    _ => {}
                }
            }
        }
        self.op(&[t2::ENDCHAR]);
        if self.open {
            self.ops.push(Op::Close);
        }
    }
}

/// The bias added to a subroutine number for an INDEX of `count` (#5177 §4.7).
fn spec_bias(count: usize) -> i32 {
    if count < 1240 {
        107
    } else if count < 33900 {
        1131
    } else {
        32768
    }
}

/// An INDEX size: a few, or either side of each bias boundary.
fn subr_total(rng: &mut Rng, used: usize) -> usize {
    match rng.below(8) {
        0..=2 => used + rng.below(4) as usize,
        3 => 1239,
        4 => 1240,
        5 => 33899,
        6 => 33900,
        _ => 34_100,
    }
}

/// Spreads `tokens` over the charstring and local and global subroutines, padded to sizes
/// that exercise each bias. Returns the charstring, the local and the global INDEX contents.
fn package(rng: &mut Rng, tokens: &[Vec<u8>]) -> (Vec<u8>, Vec<Vec<u8>>, Vec<Vec<u8>>) {
    // Where each chunk goes: 0 inline, 1 local, 2 global.
    let mut chunks: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut rest = tokens;
    while !rest.is_empty() {
        let take = (rng.int(1, 6) as usize).min(rest.len());
        let (chunk, after) = rest.split_at(take);
        chunks.push((rng.below(3), chunk.concat()));
        rest = after;
    }
    let used = |kind: u64| chunks.iter().filter(|c| c.0 == kind).count();
    let (local_total, global_total) = (subr_total(rng, used(1)), subr_total(rng, used(2)));
    let mut local = vec![vec![t2::RETURN]; local_total - used(1)];
    let mut global = vec![vec![t2::RETURN]; global_total - used(2)];
    let mut main = Vec::new();
    for (kind, mut body) in chunks {
        let (subrs, total, call) = match kind {
            0 => {
                main.extend(body);
                continue;
            }
            1 => (&mut local, local_total, t2::CALLSUBR),
            _ => (&mut global, global_total, t2::CALLGSUBR),
        };
        let number = subrs.len() as i32 - spec_bias(total);
        body.push(t2::RETURN);
        subrs.push(body);
        main.extend(rng.pick(&number_forms(f64::from(number))));
        main.push(call);
    }
    (main, local, global)
}

/// The encoder's charstring, its expected outline and the font that holds it as glyph 1.
fn encoded(seed: u64) -> (Vec<u8>, Vec<Op>) {
    let mut e = Encoder {
        rng: Rng(seed | 1),
        tokens: Vec::new(),
        ops: Vec::new(),
        x: 0.0,
        y: 0.0,
        open: false,
        stems: 0,
        width: None,
    };
    e.glyph();
    let (main, subrs, gsubrs) = package(&mut e.rng, &e.tokens);
    let data =
        assemble(&Spec { glyphs: vec![cs(&[ENDCHAR]), main], subrs, gsubrs, ..Spec::default() });
    (data, e.ops)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(384))]

    /// Random glyphs written through every operator and number form, with widths, hints and
    /// subroutines of every bias, draw what the encoder meant.
    #[test]
    fn independently_encoded_charstrings_draw_as_meant(seed in any::<u64>()) {
        let (data, expected) = encoded(seed);
        let font = Font::parse(&data).unwrap();
        prop_assert_eq!(font.outline(1, &mut fuel()).map(|o| o.ops), Ok(expected));
    }
}

/// The point the first move of `prefix rmoveto` reaches.
fn moved_by(prefix: &[u8]) -> Result<Point, Error> {
    let glyph = cs(&[prefix, RMOVETO, ENDCHAR]);
    let outline =
        Font::parse(font(&[cs(&[ENDCHAR]), glyph], &[SID_A], &[], &[]))?.outline(1, &mut fuel())?;
    match outline.ops.first() {
        Some(Op::MoveTo(p)) => Ok(*p),
        _ => Err(Error::Malformed),
    }
}

#[test]
fn arithmetic_and_storage_operators_compute_what_5177_says() {
    let p = |x: f64, y: f64| Ok(Point::new(x, y));
    let s = |v: i32| short(v);
    let cases: Vec<(Vec<u8>, Result<Point, Error>)> = vec![
        ([s(7), s(3), t2::ADD.to_vec(), s(7), s(3), t2::SUB.to_vec()].concat(), p(10.0, 4.0)),
        ([s(12), s(4), t2::DIV.to_vec(), s(3), t2::NEG.to_vec()].concat(), p(3.0, -3.0)),
        ([s(-5), t2::ABS.to_vec(), s(6), s(-4), t2::MUL.to_vec()].concat(), p(5.0, -24.0)),
        ([s(9), t2::SQRT.to_vec(), s(1), s(2), t2::DIV.to_vec()].concat(), p(3.0, 0.5)),
        ([s(1), s(2), t2::AND.to_vec(), s(1), s(0), t2::AND.to_vec()].concat(), p(1.0, 0.0)),
        ([s(0), s(0), t2::OR.to_vec(), s(0), s(3), t2::OR.to_vec()].concat(), p(0.0, 1.0)),
        ([s(4), s(0), t2::OR.to_vec(), s(0), s(0), t2::AND.to_vec()].concat(), p(1.0, 0.0)),
        ([s(0), t2::NOT.to_vec(), s(4), t2::NOT.to_vec()].concat(), p(1.0, 0.0)),
        ([s(2), s(2), t2::EQ.to_vec(), s(2), s(3), t2::EQ.to_vec()].concat(), p(1.0, 0.0)),
        // ifelse: s1 s2 v1 v2, s1 when v1 <= v2.
        (
            [
                s(10),
                s(20),
                s(1),
                s(1),
                t2::IFELSE.to_vec(),
                s(10),
                s(20),
                s(2),
                s(1),
                t2::IFELSE.to_vec(),
            ]
            .concat(),
            p(10.0, 20.0),
        ),
        ([s(1), s(2), s(3), t2::DROP.to_vec()].concat(), p(1.0, 2.0)),
        ([s(1), s(2), t2::EXCH.to_vec()].concat(), p(2.0, 1.0)),
        ([s(5), t2::DUP.to_vec()].concat(), p(5.0, 5.0)),
        ([s(4), s(5), s(1), t2::INDEX.to_vec(), t2::SUB.to_vec()].concat(), p(4.0, 1.0)),
        ([s(4), s(5), s(-1), t2::INDEX.to_vec(), t2::SUB.to_vec()].concat(), p(4.0, 0.0)),
        // roll: 1 2 3 by 1 is 3 1 2; by -1, 2 3 1; by 4, as by 1.
        (
            [s(1), s(2), s(3), s(3), s(1), t2::ROLL.to_vec(), t2::DROP.to_vec()].concat(),
            p(3.0, 1.0),
        ),
        (
            [s(1), s(2), s(3), s(3), s(-1), t2::ROLL.to_vec(), t2::DROP.to_vec()].concat(),
            p(2.0, 3.0),
        ),
        (
            [s(1), s(2), s(3), s(3), s(4), t2::ROLL.to_vec(), t2::DROP.to_vec()].concat(),
            p(3.0, 1.0),
        ),
        (
            [
                s(7),
                s(0),
                t2::PUT.to_vec(),
                s(8),
                s(31),
                t2::PUT.to_vec(),
                s(31),
                t2::GET.to_vec(),
                s(0),
                t2::GET.to_vec(),
            ]
            .concat(),
            p(8.0, 7.0),
        ),
        ([t2::RANDOM.to_vec(), s(0), t2::MUL.to_vec(), s(5)].concat(), p(0.0, 5.0)),
        ([t2::DOTSECTION.to_vec(), s(3), s(4)].concat(), p(3.0, 4.0)),
        // The transient array has 32 elements.
        ([s(7), s(32), t2::PUT.to_vec(), s(1), s(1)].concat(), Err(Error::Malformed)),
    ];
    for (prefix, expected) in cases {
        assert_eq!(moved_by(&prefix), expected, "{prefix:?}");
    }
}

#[test]
fn flex1_ties_go_vertical() {
    // Five deltas summing to (10, 10): a tie, so d6 is vertical and x returns to the start.
    let mut code = Vec::new();
    for v in [10, 10, 0, 0, 0, 0, 0, 0, 0, 0, 5] {
        code.extend(short(v));
    }
    code.extend(t2::FLEX1);
    let glyph = cs(&[&n(0), &n(0), RMOVETO, &code, ENDCHAR]);
    let font = Font::parse(font(&[cs(&[ENDCHAR]), glyph], &[SID_A], &[], &[])).unwrap();
    let ops = font.outline(1, &mut fuel()).unwrap().ops;
    assert_eq!(
        ops.get(2),
        Some(&Op::CurveTo(Point::new(10.0, 10.0), Point::new(10.0, 10.0), Point::new(0.0, 15.0)))
    );
}

#[test]
fn subroutine_bias_follows_the_index_size() {
    // Each size either side of the two boundaries: the subroutine at the end draws (1, 2).
    for count in [1239usize, 1240, 33899, 33900] {
        let mut subrs = vec![cs(&[RETURN]); count - 1];
        subrs.push(cs(&[&n(1), &n(2), RLINETO, RETURN]));
        let number = (count - 1) as i32 - spec_bias(count);
        let glyph = cs(&[&n(0), &n(0), RMOVETO, &n(number as i16), CALLSUBR, ENDCHAR]);
        let font = Font::parse(font(&[cs(&[ENDCHAR]), glyph], &[SID_A], &subrs, &[])).unwrap();
        let ops = font.outline(1, &mut fuel()).unwrap().ops;
        assert_eq!(ops.get(1), Some(&Op::LineTo(Point::new(1.0, 2.0))), "{count} subroutines");
    }
}

#[test]
fn only_the_first_stack_clearing_operator_carries_a_width() {
    // After a move has had its chance at a width, endchar's five arguments are not a width and
    // an accented glyph: they are malformed, and nothing is composed.
    let glyph = cs(&[&n(0), &n(0), RMOVETO, &n(9), &n(50), &n(30), &n(65), &n(0xC2), ENDCHAR]);
    let acute = cs(&[&n(0), &n(0), RMOVETO, ENDCHAR]);
    let font = accented(acute, glyph).unwrap();
    assert_eq!(
        font.outline(3, &mut fuel()),
        Ok(Outline { ops: vec![Op::MoveTo(Point::new(0.0, 0.0)), Op::Close] })
    );
}

#[test]
fn advances_are_helveticas_stated_or_default() {
    // PDFium's stand-in for Helvetica: published widths (Adobe's Helvetica.afm), some stated in
    // the charstring and some left to defaultWidthX, read in a few operators' fuel.
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fonts/foxit/FoxitSans.cff");
    #[expect(clippy::disallowed_methods, reason = "a test reads the repository's own font")]
    let font = Font::parse(std::fs::read(path).unwrap()).unwrap();
    for (name, width) in [
        ("space", 278.0),
        ("A", 667.0),
        ("W", 944.0),
        ("i", 222.0),
        ("a", 556.0),
        ("Aacute", 667.0),
    ] {
        let gid = font.glyph_by_name(name.as_bytes()).unwrap();
        assert_eq!(font.advance(gid, &mut Fuel::new(16)), Ok(width), "{name}");
    }
}

#[test]
fn what_a_font_makes_of_a_little_is_bounded() {
    // Two hundred font DICTs with two thousand subroutines each: no font has so many, and each list is held.
    let font = |fds: usize, subrs: usize| {
        Font::parse(assemble(&Spec {
            glyphs: vec![cs(&[ENDCHAR])],
            charset: Some(charset0(&[])),
            cid: Some(Cid {
                fd_subrs: vec![vec![cs(&[RETURN]); subrs]; fds],
                fd_select: vec![0, 0],
                extra: vec![],
            }),
            ..Spec::default()
        }))
        .map(|font| font.footprint())
    };
    assert!(font(2, 2000).unwrap() >= 2 * 2000 * 8);
    assert_eq!(font(200, 2000), Err(Error::Malformed));
}
