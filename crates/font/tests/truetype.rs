//! TrueType: real fonts read as designed, and hostile ones refused or bounded.
#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a test reads committed fonts and builds small ones byte by byte"
)]

use mainsheet_font::truetype::{CmapKind, Font, MAX_COMPOSITE_DEPTH};
use mainsheet_font::{Error, Fuel, Op, Outline, Point};
use proptest::prelude::*;

fn liberation(name: &str) -> Vec<u8> {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fonts/liberation").join(name);
    std::fs::read(path).unwrap()
}

/// Contours, and the bounding box of every point, of an outline.
fn shape(outline: &Outline) -> (usize, [f64; 4]) {
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut grow = |p: &mainsheet_font::Point| {
        bounds = [bounds[0].min(p.x), bounds[1].min(p.y), bounds[2].max(p.x), bounds[3].max(p.y)];
    };
    let mut contours = 0;
    for op in &outline.ops {
        match op {
            Op::MoveTo(p) => {
                contours += 1;
                grow(p);
            }
            Op::LineTo(p) => grow(p),
            Op::QuadTo(c, p) => {
                grow(c);
                grow(p);
            }
            Op::CurveTo(a, b, p) => {
                grow(a);
                grow(b);
                grow(p);
            }
            Op::Close => {}
        }
    }
    (contours, bounds)
}

fn fuel() -> Fuel {
    Fuel::new(1 << 20)
}

#[test]
fn liberation_sans_reads_with_helveticas_metrics() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.units_per_em(), 2048);
    assert!(font.glyph_count() > 2000);
    assert!(font.cmaps().any(|k| k == CmapKind::WindowsUnicode));
    let em = f64::from(font.units_per_em());
    // Helvetica's widths, in thousandths of an em: space 278, A 667, m 833.
    for (c, width) in [(' ', 278.0), ('A', 667.0), ('m', 833.0)] {
        let gid = font.lookup(CmapKind::WindowsUnicode, u32::from(c)).unwrap();
        let advance = f64::from(font.advance(gid).unwrap()) / em * 1000.0;
        assert!((advance - width).abs() < 1.0, "{c}: {advance}");
    }
}

#[test]
fn outlines_have_their_contours_and_extent() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    let gid = |c: char| font.lookup(CmapKind::WindowsUnicode, u32::from(c)).unwrap();
    let (contours, [x0, y0, x1, y1]) = shape(&font.outline(gid('O'), &mut fuel()).unwrap());
    assert_eq!(contours, 2, "O has an outside and an inside");
    assert!(x0 >= 0.0 && x1 < 1600.0 && y0 < 0.0 && y1 > 1400.0, "{x0} {y0} {x1} {y1}");
    let (contours, _) = shape(&font.outline(gid('i'), &mut fuel()).unwrap());
    assert_eq!(contours, 2, "i has a stem and a dot");
    // Every contour closes.
    let o = font.outline(gid('O'), &mut fuel()).unwrap();
    assert_eq!(
        o.ops.iter().filter(|op| matches!(op, Op::MoveTo(_))).count(),
        o.ops.iter().filter(|op| matches!(op, Op::Close)).count()
    );
    // A space has no outline.
    assert_eq!(font.outline(gid(' '), &mut fuel()).unwrap().ops.len(), 0);
}

#[test]
fn composite_glyphs_place_their_components() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    let gid = |c: char| font.lookup(CmapKind::WindowsUnicode, u32::from(c)).unwrap();
    let (a_contours, [_, _, _, a_top]) = shape(&font.outline(gid('A'), &mut fuel()).unwrap());
    let (contours, [_, _, _, top]) = shape(&font.outline(gid('Á'), &mut fuel()).unwrap());
    assert!(contours > a_contours, "the accent adds a contour");
    assert!(top > a_top + 100.0, "the accent sits above the A: {top} against {a_top}");
}

#[test]
fn codes_outside_a_map_map_to_nothing() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.lookup(CmapKind::WindowsUnicode, 0xE000), None, "private use");
    assert_eq!(font.lookup(CmapKind::WindowsUnicode, 0x1_F600), None, "beyond the BMP");
    assert_eq!(font.lookup(CmapKind::WindowsSymbol, 0x41), None, "no symbol map");
}

// --- hostile fonts, built by hand -----------------------------------------------------------

/// A minimal TrueType font with `glyphs` as its `glyf` entries (long `loca` offsets), whose
/// `loca` may be replaced with `loca`.
fn tiny(glyphs: &[Vec<u8>], loca: Option<Vec<u32>>) -> Vec<u8> {
    sfnt(glyphs, loca, None, None)
}

/// As [`tiny`], with a `cmap` table if given, and `count` in place of the glyph count in `maxp`
/// if given: a character-map test needs glyph ids past the glyphs it has outlines for.
fn sfnt(
    glyphs: &[Vec<u8>],
    loca: Option<Vec<u32>>,
    cmap: Option<Vec<u8>>,
    count: Option<u16>,
) -> Vec<u8> {
    let mut glyf = Vec::new();
    let mut offsets = vec![0u32];
    for g in glyphs {
        glyf.extend_from_slice(g);
        offsets.push(glyf.len() as u32);
    }
    let offsets = loca.unwrap_or(offsets);
    let n = glyphs.len() as u16;
    let mut head = vec![0u8; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());
    let mut maxp = vec![0u8; 6];
    maxp[0..4].copy_from_slice(&0x0000_5000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&count.unwrap_or(n).to_be_bytes());
    let mut hhea = vec![0u8; 36];
    hhea[34..36].copy_from_slice(&n.to_be_bytes());
    let hmtx: Vec<u8> = (0..n).flat_map(|_| [0x01, 0xf4, 0, 0]).collect();
    let loca: Vec<u8> = offsets.iter().flat_map(|o| o.to_be_bytes()).collect();
    // Sorted by tag, as the table directory should be.
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = cmap.map(|c| (b"cmap", c)).into_iter().collect();
    tables.extend([
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
    ]);
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += data.len();
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
    }
    out
}

/// A simple glyph: a triangle, all points on the curve, coordinates as words (each a delta
/// from the previous point).
fn triangle() -> Vec<u8> {
    let mut g = vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0]; // one contour, no box
    g.extend_from_slice(&2u16.to_be_bytes()); // last point 2
    g.extend_from_slice(&0u16.to_be_bytes()); // no instructions
    g.extend_from_slice(&[1, 1, 1]); // on-curve, word coordinates
    for x in [0i16, 500, -250] {
        g.extend_from_slice(&x.to_be_bytes());
    }
    for y in [0i16, 0, 700] {
        g.extend_from_slice(&y.to_be_bytes());
    }
    g
}

