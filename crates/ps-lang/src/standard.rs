//! The 35 fonts that every PostScript printer has: shapes that stand in for Adobe's, as wide as Adobe's are.

use std::borrow::Cow;
use std::collections::BTreeMap;

use mainsheet_font::Fuel;
use mainsheet_font::cff;
use mainsheet_font::encoding::Base;
use mainsheet_raster::Transform;

use crate::error::Error;
use crate::faces::Face;
use crate::fonts::{FACE_KEY, Fonts};
use crate::memory::Memory;
use crate::object::{Access, DictId, Object};
use crate::ops::put;
use crate::outlines::{self, Drawn};

/// How many there are.
pub(crate) const COUNT: usize = 35;

/// The fonts' files, in the order of [`METRICS`]: TeX Gyre (fonts/gyre/PROVENANCE), four styles of eight families, regular,
/// bold, italic and both, and one of a ninth; then `PDFium`'s of symbols (fonts/foxit/PROVENANCE).
const FILES: [&[u8]; COUNT] = [
    include_bytes!("../../../fonts/gyre/texgyreheros-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheros-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheros-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheros-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyretermes-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyretermes-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyretermes-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyretermes-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrecursor-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyrecursor-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyrecursor-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrecursor-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreadventor-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyreadventor-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyreadventor-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreadventor-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrebonum-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyrebonum-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyrebonum-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrebonum-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreschola-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyreschola-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyreschola-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreschola-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrepagella-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyrepagella-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyrepagella-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrepagella-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheroscn-regular.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheroscn-bold.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheroscn-italic.otf"),
    include_bytes!("../../../fonts/gyre/texgyreheroscn-bolditalic.otf"),
    include_bytes!("../../../fonts/gyre/texgyrechorus-mediumitalic.otf"),
    include_bytes!("../../../fonts/foxit/FoxitSymbol.cff"),
    include_bytes!("../../../fonts/foxit/FoxitDingbats.cff"),
];

/// What Adobe says of the first 33 (fonts/adobe/PROVENANCE): `tools/gen-ps-metrics` tells how it is written.
const METRICS: &str = include_str!("../../../fonts/adobe/metrics.txt");

/// Where the families begin, and the three that have one style only.
const SANS: usize = 0;
const SERIF: usize = 4;
const FIXED: usize = 8;
const AVANT_GARDE: usize = 12;
const BOOKMAN: usize = 16;
const SCHOOLBOOK: usize = 20;
const PALATINO: usize = 24;
const NARROW: usize = 28;
const CHANCERY: usize = 32;
const SYMBOL: usize = 33;
const DINGBATS: usize = 34;

/// What says in a name that a font is of a family, or most like it: the first that fits counts.
const FAMILIES: [(&[&str], usize); 8] = [
    (&["dingbat"], DINGBATS),
    (&["symbol"], SYMBOL),
    (&["chancery"], CHANCERY),
    (&["avantgarde", "avant garde"], AVANT_GARDE),
    (&["bookman"], BOOKMAN),
    (&["schlbk", "schoolbook"], SCHOOLBOOK),
    (&["palatino", "palladio", "book antiqua", "bookantiqua"], PALATINO),
    (&["cour", "mono", "typewriter", "fixed", "cmtt"], FIXED),
];

/// And that it has no serifs.
const PLAIN: [&str; 9] =
    ["helv", "arial", "sans", "gothic", "avant", "univers", "futura", "cmss", "swiss"];

/// How much of a name counts: longer ones than this no font has.
pub(crate) const LONGEST: usize = 128;

/// The standard font for the one called `name`: that font, or the one most like it by what names say.
pub(crate) fn stand_in(name: &[u8]) -> usize {
    let name = name.get(..LONGEST).unwrap_or(name).to_ascii_lowercase();
    let says =
        |words: &[&str]| words.iter().any(|w| name.windows(w.len()).any(|n| n == w.as_bytes()));
    let known = FAMILIES.iter().find(|(words, _)| says(words)).map(|(_, family)| *family);
    let family = known.unwrap_or_else(|| match says(&PLAIN) {
        true if says(&["narrow", "condensed"]) => NARROW,
        true => SANS,
        false => SERIF,
    });
    if family >= CHANCERY {
        return family;
    }
    let bold = usize::from(says(&["bold", "demi", "black", "heavy"]));
    let italic = usize::from(says(&["ital", "obli", "slant"]));
    family.saturating_add(bold).saturating_add(italic.saturating_mul(2))
}

