//! Glyphs of the fonts a program shows text with (PostScript Language Reference, §5): drawn once from the font's own
//! dictionaries, kept, and shown wherever they are wanted. And the fonts that are there without the program's doing.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_font::encoding::{Base, unicode};
use mainsheet_font::type1::{self, Charstrings};
use mainsheet_font::{Fuel, Op, Outline, cff};
use mainsheet_ps_page::{Drawing, Glyph, GlyphId};
use mainsheet_raster::{Path, Point, Transform};

use crate::error::Error;
use crate::memory::Memory;
use crate::object::{Access, DictId, NameId, Object, Part};
use crate::ops::put;

/// Units of a kept glyph to one unit of what the font's own matrix makes of it: a font of size 1 is one such unit high, and
/// its glyphs are written with a hundredth of a thousandth of that.
pub(crate) const EM: f64 = 1000.0;

/// What all glyphs that are kept may cost together, in segments of 56 bytes: 28 MB.
const MAX_KEPT: usize = 1 << 19;

/// What a glyph costs besides its drawing, in segments: its place in the maps.
const GLYPH: usize = 4;

/// The most units of work for the program of one glyph: some thousand times what the longest real ones take.
pub(crate) const MAX_WORK: u64 = 1 << 24;

/// A glyph that is kept.
#[derive(Debug)]
pub(crate) struct Shape {
    pub(crate) id: GlyphId,
    pub(crate) glyph: Glyph,
    /// How far the next one is from it, in the font's own space.
    pub(crate) advance: Point,
}

/// Which glyph of a font: by its name, or by its code for a font whose procedure goes by codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Key {
    Name(NameId),
    Code(u8),
}

/// All fonts that were defined, and their glyphs.
#[derive(Debug, Default)]
pub(crate) struct Fonts {
    /// By the number that is in a font's `FID`: the matrix it was defined with, which scaled copies of it do not have.
    roots: Vec<Transform>,
    shapes: BTreeMap<(u32, Key), Rc<Shape>>,
    kept: usize,
    next: u32,
    faces: [Option<Rc<cff::Font<&'static [u8]>>>; FACES.len()],
    /// The dictionaries of those, once a program has asked for one.
    pub(crate) built: [Option<DictId>; FACES.len()],
}

impl Fonts {
    /// The number of one more font, which was defined with `matrix`.
    pub(crate) fn define(&mut self, matrix: Transform) -> Result<u32, Error> {
        let number = u32::try_from(self.roots.len()).map_err(|_e| Error::LimitCheck)?;
        self.roots.push(matrix);
        Ok(number)
    }

    /// From the space of font `number` to units of its glyphs as they are kept.
    pub(crate) fn units(&self, number: u32) -> Result<Transform, Error> {
        let root = usize::try_from(number).ok().and_then(|n| self.roots.get(n));
        Ok(root.ok_or(Error::InvalidFont)?.then(&Transform::new(EM, 0.0, 0.0, EM, 0.0, 0.0)))
    }

    pub(crate) fn shape(&self, font: u32, key: Key) -> Option<Rc<Shape>> {
        self.shapes.get(&(font, key)).cloned()
    }

    pub(crate) fn keep(&mut self, font: u32, key: Key, glyph: Glyph, advance: Point) -> Rc<Shape> {
        let cost = glyph.cost().saturating_add(GLYPH);
        if self.kept.saturating_add(cost) > MAX_KEPT {
            // All of them: those that are still wanted are soon drawn again.
            self.shapes.clear();
            self.kept = 0;
        }
        self.kept = self.kept.saturating_add(cost);
        let id = GlyphId { font, glyph: self.next };
        self.next = self.next.wrapping_add(1);
        let shape = Rc::new(Shape { id, glyph, advance });
        self.shapes.insert((font, key), Rc::clone(&shape));
        shape
    }

    /// The face with that number, read when it is first wanted.
    pub(crate) fn face(&mut self, number: usize) -> Result<Rc<cff::Font<&'static [u8]>>, Error> {
        let slot = self.faces.get_mut(number).ok_or(Error::InvalidFont)?;
        if slot.is_none() {
            let (_, data) = FACES.get(number).ok_or(Error::InvalidFont)?;
            *slot = Some(Rc::new(cff::Font::parse(*data).map_err(|_e| Error::InvalidFont)?));
        }
        slot.clone().ok_or(Error::InvalidFont)
    }
}

