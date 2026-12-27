//! Fonts that are made of others (§5.10, §5.11): which of them shows the next character of a text, and which of its glyphs.

use mainsheet_cmap::CMap;
use mainsheet_raster::{Point, Transform};

use super::font::{self, entry, matrix};
use super::{cid, cmap, put, resource};
use crate::error::Error;
use crate::fonts::{EM, Shape};
use crate::machine::{Done, Halt, Machine};
use crate::object::{Access, DictId, NameId, Object};

/// Fonts in one another: Appendix B says five.
const MAX_DEPTH: usize = 5;

/// Units for each font on the way to a character: some ten looks into its dictionary.
const LEVEL: u64 = 256;

/// Which glyph of a font that is not made of others.
#[derive(Debug, Clone, Copy)]
pub(super) enum Which {
    /// The one with this name, for which this code stands.
    Named(u8, NameId),
    /// By its number in the font's character collection.
    Cid(u32),
}

/// One character of a text.
#[derive(Debug, Clone, Copy)]
pub(super) struct One {
    /// The font that has its glyph.
    pub(super) font: DictId,
    /// From that font's space to user space.
    pub(super) own: Transform,
    pub(super) which: Which,
    /// Its code: the bytes that chose it, as one number.
    pub(super) code: u32,
    /// The text runs downwards.
    pub(super) is_down: bool,
}

/// How far a text has been read.
#[derive(Debug, Default)]
pub(crate) struct Place {
    /// The next byte.
    pub(super) at: usize,
    /// For each font on the way that is told by the text itself which of its fonts to go on with: that one.
    chosen: [u32; MAX_DEPTH],
}

/// Reads bytes of a text for one character.
struct Bytes<'t> {
    text: &'t [u8],
    at: usize,
    /// What is left of bytes that have chosen a font already: the next font reads it first.
    left: Option<u8>,
    code: u32,
}

impl Bytes<'_> {
    fn peek(&self) -> Option<u8> {
        self.left.or_else(|| self.text.get(self.at).copied())
    }

    fn take(&mut self) -> Option<u8> {
        if let Some(left) = self.left.take() {
            return Some(left);
        }
        let byte = self.text.get(self.at).copied()?;
        self.at = self.at.saturating_add(1);
        self.code = self.code.wrapping_shl(8) | u32::from(byte);
        Some(byte)
    }

    /// The same byte, which is not part of any character's code.
    fn drop(&mut self) -> Option<u8> {
        let code = self.code;
        let byte = self.take();
        self.code = code;
        byte
    }
}

/// The next character of `text` in the font that is set; `None` at its end.
pub(super) fn next(
    m: &mut Machine<'_>,
    text: &[u8],
    place: &mut Place,
) -> Result<Option<One>, Halt> {
    let mut font = m.graphics.look.font.ok_or(Error::InvalidFont)?;
    let mut own = matrix(m, font)?;
    let mut bytes = Bytes { text, at: place.at, left: None, code: 0 };
    let mut is_down = None;
    for depth in 0..=MAX_DEPTH {
        if entry(m, font, "FontType")? != Some(Object::Int(0)) {
            let Some(code) = bytes.take() else { return Ok(None) };
            let which = Which::Named(code, encoded(m, font, code)?);
            place.at = bytes.at;
            let is_down = is_down.unwrap_or(false);
            return Ok(Some(One { font, own, which, code: bytes.code, is_down }));
        }
        m.charge(LEVEL)?;
        let downwards = entry(m, font, "WMode")? == Some(Object::Int(1));
        let is_down = *is_down.get_or_insert(downwards);
        let Some(Object::Int(kind)) = entry(m, font, "FMapType")? else {
            return Err(Error::InvalidFont.into());
        };
        if kind == 9 {
            let map = map(m, font)?;
            m.charge(u64::try_from(map.spaces.len()).unwrap_or(u64::MAX))?;
            let rest = text.get(bytes.at..).unwrap_or_default();
            if rest.is_empty() {
                return Ok(None);
            }
            let (code, length) = map.next_code(rest);
            let cid = map.cid(code);
            // One map may select from several fonts (`usefont`): of those only the first is read.
            font = descendant(m, font, 0)?;
            own = matrix(m, font)?.then(&own);
            place.at = bytes.at.saturating_add(length);
            let which = if entry(m, font, "CIDFontType")?.is_some() {
                Which::Cid(cid)
            } else {
                let code = u8::try_from(cid & 0xFF).unwrap_or(0);
                Which::Named(code, encoded(m, font, code)?)
            };
            return Ok(Some(One { font, own, which, code, is_down }));
        }
        let Some(chosen) = place.chosen.get_mut(depth) else {
            return Err(Error::InvalidFont.into());
        };
        let before = *chosen;
        let Some(number) = choose(m, font, kind, &mut bytes, chosen)? else { return Ok(None) };
        if place.chosen.get(depth).is_some_and(|now| *now != before) {
            // The fonts below begin anew in another one.
            place.chosen.iter_mut().skip(depth.saturating_add(1)).for_each(|c| *c = 0);
        }
        font = descendant(m, font, number)?;
        own = matrix(m, font)?.then(&own);
    }
    Err(Error::InvalidFont.into())
}