/// A composite glyph with one component, `component`, offset by (10, 20).
fn composite(component: u16) -> Vec<u8> {
    let mut g = vec![0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0];
    g.extend_from_slice(&0x0003u16.to_be_bytes()); // word args, xy values, last component
    g.extend_from_slice(&component.to_be_bytes());
    g.extend_from_slice(&10i16.to_be_bytes());
    g.extend_from_slice(&20i16.to_be_bytes());
    g
}

#[test]
fn a_hand_built_font_reads() {
    let data = tiny(&[triangle(), composite(0)], None);
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.advance(1), Some(500));
    let o = font.outline(0, &mut fuel()).unwrap();
    assert_eq!(o.ops.len(), 4, "move, two lines, close: {o:?}");
    let (_, [x0, y0, ..]) = shape(&font.outline(1, &mut fuel()).unwrap());
    // The triangle is (0, 0), (500, 0), (250, 700): coordinates are deltas from the last.
    assert_eq!((x0, y0), (10.0, 20.0), "the component, offset");
}

#[test]
fn a_glyph_that_includes_itself_stops_at_the_depth_limit() {
    let data = tiny(&[composite(0)], None);
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.outline(0, &mut fuel()), Err(Error::TooDeep));
    // Two glyphs including each other.
    let data = tiny(&[composite(1), composite(0)], None);
    assert_eq!(Font::parse(&data).unwrap().outline(0, &mut fuel()), Err(Error::TooDeep));
}

#[test]
fn offsets_and_counts_past_the_data_are_refused() {
    // loca points past glyf: where the glyph ends is no matter, where it starts is.
    let whole = tiny(&[triangle()], None);
    let whole = Font::parse(&whole).unwrap().outline(0, &mut fuel());
    let data = tiny(&[triangle()], Some(vec![0, 1_000_000]));
    assert_eq!(Font::parse(&data).unwrap().outline(0, &mut fuel()), whole);
    // One that starts past it is empty.
    let data = tiny(&[triangle()], Some(vec![1_000_000, 1_000_001]));
    assert_eq!(Font::parse(&data).unwrap().outline(0, &mut fuel()).unwrap().ops, []);
    // A glyph claiming 65535 points with a few bytes of data.
    let mut g = vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xfe, 0, 0, 1];
    g.extend_from_slice(&[0; 4]);
    let data = tiny(&[g], None);
    assert_eq!(Font::parse(&data).unwrap().outline(0, &mut fuel()), Err(Error::Truncated));
    // A glyph past the glyph count.
    let data = tiny(&[triangle()], None);
    assert_eq!(Font::parse(&data).unwrap().outline(7, &mut fuel()), Err(Error::Malformed));
    // A truncated font.
    let data = liberation("LiberationSans-Regular.ttf");
    assert!(Font::parse(&data[..200]).is_err());
    assert_eq!(Font::parse(b"OTTO and then nothing").err(), Some(Error::Unsupported));
}

#[test]
fn a_glyph_ends_at_the_tables_end_where_the_next_one_starts_before_it() {
    let len = triangle().len() as u32;
    let data = tiny(&[triangle(), triangle()], Some(vec![0, len, 0]));
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.outline(1, &mut fuel()), font.outline(0, &mut fuel()));
    assert_ne!(font.outline(1, &mut fuel()).unwrap().ops, []);
}

#[test]
fn the_first_font_of_a_collection_is_read() {
    // The font's own offsets count from the start of the file, so they move with it.
    const HEADER: u32 = 16;
    let mut font = tiny(&[triangle()], None);
    for record in font[12..12 + 6 * 16].as_chunks_mut::<16>().0 {
        let at = u32::from_be_bytes(record[8..12].try_into().unwrap()) + HEADER;
        record[8..12].copy_from_slice(&at.to_be_bytes());
    }
    let mut data = b"ttcf".to_vec();
    for word in [0x0001_0000, 1, HEADER] {
        data.extend_from_slice(&word.to_be_bytes()); // version, count, the first font's place
    }
    data.extend_from_slice(&font);
    let font = Font::parse(&data).unwrap();
    assert_ne!(font.outline(0, &mut fuel()).unwrap().ops, []);
    // Cut off before that place, or with a place past the end.
    assert!(Font::parse(&data[..12]).is_err());
    assert!(Font::parse(b"ttcf\0\x01\0\0\0\0\0\x01\xff\xff\xff\xff").is_err());
}

#[test]
fn a_glyph_stands_where_its_side_bearing_puts_it() {
    // The least x that a glyph states, at byte 2; the fonts made here have side bearings of 0.
    let stating = |mut glyph: Vec<u8>, least: i16| {
        glyph[2..4].copy_from_slice(&least.to_be_bytes());
        glyph
    };
    let start = |data: &[u8], gid| match Font::parse(data).unwrap().outline(gid, &mut fuel()) {
        Ok(ref o) if let Some(Op::MoveTo(p)) = o.ops.first() => (p.x, p.y),
        Ok(_) | Err(_) => (f64::NAN, 0.0),
    };
    let leaning = stating(triangle(), 30);
    assert_eq!(start(&tiny(&[triangle()], None), 0), (0.0, 0.0));
    assert_eq!(start(&tiny(std::slice::from_ref(&leaning), None), 0), (-30.0, 0.0));
    // A composite, whose part is put at (10, 20), goes by its own, or by its part's if that says so.
    let whole = stating(composite(0), 4);
    assert_eq!(start(&tiny(&[leaning.clone(), whole.clone()], None), 1), (6.0, 20.0));
    let mut by_part = whole;
    by_part[10] |= 0x02; // USE_MY_METRICS
    assert_eq!(start(&tiny(&[leaning.clone(), by_part], None), 1), (-20.0, 20.0));
    // One that takes itself for the measure ends.
    let mut itself = composite(0);
    itself[10] |= 0x02;
    let circle = tiny(&[itself], None);
    assert_eq!(Font::parse(&circle).unwrap().outline(0, &mut fuel()), Err(Error::TooDeep));
    // Past the long ones, side bearings are listed alone: here at what was the second advance, 500.
    let mut data = tiny(&[triangle(), leaning], None);
    let hhea = data.windows(4).position(|w| w == b"hhea").unwrap();
    let at = u32::from_be_bytes(data[hhea + 8..hhea + 12].try_into().unwrap()) as usize;
    data[at + 34..at + 36].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(start(&data, 1), (470.0, 0.0));
}

