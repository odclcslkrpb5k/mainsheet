//! Where a glyph comes from: those kept, a font's outlines, or its own procedure (§5.2, §5.7 to §5.9).

use std::rc::Rc;

use mainsheet_font::{Fuel, truetype};
use mainsheet_raster::Point;

use super::composite::Which;
use super::font::entry;
use super::{cid, fontset};
use crate::error::Error;
use crate::faces::{MAX_FILES, Sfnt};
use crate::fonts::{self, Key, Shape};
use crate::machine::{Halt, Machine};
use crate::object::{DictId, NameId, Object, Part};
use crate::outlines::{self, Built, Drawn, Metrics, TrueType};

/// Where a glyph comes from.
pub(super) enum Found {
    /// It is kept, of the font with that number.
    Shape(Rc<Shape>, u32),
    /// The font's own procedure draws it, when it is handed the font and `of`.
    Procedure { body: Part, of: Object, key: Key, number: u32 },
}

/// The glyph `which` of `font`.
pub(super) fn shape(m: &mut Machine<'_>, font: DictId, which: Which) -> Result<Found, Halt> {
    let Some(Object::Font(number)) = entry(m, font, "FID")? else {
        return Err(Error::InvalidFont.into());
    };
    let (kind, by_procedure) = match which {
        Which::Named(..) => ("FontType", 3),
        Which::Cid(_) => ("CIDFontType", 1),
    };
    let Some(Object::Int(kind)) = entry(m, font, kind)? else {
        return Err(Error::InvalidFont.into());
    };
    if kind == by_procedure {
        let by_name = entry(m, font, "BuildGlyph")?;
        let (key, of) = match which {
            Which::Named(_, name) if by_name.is_some() => (Key::Name(name), Object::name(name)),
            Which::Named(code, _) => (Key::Code(code), Object::Int(code.into())),
            Which::Cid(cid) => (Key::Cid(cid), Object::Int(i32::try_from(cid).unwrap_or(0))),
        };
        if let Some(shape) = m.fonts.shape(number, key) {
            return Ok(Found::Shape(shape, number));
        }
        let by_code = entry(m, font, "BuildChar")?;
        let Some(Object::Array { part, .. }) = by_name.or(by_code) else {
            return Err(Error::InvalidFont.into());
        };
        return Ok(Found::Procedure { body: part, of, key, number });
    }
    let key = match which {
        Which::Named(_, name) => Key::Name(name),
        Which::Cid(cid) => Key::Cid(cid),
    };
    if let Some(shape) = m.fonts.shape(number, key) {
        return Ok(Found::Shape(shape, number));
    }
    let shape = match which {
        Which::Named(code, name) if matches!(kind, 1 | 2 | 42) => {
            outline(m, font, (number, kind), code, name)?
        }
        Which::Named(..) => return Err(Error::InvalidFont.into()),
        Which::Cid(cid) => cid::outline(m, font, (number, kind), cid)?,
    };
    Ok(Found::Shape(shape, number))
}

/// Draws glyph `name` of a font of outlines, and keeps it.
fn outline(
    m: &mut Machine<'_>,
    font: DictId,
    (number, kind): (u32, i32),
    code: u8,
    name: NameId,
) -> Result<Rc<Shape>, Halt> {
    let Some(Object::Dict { id: charstrings, .. }) = entry(m, font, "CharStrings")? else {
        return Err(Error::InvalidFont.into());
    };
    let units = m.fonts.units(number)?;
    let program = match m.memory.get(charstrings, Object::name(name)) {
        Some(program) => Some(program),
        None => entry(m, charstrings, ".notdef")?,
    };
    let program = program.ok_or(Error::InvalidFont)?;
    let most = m.work_left().min(fonts::MAX_WORK);
    let mut fuel = Fuel::new(most);
    let drawn = match (kind, program) {
        (42, Object::Int(glyph)) => {
            let glyph = u16::try_from(glyph).map_err(|_e| Error::InvalidFont)?;
            of_truetype(m, font, number, glyph, &mut fuel)
        }
        _ => of_type1(m, font, charstrings, program, &mut fuel),
    };
    m.charge(most.saturating_sub(fuel.remaining()))?;
    let metrics = metrics(m, font, Object::name(name))?;
    let drawn = drawn?.with(metrics);
    let text = outlines::character(m.memory.name_text(name), code);
    Ok(m.fonts.keep(number, Key::Name(name), drawn.glyph(&units, text), drawn.advance))
}