/// The number of the font that the next bytes choose, by the rules of `FMapType` `kind` (§5.10.1); `None` at the end.
fn choose(
    m: &mut Machine<'_>,
    font: DictId,
    kind: i32,
    bytes: &mut Bytes<'_>,
    chosen: &mut u32,
) -> Result<Option<u32>, Error> {
    let mut control = |name: &str, usual: u8| match entry(m, font, name)? {
        Some(Object::Int(v)) => u8::try_from(v).map_err(|_e| Error::InvalidFont),
        _ => Ok(usual),
    };
    // Characters between the marks are of the font that was chosen last.
    match kind {
        3 | 7 => {
            let escape = control("EscChar", 255)?;
            while bytes.peek() == Some(escape) {
                bytes.drop();
                let Some(number) = bytes.drop() else { return Ok(None) };
                *chosen = if kind == 7 && number == escape {
                    let Some(number) = bytes.drop() else { return Ok(None) };
                    u32::from(number).saturating_add(256)
                } else {
                    number.into()
                };
            }
            return Ok(bytes.peek().map(|_| *chosen));
        }
        8 => {
            let (out, back) = (control("ShiftOut", 14)?, control("ShiftIn", 15)?);
            while let Some(byte) = bytes.peek().filter(|b| *b == out || *b == back) {
                bytes.drop();
                *chosen = u32::from(byte == out);
            }
            return Ok(bytes.peek().map(|_| *chosen));
        }
        _ => {}
    }
    let Some(first) = bytes.take() else { return Ok(None) };
    let (number, left) = match kind {
        2 => return Ok(bytes.peek().map(|_| first.into())),
        4 => (u32::from(first >> 7), first & 0x7F),
        5 => {
            let Some(second) = bytes.take() else { return Ok(None) };
            (u32::from(first) << 1 | u32::from(second >> 7), second & 0x7F)
        }
        6 => return by_ranges(m, font, first, bytes),
        _ => return Err(Error::InvalidFont),
    };
    bytes.left = Some(left);
    Ok(Some(number))
}

/// `FMapType` 6: `SubsVector` says how many bytes a code has, less one, and then for each font how many codes are its.
fn by_ranges(
    m: &mut Machine<'_>,
    font: DictId,
    first: u8,
    bytes: &mut Bytes<'_>,
) -> Result<Option<u32>, Error> {
    let Some(Object::String { part, .. }) = entry(m, font, "SubsVector")? else {
        return Err(Error::InvalidFont);
    };
    // As many as fonts can be, of two bytes each.
    let vector = m.memory.bytes(part.head(512));
    let (more, ranges) = vector.split_first().ok_or(Error::InvalidFont)?;
    let size = usize::from(*more).saturating_add(1);
    if size > 2 {
        return Err(Error::InvalidFont);
    }
    let mut code = u32::from(first);
    if size == 2 {
        let Some(second) = bytes.take() else { return Ok(None) };
        code = code << 8 | u32::from(second);
    }
    let mut number = 0u32;
    for range in ranges.chunks_exact(size) {
        let range = mainsheet_cmap::number(range);
        let Some(rest) = code.checked_sub(range) else { break };
        code = rest;
        number = number.saturating_add(1);
    }
    bytes.left = Some(u8::try_from(code & 0xFF).unwrap_or(0));
    Ok(Some(number))
}