/// A Type 1 font as a program has built it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Built<'m> {
    pub(crate) memory: &'m Memory,
    pub(crate) charstrings: DictId,
    pub(crate) subroutines: Option<Part>,
    /// Bytes that say nothing at the beginning of a charstring; `None` if they are not encrypted.
    pub(crate) skip: Option<usize>,
}

impl Built<'_> {
    fn program(&self, object: Object) -> Option<Cow<'_, [u8]>> {
        let Object::String { part, .. } = object else { return None };
        Some(type1::charstring(self.memory.bytes(part), self.skip))
    }
}

impl Charstrings for Built<'_> {
    fn subroutine(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        self.program(self.memory.item(self.subroutines?, u32::try_from(index).ok()?)?)
    }

    fn named(&self, name: &[u8]) -> Option<Cow<'_, [u8]>> {
        let name = self.memory.known(name)?;
        self.program(self.memory.peek(self.charstrings, Object::name(name))?)
    }
}

/// What a glyph's program makes: the drawing in units as they are kept, and its advance in the font's own space.
pub(crate) fn drawn(
    font: &Built<'_>,
    program: Object,
    units: &Transform,
    text: Option<char>,
    fuel: &mut Fuel,
) -> Result<(Glyph, Point), Error> {
    let program = font.program(program).ok_or(Error::InvalidFont)?;
    let drawn = type1::draw(font, &program, &[], fuel).map_err(why)?;
    let advance = Point::new(drawn.advance.x, drawn.advance.y);
    Ok((glyph(&drawn.outline, units, advance, text), advance))
}

/// The same for glyph `number` of one of our own fonts.
pub(crate) fn drawn_from(
    face: &cff::Font<&'static [u8]>,
    number: u16,
    units: &Transform,
    text: Option<char>,
    fuel: &mut Fuel,
) -> Result<(Glyph, Point), Error> {
    let outline = face.outline(number, fuel).map_err(why)?;
    let advance = Point::new(face.advance(number, fuel).map_err(why)?, 0.0);
    Ok((glyph(&outline, units, advance, text), advance))
}

/// Why a font's program cannot be run. That it took too much work is said by the work itself.
fn why(_: mainsheet_font::Error) -> Error {
    Error::InvalidFont
}

fn glyph(outline: &Outline, units: &Transform, advance: Point, text: Option<char>) -> Glyph {
    let to = |p: mainsheet_font::Point| units.apply(Point::new(p.x, p.y));
    let mut path = Path::new();
    for op in &outline.ops {
        match *op {
            Op::MoveTo(p) => path.move_to(to(p)),
            // Curves of the second degree are in neither kind of font.
            Op::LineTo(p) | Op::QuadTo(_, p) => path.line_to(to(p)),
            Op::CurveTo(a, b, c) => path.curve_to(to(a), to(b), to(c)),
            Op::Close => path.close(),
        }
    }
    Glyph { drawing: Drawing::Outline(path), advance: along(units, advance), text }
}

/// How far `advance`, in the font's own space, goes along the line in units as they are kept.
pub(crate) fn along(units: &Transform, advance: Point) -> f64 {
    let level = Transform { e: 0.0, f: 0.0, ..*units };
    level.apply(advance).x
}

/// The character that a glyph stands for: by its name, or, if that says nothing, by its code.
pub(crate) fn character(name: &[u8], code: u8) -> Option<char> {
    let named = std::str::from_utf8(name).ok().and_then(unicode).and_then(char::from_u32);
    named.or_else(|| Some(char::from(code)).filter(char::is_ascii_graphic))
}

/// Our stand-ins for the fonts that every printer has (fonts/foxit/PROVENANCE), by the name of what each stands for: four
/// styles of three families, regular, bold, italic and both; and two of symbols.
const FACES: [(&str, &[u8]); 14] = [
    ("Helvetica", include_bytes!("../../../fonts/foxit/FoxitSans.cff")),
    ("Helvetica-Bold", include_bytes!("../../../fonts/foxit/FoxitSansBold.cff")),
    ("Helvetica-Oblique", include_bytes!("../../../fonts/foxit/FoxitSansItalic.cff")),
    ("Helvetica-BoldOblique", include_bytes!("../../../fonts/foxit/FoxitSansBoldItalic.cff")),
    ("Times-Roman", include_bytes!("../../../fonts/foxit/FoxitSerif.cff")),
    ("Times-Bold", include_bytes!("../../../fonts/foxit/FoxitSerifBold.cff")),
    ("Times-Italic", include_bytes!("../../../fonts/foxit/FoxitSerifItalic.cff")),
    ("Times-BoldItalic", include_bytes!("../../../fonts/foxit/FoxitSerifBoldItalic.cff")),
    ("Courier", include_bytes!("../../../fonts/foxit/FoxitFixed.cff")),
    ("Courier-Bold", include_bytes!("../../../fonts/foxit/FoxitFixedBold.cff")),
    ("Courier-Oblique", include_bytes!("../../../fonts/foxit/FoxitFixedItalic.cff")),
    ("Courier-BoldOblique", include_bytes!("../../../fonts/foxit/FoxitFixedBoldItalic.cff")),
    ("Symbol", include_bytes!("../../../fonts/foxit/FoxitSymbol.cff")),
    ("ZapfDingbats", include_bytes!("../../../fonts/foxit/FoxitDingbats.cff")),
];