#[test]
fn a_font_whose_head_says_nothing_usable_is_refused() {
    let data = tiny(&[triangle()], None);
    let head = data.windows(4).position(|w| w == b"head").unwrap();
    let at = u32::from_be_bytes(data[head + 8..head + 12].try_into().unwrap()) as usize;
    let with = |magic: u32, units: u16| {
        let mut data = data.clone();
        data[at + 12..at + 16].copy_from_slice(&magic.to_be_bytes());
        data[at + 18..at + 20].copy_from_slice(&units.to_be_bytes());
        Font::parse(&data).map(|f| f.units_per_em())
    };
    assert_eq!(with(0x5F0F_3CF5, 1000), Ok(1000));
    assert_eq!(with(0, 1000), Ok(1000), "only the magic is wrong");
    assert!(with(0x5F0F_3CF5, 5).is_ok(), "only the units are");
    assert_eq!(with(0, 5), Err(Error::Malformed), "it is no head");
}

#[test]
fn glyphs_have_the_names_that_post_gives_them() {
    let with = |post: &[u8], count: u16| {
        let mut data = sfnt(&[triangle()], None, None, Some(count));
        let at = data.len() as u32;
        data.extend_from_slice(post);
        let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
        let mut out = data[..4].to_vec();
        out.extend_from_slice(&(tables as u16 + 1).to_be_bytes());
        out.extend_from_slice(&data[6..12]);
        // One record more moves every table down by its length.
        for record in data[12..12 + 16 * tables].as_chunks::<16>().0 {
            let to = u32::from_be_bytes(record[8..12].try_into().unwrap()) + 16;
            out.extend_from_slice(&record[..8]);
            out.extend_from_slice(&to.to_be_bytes());
            out.extend_from_slice(&record[12..]);
        }
        out.extend_from_slice(b"post\0\0\0\0");
        out.extend_from_slice(&(at + 16).to_be_bytes());
        out.extend_from_slice(&(post.len() as u32).to_be_bytes());
        out.extend_from_slice(&data[12 + 16 * tables..]);
        out
    };
    let mut post = 0x0001_0000u32.to_be_bytes().to_vec();
    post.resize(32, 0);
    // Version 1: the standard order, as far as there are glyphs. A is the 37th.
    let data = with(&post, 40);
    let font = Font::parse(&data).unwrap();
    assert_eq!(font.names().get(&b"A"[..]), Some(&36));
    assert_eq!(font.names().get(&b"Z"[..]), None);
    // Version 2: by number, from 258 on the font's own names. The last is cut off.
    post[0..4].copy_from_slice(&0x0002_0000u32.to_be_bytes());
    for word in [4u16, 0, 259, 36, 260] {
        post.extend_from_slice(&word.to_be_bytes()); // a count, then a number for each glyph
    }
    post.extend_from_slice(b"\x03one\x03two\x09thr");
    let data = with(&post, 4);
    let font = Font::parse(&data).unwrap();
    let names = font.names();
    assert_eq!(names.get(&b"two"[..]), Some(&1));
    assert_eq!(names.get(&b"A"[..]), Some(&2));
    assert_eq!(names.get(&b"one"[..]), None, "no glyph has it");
    assert_eq!(names.len(), 3, "{names:?}");
    // Version 3 has none.
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    assert!(Font::parse(&with(&post, 4)).unwrap().names().is_empty());
}

#[test]
fn fuel_bounds_the_work() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    let gid = font.lookup(CmapKind::WindowsUnicode, u32::from('O')).unwrap();
    assert_eq!(font.outline(gid, &mut Fuel::new(5)), Err(Error::Exhausted));
}

// --- simple glyphs, encoded and expected from the spec ----------------------------------------
//
// The flag bits are the OpenType spec's (`glyf` table, "Simple glyph description"); the
// expected outlines follow its description of contours: a point is on or off the curve, two
// off-curve points in a row imply an on-curve point midway, and every contour is closed.

/// Flag bit 0: the point is on the curve.
const ON_CURVE_POINT: u8 = 0x01;
/// Flag bit 1: the x delta is one unsigned byte, its sign given by bit 4.
const X_SHORT_VECTOR: u8 = 0x02;
/// Flag bit 2: the y delta is one unsigned byte, its sign given by bit 5.
const Y_SHORT_VECTOR: u8 = 0x04;
/// Flag bit 3: the next byte says how many more points have this flag.
const REPEAT_FLAG: u8 = 0x08;
/// Flag bit 4: with bit 1, the byte is positive; without, x repeats the previous x.
const X_IS_SAME_OR_POSITIVE: u8 = 0x10;
/// Flag bit 5: with bit 2, the byte is positive; without, y repeats the previous y.
const Y_IS_SAME_OR_POSITIVE: u8 = 0x20;

/// One coordinate delta, in each of the forms a simple glyph may write it.
#[derive(Debug, Clone, Copy)]
enum Delta {
    /// A byte, added.
    ShortPositive(u8),
    /// A byte, subtracted.
    ShortNegative(u8),
    /// Nothing written: the same as the previous point.
    Same,
    /// A signed 16-bit word.
    Word(i16),
}

impl Delta {
    fn value(self) -> i32 {
        match self {
            Self::ShortPositive(b) => i32::from(b),
            Self::ShortNegative(b) => -i32::from(b),
            Self::Same => 0,
            Self::Word(w) => i32::from(w),
        }
    }

    /// The flag bits for this form, given the axis's short and same-or-positive bits.
    fn flag(self, short: u8, same: u8) -> u8 {
        match self {
            Self::ShortPositive(_) => short | same,
            Self::ShortNegative(_) => short,
            Self::Same => same,
            Self::Word(_) => 0,
        }
    }

    fn write(self, out: &mut Vec<u8>) {
        match self {
            Self::ShortPositive(b) | Self::ShortNegative(b) => out.push(b),
            Self::Same => {}
            Self::Word(w) => out.extend_from_slice(&w.to_be_bytes()),
        }
    }
}

/// A point of a simple glyph as written: on the curve or not, and its x and y deltas.
type Written = (bool, Delta, Delta);