/// What the font's `Metrics` says of the glyph `key` (§5.9.2): an advance, or a side bearing and an advance, along the line
/// or in both directions.
pub(super) fn metrics(
    m: &mut Machine<'_>,
    font: DictId,
    key: Object,
) -> Result<Option<Metrics>, Halt> {
    let Some(Object::Dict { id, .. }) = entry(m, font, "Metrics")? else { return Ok(None) };
    let stated = match m.memory.get(id, key) {
        Some(Object::Array { part, .. }) => {
            let numbers: Option<Vec<f64>> =
                m.memory.items(part.head(5)).iter().map(|o| o.number().map(f64::from)).collect();
            match numbers.as_deref() {
                Some([bearing, along]) => {
                    Some((Some(Point::new(*bearing, 0.0)), Point::new(*along, 0.0)))
                }
                Some([bx, by, x, y]) => Some((Some(Point::new(*bx, *by)), Point::new(*x, *y))),
                _ => return Err(Error::InvalidFont.into()),
            }
        }
        Some(number) => number.number().map(|along| (None, Point::new(along.into(), 0.0))),
        None => None,
    };
    Ok(stated.map(|(bearing, advance)| Metrics { bearing, advance }))
}

/// A glyph of a Type 1 font: the program's own, or, where it is a number, one of ours.
fn of_type1(
    m: &mut Machine<'_>,
    font: DictId,
    charstrings: DictId,
    program: Object,
    fuel: &mut Fuel,
) -> Result<Drawn, Halt> {
    let private = match entry(m, font, "Private")? {
        Some(Object::Dict { id, .. }) => Some(id),
        _ => None,
    };
    let of_private = |m: &mut Machine<'_>, key: &str| match private {
        Some(private) => entry(m, private, key),
        None => Ok(None),
    };
    if let Object::Int(glyph) = program {
        let private = private.ok_or(Error::InvalidFont)?;
        let glyph = u16::try_from(glyph).map_err(|_e| Error::InvalidFont)?;
        return Ok(fontset::drawn(m, private, glyph, fuel)?);
    }
    let subroutines = match of_private(m, "Subrs")? {
        Some(Object::Array { part, .. }) => Some(part),
        _ => None,
    };
    let skip = skip(of_private(m, "lenIV")?)?;
    Ok(Built { memory: &m.memory, charstrings, subroutines, skip }.drawn(program, fuel)?)
}

/// How many bytes at the beginning of a charstring say nothing, by the font's `lenIV`; `None` if it is not encrypted.
pub(super) fn skip(stated: Option<Object>) -> Result<Option<usize>, Error> {
    /// No font says more than 4. What is skipped is decrypted all the same, and nobody would see it in what is left.
    const MOST: usize = 16;
    match stated {
        Some(Object::Int(skip)) => {
            let skip = usize::try_from(skip).ok();
            if skip > Some(MOST) { Err(Error::InvalidFont) } else { Ok(skip) }
        }
        // As every font has it that says nothing (Adobe Type 1 Font Format, §5.6).
        _ => Ok(Some(4)),
    }
}

/// Glyph `glyph` of a Type 42 font.
pub(super) fn of_truetype(
    m: &mut Machine<'_>,
    font: DictId,
    number: u32,
    glyph: u16,
    fuel: &mut Fuel,
) -> Result<Drawn, Halt> {
    let sfnt = sfnt(m, font, number)?;
    let directory = entry(m, font, "GlyphDirectory")?;
    let metrics = match entry(m, font, "MetricsCount")? {
        Some(Object::Int(count)) if directory.is_some() => usize::try_from(count).unwrap_or(0),
        _ => 0,
    };
    Ok(TrueType { memory: &m.memory, font: &sfnt, directory, metrics }.drawn(glyph, fuel)?)
}

/// The font's file, put together from the strings in `sfnts` when it is first wanted.
fn sfnt(m: &mut Machine<'_>, font: DictId, number: u32) -> Result<Rc<Sfnt>, Halt> {
    if let Some(sfnt) = m.fonts.faces.sfnts.get(number) {
        return Ok(sfnt);
    }
    let Some(Object::Array { part, .. }) = entry(m, font, "sfnts")? else {
        return Err(Error::InvalidFont.into());
    };
    m.charge(u64::from(part.len()).saturating_mul(8))?;
    let strings = m.memory.items(part).to_vec();
    // A string breaks between two numbers of two bytes: where its length is odd, the last byte says nothing (§5.8).
    let bytes = |string: &Object| {
        let Object::String { part, .. } = string else { return Err(Error::InvalidFont) };
        Ok((*part, usize::try_from(part.len() & !1).unwrap_or(0)))
    };
    let mut length = 0usize;
    for string in &strings {
        length = length.saturating_add(bytes(string)?.1);
    }
    if length > MAX_FILES {
        return Err(Error::LimitCheck.into());
    }
    // Units for eight bytes: they are copied, and the tables looked for.
    m.charge(u64::try_from(length / 8).unwrap_or(u64::MAX))?;
    let mut data = Vec::with_capacity(length);
    for string in &strings {
        let (part, even) = bytes(string)?;
        data.extend_from_slice(m.memory.bytes(part).get(..even).unwrap_or_default());
    }
    let sfnt = truetype::Font::parse_header(data).map_err(|_e| Error::InvalidFont)?;
    Ok(m.fonts.faces.sfnts.keep(number, length, sfnt))
}