/// Where a family begins there, and the two of symbols.
const SANS: usize = 0;
const SERIF: usize = 4;
const FIXED: usize = 8;
const SYMBOL: usize = 12;
const DINGBATS: usize = 13;

/// The face that stands for the font called `name`: that font, or the one most like it by what names say.
pub(crate) fn stand_in(name: &[u8]) -> usize {
    let name = name.to_ascii_lowercase();
    let says =
        |words: &[&str]| words.iter().any(|w| name.windows(w.len()).any(|n| n == w.as_bytes()));
    if says(&["dingbat"]) {
        return DINGBATS;
    }
    if says(&["symbol"]) {
        return SYMBOL;
    }
    let family = if says(&["cour", "mono", "typewriter", "fixed", "cmtt"]) {
        FIXED
    } else if says(&[
        "helv", "arial", "sans", "gothic", "avant", "univers", "futura", "cmss", "swiss",
    ]) {
        SANS
    } else {
        SERIF
    };
    let bold = usize::from(says(&["bold", "demi", "black", "heavy"]));
    let italic = usize::from(says(&["ital", "obli", "slant"]));
    family.saturating_add(bold).saturating_add(italic.saturating_mul(2))
}

/// The key in `Private` that says which face a font of ours is; no program can come upon it by chance.
pub(crate) const FACE_KEY: &str = "%face";

/// The dictionary of face `number`, as programs expect one of a printer's fonts to be (§5.2): its glyphs are numbers where
/// those of a program's own font are strings. It lies in global memory, so that no `restore` takes it away.
pub(crate) fn dictionary(
    memory: &mut Memory,
    fonts: &mut Fonts,
    number: usize,
) -> Result<DictId, Error> {
    let face = fonts.face(number)?;
    let (name, _) = FACES.get(number).ok_or(Error::InvalidFont)?;
    let integer = |v: usize| Object::Int(i32::try_from(v).unwrap_or(0));
    let real = |v: f64| Object::Real(crate::number::single(v));
    let glyphs = memory.new_dict(u32::from(face.glyph_count()), true)?;
    for (glyph, gid) in face.names() {
        let key = Object::name(memory.name(glyph)?);
        memory.put(glyphs, key, Object::Int(gid.into()))?;
    }
    put(memory, glyphs, ".notdef", Object::Int(0))?;
    let base = match number {
        SYMBOL => Base::Symbol,
        DINGBATS => Base::ZapfDingbats,
        _ => Base::Standard,
    };
    let encoding = encoding(memory, base)?;
    let matrix = face.matrix().map(real);
    let bounds = face.bounds().unwrap_or([-200.0, -300.0, 1200.0, 1000.0]).map(real);
    let private = memory.new_dict(1, true)?;
    put(memory, private, FACE_KEY, integer(number))?;
    let info = memory.new_dict(4, true)?;
    let family = name.split('-').next().unwrap_or(name);
    let angle = if name.contains("Oblique") || name.contains("Italic") { -12.0 } else { 0.0 };
    for (key, text) in [("FullName", *name), ("FamilyName", family)] {
        let part = memory.string(text.as_bytes(), true)?;
        put(memory, info, key, Object::string(part))?;
    }
    put(memory, info, "ItalicAngle", real(angle))?;
    put(memory, info, "isFixedPitch", Object::Bool((FIXED..SYMBOL).contains(&number)))?;
    let font = memory.new_dict(16, true)?;
    let name = Object::name(memory.name(name.as_bytes())?);
    let (matrix, bounds) = (memory.array(&matrix, true)?, memory.array(&bounds, true)?);
    let units = face.matrix();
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
