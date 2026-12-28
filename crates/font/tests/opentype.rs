//! OpenType fonts as XPS uses them: the one map that counts, fonts in collections, letters on their side.

#![expect(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::needless_for_each,
    reason = "tests: small fonts are built byte by byte, and a failure is a panic"
)]

use mainsheet_font::opentype::{Face, Sideways};
use mainsheet_font::{Error, Fuel, Op, Point};

/// Glyphs of the fonts here: 0 to 9, each a triangle whose top is a hundred times its number.
const GLYPHS: u16 = 10;
/// Units of these fonts to the em.
const EM: u16 = 1000;

type Table = (&'static [u8; 4], Vec<u8>);

fn words(list: &[i32]) -> Vec<u8> {
    list.iter().flat_map(|v| (*v as i16).to_be_bytes()).collect()
}

/// A character map of the oldest kind: each code, below 256, and its glyph.
fn codes(list: &[(u8, u8)]) -> Vec<u8> {
    let mut glyphs = [0u8; 256];
    list.iter().for_each(|&(code, glyph)| *glyphs.get_mut(usize::from(code)).unwrap() = glyph);
    [&words(&[0, 262, 0])[..], &glyphs].concat()
}

/// One that has a run of codes from `first`, for glyphs from `glyph` on.
fn run(first: i32, count: i32, glyph: i32) -> Vec<u8> {
    let mut out = words(&[6, 10 + 2 * count, 0, first, count]);
    out.extend(words(&(glyph..glyph + count).collect::<Vec<_>>()));
    out
}

/// `cmap` with these maps, by platform and encoding.
fn cmap(maps: &[(i32, i32, Vec<u8>)]) -> Table {
    let mut out = words(&[0, maps.len() as i32]);
    let mut at = 4 + 8 * maps.len();
    for (platform, encoding, map) in maps {
        out.extend(words(&[*platform, *encoding, 0, at as i32]));
        at += map.len();
    }
    maps.iter().for_each(|(_, _, map)| out.extend(map));
    (b"cmap", out)
}

/// The tables every font here has.
fn usual() -> Vec<Table> {
    let mut head = vec![0; 54];
    head.splice(12..20, [0x5F, 0x0F, 0x3C, 0xF5, 0, 0, 0x03, 0xE8]);
    let mut across_header = words(&[1, 0, 800, -200]);
    across_header.extend(vec![0; 26]);
    across_header.extend(GLYPHS.to_be_bytes());
    // Advances of 500, 510, 520...
    let across = (0..i32::from(GLYPHS)).flat_map(|i| words(&[500 + 10 * i, 0])).collect();
    let (mut places, mut glyphs) = (words(&[0]), vec![]);
    for i in 0..i32::from(GLYPHS) {
        let top = 100 * i;
        // One contour of three points on the curve: (0, 0), (100, 0) and (0, top).
        let mut glyph = words(&[1, 0, 0, 100, top, 2, 0]);
        glyph.extend([1, 1, 1]);
        glyph.extend(words(&[0, 100, -100, 0, 0, top]));
        glyph.push(0);
        glyphs.extend(glyph);
        places.extend(words(&[glyphs.len() as i32 / 2]));
    }
    vec![
        (b"head", head),
        (b"maxp", words(&[1, 0, GLYPHS.into()])),
        (b"hhea", across_header),
        (b"hmtx", across),
        (b"loca", places),
        (b"glyf", glyphs),
    ]
}

/// A font of these tables, which will stand `at` so many bytes into a file.
fn font_at(version: [u8; 4], tables: &[Table], at: usize) -> Vec<u8> {
    let mut out = version.to_vec();
    out.extend(words(&[tables.len() as i32, 0, 0, 0]));
    let mut place = at + 12 + 16 * tables.len();
    for (tag, table) in tables {
        out.extend(tag.as_slice());
        out.extend(
            [[0; 4], (place as u32).to_be_bytes(), (table.len() as u32).to_be_bytes()].concat(),
        );
        place += table.len();
    }
    tables.iter().for_each(|(_, table)| out.extend(table));
    out
}

/// The version of a font with TrueType outlines.
const TRUETYPE: [u8; 4] = [0, 1, 0, 0];

fn font(more: Vec<Table>) -> Vec<u8> {
    let mut tables = usual();
    tables.extend(more);
    font_at(TRUETYPE, &tables, 0)
}

fn fuel() -> Fuel {
    Fuel::new(1 << 16)
}

#[test]
fn the_map_that_counts_is_the_standards_and_no_other() {
    // In the standard's order; every one of them maps `A`, each to another glyph.
    let all = [(3, 10, 1), (3, 1, 2), (3, 0, 3), (0, 3, 4), (1, 0, 5)];
    for from in 0..all.len() {
        let rest = all.get(from..).unwrap();
        // Whichever way round they are written: the order in the font says nothing.
        let mut maps: Vec<_> =
            rest.iter().map(|&(p, e, glyph)| (p, e, codes(&[(65, glyph)]))).collect();
        for _ in 0..2 {
            maps.reverse();
            let data = font(vec![cmap(&maps)]);
            let face = Face::parse(&data, 0).unwrap();
            assert_eq!(face.glyph(65), u16::from(rest.first().unwrap().2));
            // And what it lacks is missing, whatever the others have.
            assert_eq!(face.glyph(66), 0);
        }
    }
    // Maps of East Asian encodings are not known, nor are lists of variations.
    let maps = [(3, 2, codes(&[(65, 1)])), (0, 5, codes(&[(65, 1)]))];
    let data = font(vec![cmap(&maps)]);
    assert_eq!(Face::parse(&data, 0).unwrap().glyph(65), 0);
    let data = font(vec![]);
    assert_eq!(Face::parse(&data, 0).unwrap().glyph(65), 0);
    // A glyph the font does not have.
    let data = font(vec![cmap(&[(3, 1, codes(&[(65, 200)]))])]);
    assert_eq!(Face::parse(&data, 0).unwrap().glyph(65), 0);
}

#[test]
fn symbol_fonts_take_codes_and_places_for_private_use() {
    let data = font(vec![cmap(&[(3, 0, run(0xF041, 3, 5))])]);
    let face = Face::parse(&data, 0).unwrap();
    assert_eq!((face.glyph(0xF041), face.glyph(0x41), face.glyph(0x43)), (5, 5, 7));
    assert_eq!((face.glyph(0x44), face.glyph(0x141)), (0, 0));
    // Codes from 0x20 to 0xFF, and no others.
    let data = font(vec![cmap(&[(3, 0, run(0xF01F, 2, 5))])]);
    let face = Face::parse(&data, 0).unwrap();
    assert_eq!((face.glyph(0x1F), face.glyph(0x20)), (0, 6));
}

#[test]
fn mac_roman_maps_are_asked_in_their_own_codes() {
    // `é` is 0x8E there, and `A` where it always is.
    let data = font(vec![cmap(&[(1, 0, codes(&[(65, 1), (0x8E, 2), (0xE9, 3)]))])]);
    let face = Face::parse(&data, 0).unwrap();
    assert_eq!((face.glyph(0x41), face.glyph(0xE9), face.glyph(0x4E00)), (1, 2, 0));
}

#[test]
fn a_font_of_a_collection_is_found_by_its_number() {
    let mut other = usual();
    // The second one has another advance for its first glyph.
    other.iter_mut().filter(|(tag, _)| *tag == b"hmtx").for_each(|(_, table)| {
        table.splice(0..2, 700u16.to_be_bytes());
    });
    // The header: its tag and version, how many, and where each is.
    let first = font_at(TRUETYPE, &usual(), 20);
    let second = font_at(TRUETYPE, &other, 20 + first.len());
    let mut data = b"ttcf\0\x01\0\0\0\0\0\x02".to_vec();
    data.extend(20u32.to_be_bytes());
    data.extend((20 + first.len() as u32).to_be_bytes());
    data.extend([first, second].concat());
    let advance = |index| Face::parse(&data, index).map(|face| face.advance(0));
    assert_eq!((advance(0), advance(1)), (Ok(0.5), Ok(0.7)));
    assert_eq!(advance(2), Err(Error::Truncated));
    // A font alone is the first of one.
    assert_eq!(Face::parse(&font(vec![]), 1).err(), Some(Error::Truncated));
    assert_eq!(Face::parse(b"wOFF\0\0\0\0".as_slice(), 0).err(), Some(Error::Unsupported));
}

#[test]
fn letters_on_their_side_are_placed_by_the_best_there_is() {
    let of = |more: Vec<Table>, glyph: u16| {
        let data = font(more);
        Face::parse(&data, 0).unwrap().sideways(glyph, &mut fuel()).unwrap()
    };
    let near = |found: Sideways, x: f64, y: f64, advance: f64| {
        let apart = (found.origin.x - x).abs()
            + (found.origin.y - y).abs()
            + (found.advance - advance).abs();
        assert!(apart < 1e-9, "{found:?} and not {x} {y} {advance}");
    };
    // By the heights of the whole font: of `hhea` first of all, and of `OS/2` if it goes so far.
    near(of(vec![], 4), 0.27, 0.8, 1.0);
    let mut os2 = vec![0; 68];
    os2.extend(words(&[700, -300, 0, 0, 0]));
    near(of(vec![(b"OS/2", os2.clone())], 4), 0.27, 0.7, 1.0);
    let short = os2.get(..77).unwrap().to_vec();
    near(of(vec![(b"OS/2", short)], 4), 0.27, 0.8, 1.0);
    // By the font's own measures for such lines: the top of the letter, 400, and its bearing.
    let mut down_header = vec![0; 34];
    down_header.extend(words(&[3]));
    // Three glyphs with advances of their own, and bearings alone for the others.
    let down = words(&[900, 10, 910, 20, 920, 30, 40, 50, 60]);
    let own = vec![(b"vhea", down_header), (b"vmtx", down), (b"OS/2", os2)];
    near(of(own.clone(), 1), 0.255, 0.12, 0.91);
    near(of(own.clone(), 4), 0.27, 0.45, 0.92);
    // By the list of tops, which goes before that; those not in it have the usual one.
    let origins = words(&[1, 0, 880, 2, 3, 850, 4, 860]);
    let with = [own, vec![(b"VORG", origins)]].concat();
    near(of(with.clone(), 4), 0.27, 0.86, 0.92);
    near(of(with.clone(), 3), 0.265, 0.85, 0.92);
    near(of(with, 1), 0.255, 0.88, 0.91);
}

#[test]
fn postscript_outlines_are_read_too() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/cff/hand-built.cff");
    let outlines = std::fs::read(path).unwrap();
    let mut tables: Vec<_> =
        usual().into_iter().filter(|(tag, _)| !matches!(*tag, b"loca" | b"glyf")).collect();
    tables.push((b"CFF ", outlines));
    tables.push(cmap(&[(3, 1, codes(&[(65, 1)]))]));
    let data = font_at(*b"OTTO", &tables, 0);
    let face = Face::parse(&data, 0).unwrap();
    assert_eq!((face.units_per_em(), face.glyph(65)), (f64::from(EM), 1));
    let outline = face.outline(1, &mut fuel()).unwrap();
    assert!(outline.ops.len() > 2);
    // Without measures of its own for such lines, by `hhea`.
    let sideways = face.sideways(1, &mut fuel()).unwrap();
    assert_eq!(sideways, Sideways { origin: Point::new(0.255, 0.8), advance: 1.0 });
}

#[test]
fn outlines_are_those_of_the_glyph() {
    let data = font(vec![]);
    let face = Face::parse(&data, 0).unwrap();
    assert_eq!(face.glyph_count(), GLYPHS);
    let outline = face.outline(3, &mut fuel()).unwrap();
    assert!(outline.ops.contains(&Op::LineTo(Point::new(0.0, 300.0))), "{:?}", outline.ops);
    assert!(face.outline(GLYPHS, &mut fuel()).is_err());
    // All share the last advance that is given.
    assert_eq!((face.advance(9), face.advance(5000)), (0.59, 0.59));
    // Cut anywhere, it is an error or a font, and never a panic.
    for len in 0..data.len() {
        if let Ok(face) = Face::parse(data.get(..len).unwrap(), 0) {
            let _found = (
                face.glyph(65),
                face.advance(3),
                face.outline(3, &mut fuel()),
                face.sideways(3, &mut fuel()),
            );
        }
    }
}