/// What Adobe calls some glyphs, and what they are called in TeX Gyre.
const OTHERWISE: [(&str, &str); 10] = [
    ("fi", "f_i"),
    ("fl", "f_l"),
    ("mu", "uni00B5"),
    ("onesuperior", "one.superior"),
    ("twosuperior", "two.superior"),
    ("threesuperior", "three.superior"),
    ("Scommaaccent", "uni0218"),
    ("scommaaccent", "uni0219"),
    ("Tcommaaccent", "uni021A"),
    ("tcommaaccent", "uni021B"),
];

/// One of them.
#[derive(Debug)]
pub(crate) struct Standard {
    face: Face,
    name: &'static str,
    full: &'static str,
    family: &'static str,
    angle: f64,
    bounds: [f64; 4],
    /// Its glyphs by the names that Adobe's font has, and how wide those are.
    glyphs: BTreeMap<Vec<u8>, u16>,
    widths: BTreeMap<u16, f64>,
}

impl Standard {
    pub(crate) fn read(number: usize) -> Result<Self, Error> {
        let data = FILES.get(number).ok_or(Error::InvalidFont)?;
        let face = cff::Font::parse(Cow::Borrowed(*data)).map_err(|_e| Error::InvalidFont)?;
        let bounds = face.bounds().unwrap_or_default();
        let mut font = Self {
            face,
            name: if number == SYMBOL { "Symbol" } else { "ZapfDingbats" },
            full: if number == SYMBOL { "Symbol" } else { "ITC Zapf Dingbats" },
            family: if number == SYMBOL { "Symbol" } else { "ITC Zapf Dingbats" },
            angle: 0.0,
            bounds,
            glyphs: BTreeMap::new(),
            widths: BTreeMap::new(),
        };
        if number >= SYMBOL {
            font.glyphs = font.face.names().map(|(name, gid)| (name.to_vec(), gid)).collect();
            return Ok(font);
        }
        let mut lines = METRICS.lines().skip_while(|line| line.starts_with('#'));
        let about = lines.nth(number).ok_or(Error::InvalidFont)?;
        if let [name, full, family, angle, bounds] = *about.split('\t').collect::<Vec<_>>() {
            (font.name, font.full, font.family) = (name, full, family);
            font.angle = angle.parse().unwrap_or(0.0);
            let bounds: Vec<f64> = bounds.split(' ').filter_map(|v| v.parse().ok()).collect();
            font.bounds = <[f64; 4]>::try_from(bounds).unwrap_or(font.bounds);
        }
        for line in lines.skip_while(|line| !line.is_empty()).skip(1) {
            let mut words = line.split(' ');
            let (Some(name), Some(width)) = (words.next(), words.nth(number)) else { continue };
            let other = OTHERWISE.iter().find(|(known, _)| *known == name).map(|(_, other)| *other);
            let by = |name: &str| font.face.glyph_by_name(name.as_bytes());
            let Some(gid) = by(name).or_else(|| by(other?)) else { continue };
            font.glyphs.insert(name.as_bytes().to_vec(), gid);
            font.widths.insert(gid, width.parse().unwrap_or(0.0));
        }
        Ok(font)
    }

    /// Glyph `gid`, as wide as Adobe's.
    pub(crate) fn drawn(&self, gid: u16, fuel: &mut Fuel) -> Result<Drawn, Error> {
        let drawn = outlines::of_cff(&self.face, gid, fuel)?;
        let own = drawn.advance.x;
        match self.widths.get(&gid) {
            // Half a thousandth of the size nobody sees.
            Some(width) if own > 0.0 && (width - own).abs() > 0.5 => {
                Ok(drawn.under(&Transform::new(width / own, 0.0, 0.0, 1.0, 0.0, 0.0)))
            }
            _ => Ok(drawn),
        }
    }
}