/// The font that number `number` stands for in the `Encoding` of `font`.
fn descendant(m: &mut Machine<'_>, font: DictId, number: u32) -> Result<DictId, Error> {
    let item = |m: &Machine<'_>, list, at| match list {
        Some(Object::Array { part, .. }) => m.memory.item(part, at),
        _ => None,
    };
    let (encoding, fonts) = (entry(m, font, "Encoding")?, entry(m, font, "FDepVector")?);
    let Some(Object::Int(at)) = item(m, encoding, number) else { return Err(Error::InvalidFont) };
    match item(m, fonts, u32::try_from(at).map_err(|_e| Error::InvalidFont)?) {
        Some(Object::Dict { id, .. }) => Ok(id),
        _ => Err(Error::InvalidFont),
    }
}

fn map(m: &mut Machine<'_>, font: DictId) -> Result<std::rc::Rc<CMap>, Error> {
    let Some(Object::Dict { id, .. }) = entry(m, font, "CMap")? else {
        return Err(Error::InvalidFont);
    };
    cmap::of(m, id)?.ok_or(Error::InvalidFont)
}

/// The name of the glyph that `code` stands for in `font`.
fn encoded(m: &mut Machine<'_>, font: DictId, code: u8) -> Result<NameId, Error> {
    let name = match entry(m, font, "Encoding")? {
        Some(Object::Array { part, .. }) => m.memory.item(part, code.into()),
        _ => None,
    };
    match name {
        Some(Object::Name { id, .. }) => Ok(id),
        _ => m.memory.name(b".notdef"),
    }
}

