//! TrueType: real fonts read as designed, and hostile ones refused or bounded.
#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a test reads committed fonts and builds small ones byte by byte"
)]

use mainsheet_font::truetype::{CmapKind, Font};
use mainsheet_font::{Error, Fuel, Op, Outline};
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
    maxp[4..6].copy_from_slice(&n.to_be_bytes());
    let mut hhea = vec![0u8; 36];
    hhea[34..36].copy_from_slice(&n.to_be_bytes());
    let hmtx: Vec<u8> = (0..n).flat_map(|_| [0x01, 0xf4, 0, 0]).collect();
    let loca: Vec<u8> = offsets.iter().flat_map(|o| o.to_be_bytes()).collect();
    let tables: [(&[u8; 4], Vec<u8>); 6] = [
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
    ];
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
    // loca points past glyf.
    let data = tiny(&[triangle()], Some(vec![0, 1_000_000]));
    assert_eq!(Font::parse(&data).unwrap().outline(0, &mut fuel()), Err(Error::Truncated));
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
fn fuel_bounds_the_work() {
    let data = liberation("LiberationSans-Regular.ttf");
    let font = Font::parse(&data).unwrap();
    let gid = font.lookup(CmapKind::WindowsUnicode, u32::from('O')).unwrap();
    assert_eq!(font.outline(gid, &mut Fuel::new(5)), Err(Error::Exhausted));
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
    fn any_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048), gid in 0u16..8) {
        if let Ok(font) = Font::parse(&data) {
            std::hint::black_box(font.outline(gid, &mut Fuel::new(1 << 12)).is_ok());
        }
    }
}