/// A simple glyph of `contours`, with `instructions`, its flags in runs: each run of equal flags
/// is written with a repeat count or flag by flag, by turns as `repeat` says.
fn simple_glyph(contours: &[Vec<Written>], instructions: &[u8], repeat: &[bool]) -> Vec<u8> {
    let mut g = i16::try_from(contours.len()).unwrap().to_be_bytes().to_vec();
    g.extend_from_slice(&[0; 8]); // the bounding box, which an outline does not use
    let mut count = 0usize;
    for contour in contours {
        count += contour.len();
        g.extend_from_slice(&((count - 1) as u16).to_be_bytes());
    }
    g.extend_from_slice(&(instructions.len() as u16).to_be_bytes());
    g.extend_from_slice(instructions);
    let points: Vec<Written> = contours.iter().flatten().copied().collect();
    let flags: Vec<u8> = points
        .iter()
        .map(|&(on, x, y)| {
            (if on { ON_CURVE_POINT } else { 0 })
                | x.flag(X_SHORT_VECTOR, X_IS_SAME_OR_POSITIVE)
                | y.flag(Y_SHORT_VECTOR, Y_IS_SAME_OR_POSITIVE)
        })
        .collect();
    let (mut i, mut runs) = (0, 0);
    while i < flags.len() {
        let run = flags[i..].iter().take_while(|&&f| f == flags[i]).count();
        if repeat[runs % repeat.len()] {
            // A run of one is written with a repeat count of zero, which is allowed.
            g.extend_from_slice(&[flags[i] | REPEAT_FLAG, (run - 1) as u8]);
        } else {
            g.extend(std::iter::repeat_n(flags[i], run));
        }
        i += run;
        runs += 1;
    }
    for &(_, x, _) in &points {
        x.write(&mut g);
    }
    for &(_, _, y) in &points {
        y.write(&mut g);
    }
    g
}

/// One contour of on- and off-curve points as outline operations, as the spec describes it.
///
/// The contour is first made explicit: an on-curve point goes midway between each two off-curve
/// neighbours, the last and first included. It starts at its first point if that is on the
/// curve, or else at the on-curve point before it (the last point, or the implied one between
/// the last and first). From there each on-curve point is a line and each off-curve point the
/// control of a curve to the next; the line back to the start is the close.
fn contour_by_spec(points: &[(Point, bool)], ops: &mut Vec<Op>) {
    let n = points.len();
    let mut explicit: Vec<(Point, bool)> = Vec::new();
    for (i, &(p, on)) in points.iter().enumerate() {
        let (before, before_on) = points[(i + n - 1) % n];
        if !on && !before_on {
            let mid = Point::new(f64::midpoint(before.x, p.x), f64::midpoint(before.y, p.y));
            explicit.push((mid, true));
        }
        explicit.push((p, on));
    }
    let m = explicit.len();
    let start = if explicit[0].1 { 0 } else { m - 1 };
    ops.push(Op::MoveTo(explicit[start].0));
    let mut k = 1;
    while k < m {
        let (p, on) = explicit[(start + k) % m];
        if on {
            ops.push(Op::LineTo(p));
            k += 1;
        } else {
            ops.push(Op::QuadTo(p, explicit[(start + k + 1) % m].0));
            k += 2;
        }
    }
    ops.push(Op::Close);
}

/// The outline of a simple glyph of `contours`, by the spec.
fn simple_by_spec(contours: &[Vec<Written>]) -> Vec<Op> {
    let (mut x, mut y) = (0, 0);
    let mut ops = Vec::new();
    for contour in contours {
        let points: Vec<(Point, bool)> = contour
            .iter()
            .map(|&(on, dx, dy)| {
                x += dx.value();
                y += dy.value();
                (Point::new(f64::from(x), f64::from(y)), on)
            })
            .collect();
        contour_by_spec(&points, &mut ops);
    }
    ops
}