/// How the glyph of `one` stands in text that runs downwards (§5.4): from its own space to user space, and how far the
/// next one is, in user space. As the font's `Metrics2` says, or, in a font with a character collection, with the middle of
/// its top at the current point.
pub(super) fn downwards(
    m: &mut Machine<'_>,
    one: &One,
    shape: &Shape,
    number: u32,
) -> Result<Option<(Transform, Point)>, Error> {
    /// Where the top is, and how far the next is below, in parts of the size: as Adobe's fonts have it that do not say.
    const TOP: f64 = 0.88;
    let key = match one.which {
        Which::Named(_, name) => Object::name(name),
        Which::Cid(cid) => Object::Int(i32::try_from(cid).unwrap_or(0)),
    };
    let stated = match entry(m, one.font, "Metrics2")? {
        Some(Object::Dict { id, .. }) => match m.memory.get(id, key) {
            Some(Object::Array { part, .. }) if part.len() == 4 => m.memory.items(part).to_vec(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let of = |o: &Object| o.number().map_or(0.0, f64::from);
    let (by, middle) = match (stated.as_slice(), one.which) {
        ([wx, wy, vx, vy], _) => (Point::new(of(wx), of(wy)), Point::new(of(vx), of(vy))),
        (_, Which::Named(..)) => return Ok(None),
        (_, Which::Cid(_)) => {
            let high = EM / m.fonts.units(number)?.d.abs();
            if !high.is_finite() {
                return Ok(None);
            }
            (Point::new(0.0, -high), Point::new(shape.advance.x / 2.0, TOP * high))
        }
    };
    let own = Transform::new(1.0, 0.0, 0.0, 1.0, -middle.x, -middle.y).then(&one.own);
    let advance = Transform { e: 0.0, f: 0.0, ..own }.apply(by);
    Ok(Some((own, advance)))
}

// --- making them ---

/// `name map [fonts] composefont` (§5.11.3).
pub(super) fn compose(m: &mut Machine<'_>) -> Done {
    let list = m.pop_array(Access::ReadOnly)?;
    let map = m.pop()?;
    let key = m.pop_key()?;
    let map = match map {
        Object::Dict { .. } => map,
        Object::Name { .. } | Object::String { .. } => {
            let map = m.key(map)?;
            cmap::find(m, map)?.ok_or(Error::UndefinedResource)?
        }
        _ => return Err(Error::TypeCheck.into()),
    };
    m.charge(u64::from(list.len()).saturating_mul(64))?;
    let mut fonts = Vec::new();
    for font in m.memory.items(list).to_vec() {
        if let Object::Dict { .. } = font {
            fonts.push(font);
            continue;
        }
        let key = m.key(font)?;
        let mut found = resource::find_in(m, cid::CID_FONT, key)?;
        if found.is_none() {
            found = resource::find_in(m, font::FONT, key)?;
        }
        fonts.push(match found {
            Some(font) => font,
            None => cid::stand_in(m, key, None)?,
        });
    }
    let font = made(m, key, map, &fonts)?;
    font::define(m, font::FONT, key, font)?;
    m.push(font)
}

/// The dictionary of a font of `fonts` whose glyphs `map` selects.
fn made(m: &mut Machine<'_>, key: Object, map: Object, fonts: &[Object]) -> Result<Object, Halt> {
    /// Entries of `Encoding`: as many as a printer's own such fonts have, for dvips goes through them to count its widths.
    const CODES: i32 = 256;
    let Object::Dict { id: map_id, .. } = map else { return Err(Error::TypeCheck.into()) };
    let down = entry(m, map_id, "WMode")?.unwrap_or(Object::Int(0));
    let global = m.state.global;
    let count = i32::try_from(fonts.len()).map_err(|_e| Error::LimitCheck)?;
    let number = |n: i32| Object::Int(if n < count { n } else { 0 });
    let numbers: Vec<Object> = (0..count.max(CODES)).map(number).collect();
    let numbers = m.memory.array(&numbers, global)?;
    let fonts = m.memory.array(fonts, global)?;
    let matrix = m.memory.new_array(6, global)?;
    m.write_matrix(matrix, &Transform::IDENTITY)?;
    let id = m.memory.new_dict(9, global)?;
    for (name, value) in [
        ("FontType", Object::Int(0)),
        ("FMapType", Object::Int(9)),
        ("FontName", key),
        ("FontMatrix", Object::array(matrix)),
        ("WMode", down),
        ("Encoding", Object::array(numbers)),
        ("FDepVector", Object::array(fonts)),
        ("CMap", map),
    ] {
        put(&mut m.memory, id, name, value)?;
    }
    Ok(Object::dict(id))
}

/// The font that a name made of two asks for: a font with a character collection, a hyphen, and a character map (§5.11.3).
pub(super) fn by_name(m: &mut Machine<'_>, name: &[u8]) -> Result<Option<Object>, Halt> {
    /// A name that is longer is no font's.
    const LONGEST: usize = 128;
    if name.len() > LONGEST {
        return Ok(None);
    }
    let hyphens: Vec<usize> =
        name.iter().enumerate().filter(|(_, b)| **b == b'-').map(|(at, _)| at).collect();
    for at in hyphens {
        let (Some(base), Some(map_name)) = (name.get(..at), name.get(at.saturating_add(1)..))
        else {
            continue;
        };
        if base.is_empty() || map_name.is_empty() {
            continue;
        }
        m.charge(LEVEL)?;
        let key = Object::name(m.memory.name(map_name)?);
        let Some(map) = cmap::find(m, key)? else { continue };
        let base = Object::name(m.memory.name(base)?);
        let font = match resource::find_in(m, cid::CID_FONT, base)? {
            Some(font) => font,
            // Which characters the glyphs of a font are that is not here only the map can say.
            None => match crate::faces::ordering(map_name) {
                Some(ordering) => cid::stand_in(m, base, Some(ordering))?,
                None => continue,
            },
        };
        let key = Object::name(m.memory.name(name)?);
        let font = made(m, key, map, &[font])?;
        font::define(m, font::FONT, key, font)?;
        return Ok(Some(font));
    }
    Ok(None)
}