/// The dictionary of font `number`, as programs expect one of a printer's fonts to be (§5.2): its glyphs are numbers where
/// those of a program's own font are strings. It lies in global memory, so that no `restore` takes it away.
pub(crate) fn dictionary(
    memory: &mut Memory,
    fonts: &mut Fonts,
    number: usize,
) -> Result<DictId, Error> {
    let own = fonts.standard(number)?;
    let real = |v: f64| Object::Real(crate::number::single(v));
    let count = u32::try_from(own.glyphs.len()).unwrap_or(0).saturating_add(1);
    let glyphs = memory.new_dict(count, true)?;
    for (glyph, gid) in &own.glyphs {
        let key = Object::name(memory.name(glyph)?);
        memory.put(glyphs, key, Object::Int((*gid).into()))?;
    }
    put(memory, glyphs, ".notdef", Object::Int(0))?;
    let encoding = encoding(
        memory,
        match number {
            SYMBOL => Base::Symbol,
            DINGBATS => Base::ZapfDingbats,
            _ => Base::Standard,
        },
    )?;
    let private = memory.new_dict(1, true)?;
    put(memory, private, FACE_KEY, Object::Int(i32::try_from(number).unwrap_or(0)))?;
    let info = memory.new_dict(4, true)?;
    for (key, text) in [("FullName", own.full), ("FamilyName", own.family)] {
        let part = memory.string(text.as_bytes(), true)?;
        put(memory, info, key, Object::string(part))?;
    }
    put(memory, info, "ItalicAngle", real(own.angle))?;
    let is_fixed = (FIXED..AVANT_GARDE).contains(&number);
    put(memory, info, "isFixedPitch", Object::Bool(is_fixed))?;
    let font = memory.new_dict(16, true)?;
    let name = Object::name(memory.name(own.name.as_bytes())?);
    let units = own.face.matrix();
    let matrix = memory.array(&units.map(real), true)?;
    let bounds = memory.array(&own.bounds.map(real), true)?;
    let fid =
        fonts.define(Transform::new(units[0], units[1], units[2], units[3], units[4], units[5]))?;
    for (key, value) in [
        ("FontType", Object::Int(1)),
        ("PaintType", Object::Int(0)),
        ("FontName", name),
        ("FontMatrix", Object::array(matrix)),
        // A procedure, as it is in every font that is sold: programs execute it to have the four numbers.
        ("FontBBox", Object::procedure(bounds)),
        ("Encoding", encoding),
        ("CharStrings", Object::dict(glyphs)),
        ("Private", Object::dict(private)),
        ("FontInfo", Object::dict(info)),
        ("FID", Object::Font(fid)),
    ] {
        put(memory, font, key, value)?;
    }
    for dict in [private, info, font] {
        memory.set_dict_access(dict, Access::ReadOnly)?;
    }
    Ok(font)
}

/// The names of `base` as an array of 256.
fn encoding(memory: &mut Memory, base: Base) -> Result<Object, Error> {
    named_array(memory, |code| base.glyph(code))
}

fn named_array(
    memory: &mut Memory,
    of: impl Fn(u8) -> Option<&'static str>,
) -> Result<Object, Error> {
    let mut names = Vec::new();
    for code in 0..=u8::MAX {
        names.push(Object::name(memory.name(of(code).unwrap_or(".notdef").as_bytes())?));
    }
    let part = memory.array(&names, true)?;
    Ok(Object::Array { part, exec: false, access: Access::ReadOnly, packed: false })
}

/// The codes of `ISOLatin1Encoding` from 0x90 on that are accents and not controls, as in `StandardEncoding` higher up
/// (Appendix E.6).
const LATIN_ACCENTS: [&str; 16] = [
    "dotlessi",
    "grave",
    "acute",
    "circumflex",
    "tilde",
    "macron",
    "breve",
    "dotaccent",
    "dieresis",
    ".notdef",
    "ring",
    "cedilla",
    ".notdef",
    "hungarumlaut",
    "ogonek",
    "caron",
];

/// The two encodings that every program finds in `systemdict`.
pub(crate) fn encodings(memory: &mut Memory) -> Result<[(&'static str, Object); 2], Error> {
    let latin = |code: u8| match code {
        b'\'' => Some("quoteright"),
        b'`' => Some("quoteleft"),
        b'-' => Some("minus"),
        0x90..=0x9F => LATIN_ACCENTS.get(usize::from(code.saturating_sub(0x90))).copied(),
        0xAD => Some("hyphen"),
        0xA0 => Some("space"),
        // From there on it is the usual Latin alphabet, which Windows has too; but not its own additions below.
        0x20..=0x7E | 0xA1..=0xFF => Base::WinAnsi.glyph(code),
        _ => None,
    };
    let standard = encoding(memory, Base::Standard)?;
    Ok([("StandardEncoding", standard), ("ISOLatin1Encoding", named_array(memory, latin)?)])
}