fn outline_of(glyph: Vec<u8>) -> Outline {
    Font::parse(tiny(&[glyph], None)).unwrap().outline(0, &mut fuel()).unwrap()
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

#[test]
fn off_curve_points_imply_on_curve_points_between_them() {
    use Delta::{Same, ShortNegative, ShortPositive, Word};
    // Four off-curve points round a square: every on-curve point is implied, and the contour
    // starts midway between the last and the first.
    let square = vec![
        (false, Same, Same),
        (false, ShortPositive(100), Same),
        (false, Same, Word(100)),
        (false, ShortNegative(100), Same),
    ];
    let expected = vec![
        Op::MoveTo(pt(0.0, 50.0)),
        Op::QuadTo(pt(0.0, 0.0), pt(50.0, 0.0)),
        Op::QuadTo(pt(100.0, 0.0), pt(100.0, 50.0)),
        Op::QuadTo(pt(100.0, 100.0), pt(50.0, 100.0)),
        Op::QuadTo(pt(0.0, 100.0), pt(0.0, 50.0)),
        Op::Close,
    ];
    assert_eq!(outline_of(simple_glyph(&[square], &[], &[false])).ops, expected);
    // Starting off the curve with the last point on it: the contour starts at the last point.
    let hook = vec![
        (false, Same, Same),
        (true, ShortPositive(100), Same),
        (true, ShortNegative(100), ShortPositive(100)),
    ];
    let expected =
        vec![Op::MoveTo(pt(0.0, 100.0)), Op::QuadTo(pt(0.0, 0.0), pt(100.0, 0.0)), Op::Close];
    assert_eq!(outline_of(simple_glyph(&[hook], &[], &[false])).ops, expected);
    // A lone off-curve point is a curve from itself to itself.
    let dot = vec![(false, Word(-7), ShortPositive(3))];
    let expected =
        vec![Op::MoveTo(pt(-7.0, 3.0)), Op::QuadTo(pt(-7.0, 3.0), pt(-7.0, 3.0)), Op::Close];
    assert_eq!(outline_of(simple_glyph(&[dot], &[], &[true])).ops, expected);
}

fn delta() -> impl Strategy<Value = Delta> {
    prop_oneof![
        any::<u8>().prop_map(Delta::ShortPositive),
        any::<u8>().prop_map(Delta::ShortNegative),
        Just(Delta::Same),
        // Words small enough that no coordinate of 28 points leaves 16 bits.
        (-1000i16..=1000).prop_map(Delta::Word),
    ]
}

// --- composite glyphs -----------------------------------------------------------------------
//
// Flag bits from the OpenType spec, `glyf` table, "Composite glyph description".

/// Composite flag bit 0: the arguments are words, not bytes.
const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
/// Composite flag bit 1: the arguments are an x and y offset, not point numbers.
const ARGS_ARE_XY_VALUES: u16 = 0x0002;
/// Composite flag bit 3: one `F2Dot14` scale for both axes follows.
const WE_HAVE_A_SCALE: u16 = 0x0008;
/// Composite flag bit 5: another component follows this one.
const MORE_COMPONENTS: u16 = 0x0020;
/// Composite flag bit 6: an x scale and a y scale follow, as `F2Dot14`.
const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
/// Composite flag bit 7: a 2×2 matrix follows, as four `F2Dot14` values.
const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;

/// A component's two arguments, as written.
#[derive(Debug, Clone, Copy)]
enum Args {
    Bytes(i8, i8),
    Words(i16, i16),
}

/// A component's transform, as its raw `F2Dot14` words.
#[derive(Debug, Clone, Copy)]
enum Transform {
    Identity,
    Scale(i16),
    XyScale(i16, i16),
    /// xscale, scale01, scale10, yscale, in the order written.
    TwoByTwo([i16; 4]),
}

/// One component record: glyph `gid` placed by `args` (an offset if `xy`, else point numbers).
fn component(gid: u16, args: Args, xy: bool, transform: Transform, more: bool) -> Vec<u8> {
    let mut flags = if xy { ARGS_ARE_XY_VALUES } else { 0 };
    if more {
        flags |= MORE_COMPONENTS;
    }
    let mut tail = Vec::new();
    match args {
        Args::Bytes(a, b) => tail.extend_from_slice(&[a.cast_unsigned(), b.cast_unsigned()]),
        Args::Words(a, b) => {
            flags |= ARG_1_AND_2_ARE_WORDS;
            tail.extend_from_slice(&a.to_be_bytes());
            tail.extend_from_slice(&b.to_be_bytes());
        }
    }
    let scales: Vec<i16> = match transform {
        Transform::Identity => vec![],
        Transform::Scale(s) => {
            flags |= WE_HAVE_A_SCALE;
            vec![s]
        }
        Transform::XyScale(x, y) => {
            flags |= WE_HAVE_AN_X_AND_Y_SCALE;
            vec![x, y]
        }
        Transform::TwoByTwo(m) => {
            flags |= WE_HAVE_A_TWO_BY_TWO;
            m.to_vec()
        }
    };
    tail.extend(scales.iter().flat_map(|s| s.to_be_bytes()));
    let mut out = flags.to_be_bytes().to_vec();
    out.extend_from_slice(&gid.to_be_bytes());
    out.extend(tail);
    out
}

/// A composite glyph of `components`, each a [`component`] record.
fn composite_glyph(components: &[Vec<u8>]) -> Vec<u8> {
    let mut g = (-1i16).to_be_bytes().to_vec();
    g.extend_from_slice(&[0; 8]); // the bounding box
    g.extend(components.iter().flatten());
    g
}

/// The triangle's points, as [`triangle`] writes them.
const TRIANGLE: [(f64, f64); 3] = [(0.0, 0.0), (500.0, 0.0), (250.0, 700.0)];

/// The triangle under `[a, b, c, d]` and offset `(e, f)`, by the spec: x' = a·x + c·y + e,
/// y' = b·x + d·y + f.
fn triangle_under(m: [f64; 4], (dx, dy): (f64, f64)) -> Vec<Op> {
    let [xx, xy, yx, yy] = m;
    let at = |(x, y): (f64, f64)| pt(xx * x + yx * y + dx, xy * x + yy * y + dy);
    vec![
        Op::MoveTo(at(TRIANGLE[0])),
        Op::LineTo(at(TRIANGLE[1])),
        Op::LineTo(at(TRIANGLE[2])),
        Op::Close,
    ]
}

/// A component's arguments and transform, and the matrix and offset they stand for.
type Case = (Args, Transform, [f64; 4], (f64, f64));

#[test]
fn component_transforms_read_as_f2dot14_and_offsets_as_signed() {
    // F2Dot14 values from the spec's table of examples: 0x7fff is 1.999939…, 0x8000 is -2.0,
    // 0x0001 is 1/16384, 0xffff is -1/16384.
    let cases: [Case; 6] = [
        (Args::Bytes(-3, 100), Transform::Identity, [1.0, 0.0, 0.0, 1.0], (-3.0, 100.0)),
        (Args::Bytes(127, -128), Transform::Scale(0x2000), [0.5, 0.0, 0.0, 0.5], (127.0, -128.0)),
        (
            Args::Words(-300, 1000),
            Transform::XyScale(-0x4000, 0x7fff),
            [-1.0, 0.0, 0.0, 1.999_938_964_843_75],
            (-300.0, 1000.0),
        ),
        (
            Args::Words(-32768, 32767),
            Transform::TwoByTwo([0x2000, -0x1000, 0x7fff, -0x8000]),
            [0.5, -0.25, 1.999_938_964_843_75, -2.0],
            (-32768.0, 32767.0),
        ),
        (
            Args::Bytes(0, -1),
            Transform::TwoByTwo([0x0001, -0x0001, 0x4000, 0x7000]),
            [0.000_061_035_156_25, -0.000_061_035_156_25, 1.0, 1.75],
            (0.0, -1.0),
        ),
        (Args::Words(5, 6), Transform::Scale(-0x4000), [-1.0, 0.0, 0.0, -1.0], (5.0, 6.0)),
    ];
    for (args, transform, m, offset) in cases {
        let glyph = composite_glyph(&[component(0, args, true, transform, false)]);
        let font = Font::parse(tiny(&[triangle(), glyph], None)).unwrap();
        let o = font.outline(1, &mut fuel()).unwrap();
        assert_eq!(o.ops, triangle_under(m, offset), "{args:?} {transform:?}");
    }
}

#[test]
fn nested_components_compose_their_transforms() {
    // Glyph 1 is the triangle under one matrix and offset, glyph 2 is glyph 1 under another:
    // each point goes through the first, then the second. No coefficient is ±1 or 2, so a
    // product mistaken for a sum or a quotient shows.
    let first = Transform::TwoByTwo([0x2000, 0x1000, -0x1000, 0x6000]);
    let second = Transform::TwoByTwo([-0x3000, 0x0800, 0x2800, 0x5000]);
    let (m1, t1) = ([0.5, 0.25, -0.25, 1.5], (30.0, -40.0));
    let (m2, t2) = ([-0.75, 0.125, 0.625, 1.25], (-7.0, 11.0));
    let glyphs = [
        triangle(),
        composite_glyph(&[component(0, Args::Words(30, -40), true, first, false)]),
        composite_glyph(&[component(1, Args::Bytes(-7, 11), true, second, false)]),
    ];
    let font = Font::parse(tiny(&glyphs, None)).unwrap();
    let apply = |[a, b, c, d]: [f64; 4], (e, f): (f64, f64), p: Point| {
        pt(a * p.x + c * p.y + e, b * p.x + d * p.y + f)
    };
    let expected: Vec<Op> = triangle_under(m1, t1)
        .into_iter()
        .map(|op| match op {
            Op::MoveTo(p) => Op::MoveTo(apply(m2, t2, p)),
            Op::LineTo(p) => Op::LineTo(apply(m2, t2, p)),
            other @ (Op::QuadTo(..) | Op::CurveTo(..) | Op::Close) => other,
        })
        .collect();
    assert_eq!(font.outline(2, &mut fuel()).unwrap().ops, expected);
}

#[test]
fn point_matched_components_align_their_points() {
    // The second component's arguments are point numbers: its point 1 goes on the composite's
    // point 1. Both are the triangle's (500, 0), so the copy lands on the first, unmoved; read
    // as an offset, the arguments would move it by (1, 1).
    let glyph = composite_glyph(&[
        component(0, Args::Bytes(0, 0), true, Transform::Identity, true),
        component(0, Args::Bytes(1, 1), false, Transform::Identity, false),
    ]);
    let font = Font::parse(tiny(&[triangle(), glyph], None)).unwrap();
    let one = triangle_under([1.0, 0.0, 0.0, 1.0], (0.0, 0.0));
    let both: Vec<Op> = one.iter().chain(&one).copied().collect();
    assert_eq!(font.outline(1, &mut fuel()).unwrap().ops, both);
}

#[test]
fn components_nest_to_the_depth_limit_and_no_further() {
    // Glyph k (k ≥ 1) is glyph k - 1 moved by (10, 20): glyph MAX_COMPOSITE_DEPTH has the
    // triangle that many levels down.
    let depth = MAX_COMPOSITE_DEPTH as u16;
    let mut glyphs = vec![triangle()];
    glyphs.extend((0..=depth).map(composite));
    let font = Font::parse(tiny(&glyphs, None)).unwrap();
    let k = f64::from(depth);
    let o = font.outline(depth, &mut fuel()).unwrap();
    assert_eq!(o.ops, triangle_under([1.0, 0.0, 0.0, 1.0], (10.0 * k, 20.0 * k)));
    assert_eq!(font.outline(depth + 1, &mut fuel()), Err(Error::TooDeep));
}

// --- character maps -------------------------------------------------------------------------
//
// Subtables as the OpenType spec (`cmap` table) lays them out, each format's mapping modelled
// from its description there.

/// The glyph count of the fonts the character-map tests build: every 16-bit glyph id but
/// 0xffff is in range, so the map alone decides what a code gives.
const MANY_GLYPHS: u16 = u16::MAX;

/// A `cmap` table of `(platform, encoding, subtable)` records, the subtables in that order.
fn cmap_table(subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = 0u16.to_be_bytes().to_vec(); // version
    out.extend_from_slice(&(subtables.len() as u16).to_be_bytes());
    let mut offset = 4 + 8 * subtables.len();
    for (platform, encoding, data) in subtables {
        out.extend_from_slice(&platform.to_be_bytes());
        out.extend_from_slice(&encoding.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        offset += data.len();
    }
    for (_, _, data) in subtables {
        out.extend_from_slice(data);
    }
    out
}

fn with_cmap(subtables: &[(u16, u16, Vec<u8>)], count: u16) -> Vec<u8> {
    sfnt(&[triangle()], None, Some(cmap_table(subtables)), Some(count))
}

/// What `lookup` should give for a map's glyph: nothing for glyph 0 (`.notdef`, the missing
/// glyph) or a glyph past the font's count.
fn in_font(glyph: Option<u32>, count: u16) -> Option<u16> {
    glyph.filter(|&g| g != 0 && g < u32::from(count)).map(|g| g as u16)
}

fn format0(glyphs: &[u8; 256]) -> Vec<u8> {
    let mut t = Vec::new();
    for word in [0u16, 262, 0] {
        t.extend_from_slice(&word.to_be_bytes()); // format, length, language
    }
    t.extend_from_slice(glyphs);
    t
}

fn format6(first: u16, glyphs: &[u16]) -> Vec<u8> {
    let len = 10 + 2 * glyphs.len() as u16;
    let mut t = Vec::new();
    for word in [6, len, 0, first, glyphs.len() as u16] {
        t.extend_from_slice(&word.to_be_bytes());
    }
    t.extend(glyphs.iter().flat_map(|g| g.to_be_bytes()));
    t
}

/// Format 12 groups: first code, last code, glyph of the first code.
fn format12(groups: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut t = 12u16.to_be_bytes().to_vec();
    t.extend_from_slice(&0u16.to_be_bytes()); // reserved
    for word in [16 + 12 * groups.len() as u32, 0, groups.len() as u32] {
        t.extend_from_slice(&word.to_be_bytes()); // length, language, group count
    }
    for &(start, end, glyph) in groups {
        for word in [start, end, glyph] {
            t.extend_from_slice(&word.to_be_bytes());
        }
    }
    t
}

fn format12_by_spec(groups: &[(u32, u32, u32)], code: u32) -> Option<u32> {
    let &(start, _, glyph) = groups.iter().find(|&&(s, e, _)| s <= code && code <= e)?;
    Some(glyph + (code - start))
}

/// A format 4 segment: codes `start..=end`, mapped by adding `delta`, or through `glyphs` (one
/// per code) and then adding `delta` to any that is not 0.
#[derive(Debug, Clone)]
struct Segment {
    start: u16,
    end: u16,
    delta: u16,
    glyphs: Option<Vec<u16>>,
}

/// The segment the spec requires last: 0xffff alone, mapped to glyph 0.
fn terminator() -> Segment {
    Segment { start: 0xffff, end: 0xffff, delta: 1, glyphs: None }
}

fn format4(segments: &[Segment]) -> Vec<u8> {
    let n = segments.len() as u16;
    let search = 2 * (1u16 << n.ilog2());
    let header = [4, 0, 0, 2 * n, search, n.ilog2() as u16, 2 * n - search];
    let mut t: Vec<u8> = header.iter().flat_map(|w| w.to_be_bytes()).collect();
    let words = |t: &mut Vec<u8>, w: &mut dyn Iterator<Item = u16>| {
        t.extend(w.flat_map(u16::to_be_bytes));
    };
    words(&mut t, &mut segments.iter().map(|s| s.end));
    t.extend_from_slice(&[0, 0]); // reservedPad
    words(&mut t, &mut segments.iter().map(|s| s.start));
    words(&mut t, &mut segments.iter().map(|s| s.delta));
    // idRangeOffset: bytes from the entry itself to the segment's first glyph in the array that
    // follows the idRangeOffset entries.
    let mut array: Vec<u16> = Vec::new();
    let mut ranges = Vec::new();
    for (i, s) in segments.iter().enumerate() {
        ranges.push(s.glyphs.as_ref().map_or(0, |g| {
            let at = 2 * (segments.len() - i) + 2 * array.len();
            array.extend(g);
            at as u16
        }));
    }
    words(&mut t, &mut ranges.into_iter());
    words(&mut t, &mut array.into_iter());
    let len = t.len() as u16;
    t[2..4].copy_from_slice(&len.to_be_bytes());
    t
}

fn format4_by_spec(segments: &[Segment], code: u32) -> Option<u32> {
    let code = u16::try_from(code).ok()?;
    // The first segment whose end is at or past the code; the code must be at or past its start.
    let s = segments.iter().find(|s| s.end >= code).filter(|s| s.start <= code)?;
    let glyph = match &s.glyphs {
        None => code.wrapping_add(s.delta),
        Some(g) => match g[usize::from(code - s.start)] {
            0 => 0,
            g => g.wrapping_add(s.delta),
        },
    };
    Some(u32::from(glyph))
}

/// The codes at and either side of each of `bounds`.
fn around(bounds: impl IntoIterator<Item = u32>) -> Vec<u32> {
    bounds.into_iter().flat_map(|b| [b.saturating_sub(1), b, b.saturating_add(1)]).collect()
}

#[test]
fn format_0_maps_each_byte() {
    let mut glyphs = [0u8; 256];
    for (code, g) in glyphs.iter_mut().enumerate() {
        *g = (code as u8).wrapping_mul(7).wrapping_add(3);
    }
    glyphs[0x41] = 0;
    let font = with_cmap(&[(1, 0, format0(&glyphs))], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    for code in 0..256 {
        let expected = in_font(Some(u32::from(glyphs[code as usize])), MANY_GLYPHS);
        assert_eq!(font.lookup(CmapKind::MacRoman, code), expected, "{code:#x}");
    }
    assert_eq!(font.lookup(CmapKind::MacRoman, 256), None, "past the byte range");
}

#[test]
fn format_4_maps_by_delta_and_through_the_glyph_array() {
    let segments = [
        // 'A' + 0xffc3 is 0x10004, which is glyph 4: the delta is added modulo 65536.
        Segment { start: 0x41, end: 0x43, delta: 0xffc3, glyphs: None },
        // Through the array: 10 + 3; a 0 there stays 0, the delta not added; 0xffff + 3 wraps.
        Segment { start: 0x50, end: 0x52, delta: 3, glyphs: Some(vec![10, 0, 0xffff]) },
        Segment { start: 0x1000, end: 0x1000, delta: 0, glyphs: None },
        terminator(),
    ];
    let font = with_cmap(&[(3, 1, format4(&segments))], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    let cases = [
        (0x40, None),
        (0x41, Some(4)),
        (0x43, Some(6)),
        (0x44, None),
        (0x4f, None),
        (0x50, Some(13)),
        (0x51, None),
        (0x52, Some(2)),
        (0x53, None),
        (0x0fff, None),
        (0x1000, Some(0x1000)),
        (0x1001, None),
        (0xfffe, None),
        (0xffff, None),
        (0x1_0041, None),
    ];
    for (code, expected) in cases {
        assert_eq!(font.lookup(CmapKind::WindowsUnicode, code), expected, "{code:#x}");
    }
}

#[test]
fn format_4_out_of_order_is_read_all_the_same() {
    // The last segment comes first: a search by halves finds nothing after it.
    let one = |code: u16, glyph: u16| Segment {
        start: code,
        end: code,
        delta: glyph.wrapping_sub(code),
        glyphs: None,
    };
    let table = format4(&[terminator(), one(0x41, 7), one(0x30, 5)]);
    let font = with_cmap(&[(3, 1, table)], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    let got = [0x41, 0x30, 0x31].map(|c| font.lookup(CmapKind::WindowsUnicode, c));
    assert_eq!(got, [Some(7), Some(5), None]);
}

#[test]
fn format_6_maps_its_range_only() {
    // Two words follow the subtable, outside its range: a code just past it must not read them.
    let mut table = format6(0x20, &[5, 6, 7]);
    table.extend_from_slice(&[0, 9, 0, 9]);
    let font = with_cmap(&[(3, 1, table)], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    let cases =
        [(0, None), (0x1f, None), (0x20, Some(5)), (0x22, Some(7)), (0x23, None), (0x1_0020, None)];
    for (code, expected) in cases {
        assert_eq!(font.lookup(CmapKind::WindowsUnicode, code), expected, "{code:#x}");
    }
}

#[test]
fn format_12_maps_groups_from_their_start_glyphs() {
    let groups = [(0x20, 0x22, 5), (0x100, 0x100, 9), (0x400, 0x40f, 0), (0x1_f600, 0x1_f64f, 300)];
    let font = with_cmap(&[(3, 10, format12(&groups))], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    let bounds = groups.iter().flat_map(|&(s, e, _)| [s, e]).chain([0, 0x10_ffff]);
    for code in around(bounds) {
        let expected = in_font(format12_by_spec(&groups, code), MANY_GLYPHS);
        assert_eq!(font.lookup(CmapKind::Unicode, code), expected, "{code:#x}");
    }
    assert_eq!(font.lookup(CmapKind::Unicode, 0x1_f601), Some(301));
    assert_eq!(font.lookup(CmapKind::Unicode, 0x401), Some(1), "start glyph 0, offset 1");
}

#[test]
fn lookup_gives_nothing_for_glyph_0_or_past_the_glyph_count() {
    // Three glyphs; codes 0x41..=0x44 map to glyphs 0, 1, 2 and 3.
    let glyphs = vec![triangle(); 3];
    let font = sfnt(&glyphs, None, Some(cmap_table(&[(3, 1, format6(0x41, &[0, 1, 2, 3]))])), None);
    let font = Font::parse(&font).unwrap();
    let got: Vec<_> = (0x41..=0x44).map(|c| font.lookup(CmapKind::WindowsUnicode, c)).collect();
    assert_eq!(got, [None, Some(1), Some(2), None]);
}

#[test]
fn each_kind_of_map_is_found_by_platform_and_encoding() {
    // Each subtable maps 'A' (or 0xf041, for the symbol map) to its own glyph. A second map of a
    // kind already listed, and a platform no renderer uses, are passed over.
    let subtables = [
        (0, 3, format6(0x41, &[10])),
        (2, 0, format6(0x41, &[99])),
        (1, 0, format6(0x41, &[11])),
        (3, 0, format6(0xf041, &[12])),
        (3, 1, format6(0x41, &[13])),
        (3, 10, format12(&[(0x41, 0x41, 14)])),
        (0, 4, format6(0x41, &[15])),
    ];
    let font = with_cmap(&subtables, MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    let kinds: Vec<_> = font.cmaps().collect();
    let listed =
        [CmapKind::Unicode, CmapKind::MacRoman, CmapKind::WindowsSymbol, CmapKind::WindowsUnicode];
    assert_eq!(kinds, listed);
    assert_eq!(font.lookup(CmapKind::Unicode, 0x41), Some(10));
    assert_eq!(font.lookup(CmapKind::MacRoman, 0x41), Some(11));
    assert_eq!(font.lookup(CmapKind::WindowsSymbol, 0xf041), Some(12));
    assert_eq!(font.lookup(CmapKind::WindowsUnicode, 0x41), Some(13));
    // Platform 3 encoding 10 is Unicode too, when it comes first.
    let font = with_cmap(&[(3, 10, format12(&[(0x41, 0x41, 14)]))], MANY_GLYPHS);
    let font = Font::parse(&font).unwrap();
    assert_eq!(font.cmaps().collect::<Vec<_>>(), [CmapKind::Unicode]);
    assert_eq!(font.lookup(CmapKind::Unicode, 0x41), Some(14));
}

fn segments() -> impl Strategy<Value = Vec<Segment>> {
    let glyph = prop_oneof![Just(0u16), any::<u16>()];
    let segment = (0u16..40, proptest::collection::vec(glyph, 1..12), any::<u16>(), any::<bool>());
    (0u16..0xf000, proptest::collection::vec(segment, 1..12)).prop_map(|(base, raw)| {
        let mut next = base;
        let mut segments: Vec<Segment> = raw
            .into_iter()
            .map(|(gap, glyphs, delta, through)| {
                let start = next + gap;
                let end = start + glyphs.len() as u16 - 1;
                next = end + 1;
                Segment { start, end, delta, glyphs: through.then_some(glyphs) }
            })
            .collect();
        segments.push(terminator());
        segments
    })
}

fn groups() -> impl Strategy<Value = Vec<(u32, u32, u32)>> {
    let group = (0u32..0x1_0000, 0u32..0x100, 0u32..70_000);
    proptest::collection::vec(group, 1..12).prop_map(|raw| {
        let mut next = 0;
        raw.into_iter()
            .map(|(gap, len, glyph)| {
                let start = next + gap;
                next = start + len + 1;
                (start, start + len, glyph)
            })
            .collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn a_damaged_font_never_panics(flips in proptest::collection::vec((0usize..400_000, any::<u8>()), 1..40), gid in 0u16..3000, code in any::<u32>()) {
        let mut data = liberation("LiberationSans-Regular.ttf");
        let len = data.len();
        for (at, byte) in flips {
            data[at % len] = byte;
        }
        if let Ok(font) = Font::parse(&data) {
            std::hint::black_box(font.outline(gid, &mut Fuel::new(1 << 16)).is_ok());
            std::hint::black_box(font.lookup(CmapKind::WindowsUnicode, code));
            std::hint::black_box(font.advance(gid));
        }
    }

    #[test]
    fn a_simple_glyph_reads_as_its_points_say(
        contours in proptest::collection::vec(
            proptest::collection::vec((any::<bool>(), delta(), delta()), 1..8),
            1..5,
        ),
        instructions in proptest::collection::vec(any::<u8>(), 0..4),
        repeat in proptest::collection::vec(any::<bool>(), 1..8),
    ) {
        let glyph = simple_glyph(&contours, &instructions, &repeat);
        prop_assert_eq!(outline_of(glyph).ops, simple_by_spec(&contours));
    }

    #[test]
    fn format_4_maps_as_the_spec_says(segments in segments()) {
        let font = with_cmap(&[(3, 1, format4(&segments))], MANY_GLYPHS);
        let font = Font::parse(&font).unwrap();
        let bounds = segments
            .iter()
            .flat_map(|s| [s.start, s.end])
            .map(u32::from)
            .chain([0, 0x1_0000]);
        for code in around(bounds) {
            let expected = in_font(format4_by_spec(&segments, code), MANY_GLYPHS);
            prop_assert_eq!(font.lookup(CmapKind::WindowsUnicode, code), expected, "{:#x}", code);
        }
    }

    #[test]
    fn format_12_maps_as_the_spec_says(groups in groups()) {
        let font = with_cmap(&[(0, 4, format12(&groups))], MANY_GLYPHS);
        let font = Font::parse(&font).unwrap();
        let bounds = groups.iter().flat_map(|&(s, e, _)| [s, e]).chain([0]);
        for code in around(bounds) {
            let expected = in_font(format12_by_spec(&groups, code), MANY_GLYPHS);
            prop_assert_eq!(font.lookup(CmapKind::Unicode, code), expected, "{:#x}", code);
        }
    }

    #[test]
    fn any_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048), gid in 0u16..8) {
        if let Ok(font) = Font::parse(&data) {
            std::hint::black_box(font.outline(gid, &mut Fuel::new(1 << 12)).is_ok());
        }
    }
}
