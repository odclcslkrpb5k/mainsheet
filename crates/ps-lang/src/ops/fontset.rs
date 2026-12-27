//! Fonts that come as data in the program's own file: CFF, by the set of procedures `FontSetInit` (Adobe Technical Note
//! #5176), and the glyphs of a font with a character collection, by `CIDInit` (#5014).

use std::borrow::Cow;
use std::rc::Rc;

use mainsheet_font::{Fuel, cff};

use super::font::{self, entry};
use super::{cid, file, put, resource};
use crate::error::Error;
use crate::faces::{Face, MAX_FILES};
use crate::fonts::FACE_KEY;
use crate::machine::{Done, Halt, Machine};
use crate::object::{DictId, Object, Part};
use crate::outlines::{self, Drawn};

/// The key beside [`FACE_KEY`] of the font's file, from which it is read again when it is no longer kept.
const FILE_KEY: &str = "%file";

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("%cff StartData", |m| {
        let count = m.pop_int()?;
        let name = m.pop_key()?;
        let data = following(m, count, false)?;
        font_set(m, name, data)?;
        // The set of procedures that the program has begun.
        Ok(m.end_dict()?)
    }),
    ("%cid StartData", |m| {
        let count = m.pop_int()?;
        let kind = m.pop_text()?;
        let data = following(m, count, kind == b"Hex")?;
        let font = m.dicts.last().copied().ok_or(Error::DictStackUnderflow)?;
        put(&mut m.memory, font, "GlyphData", Object::string(data))?;
        let name = entry(m, font, "CIDFontName")?.ok_or(Error::InvalidFont)?;
        font::define(m, cid::CID_FONT, name, Object::dict(font))?;
        // The font's dictionary, and the set of procedures.
        m.end_dict()?;
        Ok(m.end_dict()?)
    }),
];

/// The next `count` bytes of the program's file, as they are or in hexadecimal digits.
fn following(m: &mut Machine<'_>, count: i32, is_hexadecimal: bool) -> Result<Part, Halt> {
    let count = usize::try_from(count).map_err(|_e| Error::RangeCheck)?;
    let mut id = file::current(m)?;
    if is_hexadecimal {
        id = file::hexadecimal(m, id)?;
    }
    file::ready(m, id, count)?;
    let data = m.files.window(id).get(..count).ok_or(Error::Io)?.to_vec();
    m.files.consume(id, count);
    m.files.settle(id)?;
    // Units for eight bytes.
    m.charge(u64::try_from(count / 8).unwrap_or(u64::MAX))?;
    Ok(m.memory.string(&data, m.state.global)?)
}

/// Defines the font that `data` has, and the set called `name` with it.
fn font_set(m: &mut Machine<'_>, name: Object, data: Part) -> Done {
    let bytes = m.memory.bytes(data).to_vec();
    if bytes.len() > MAX_FILES {
        return Err(Error::LimitCheck.into());
    }
    let length = bytes.len();
    // Its lists are gone through once, some of them for every glyph.
    m.charge(u64::try_from(length).unwrap_or(u64::MAX))?;
    let face = cff::Font::parse(Cow::Owned(bytes)).map_err(|_e| Error::InvalidFont)?;
    let length = length.saturating_add(face.footprint());
    m.charge(u64::try_from(length).unwrap_or(u64::MAX))?;
    let number = m.fonts.faces.number()?;
    let face = m.fonts.faces.cffs.keep(number, length, face);
    let key = Object::name(m.memory.name(face.name())?);
    let font = dictionary(m, &face, key)?;
    let holder = if face.is_cid() { font } else { private(m, font)? };
    put(
        &mut m.memory,
        holder,
        FACE_KEY,
        Object::Int(i32::try_from(number).map_err(|_e| Error::LimitCheck)?),
    )?;
    put(&mut m.memory, holder, FILE_KEY, Object::string(data))?;
    let category = if face.is_cid() { cid::CID_FONT } else { font::FONT };
    font::define(m, category, key, Object::dict(font))?;
    let set = m.memory.new_dict(1, m.state.global)?;
    m.memory.put(set, key, Object::dict(font))?;
    resource::define(m, "FontSet", name, Object::dict(set))
}

fn private(m: &mut Machine<'_>, font: DictId) -> Result<DictId, Error> {
    let id = m.memory.new_dict(2, m.state.global)?;
    put(&mut m.memory, font, "Private", Object::dict(id))?;
    Ok(id)
}

/// The dictionary of a font that is `face`, as programs expect it to be (§5.8.1).
fn dictionary(m: &mut Machine<'_>, face: &Face, name: Object) -> Result<DictId, Halt> {
    let global = m.state.global;
    let font = m.memory.new_dict(12, global)?;
    let real = |v: f64| Object::Real(crate::number::single(v));
    let matrix = m.memory.array(&face.matrix().map(real), global)?;
    let bounds = face.bounds().unwrap_or_default().map(real);
    let bounds = m.memory.array(&bounds, global)?;
    let mut entries = vec![
        ("FontMatrix", Object::array(matrix)),
        ("FontBBox", Object::array(bounds)),
        ("PaintType", Object::Int(0)),
    ];
    if let Some((registry, ordering)) = face.collection() {
        let info = cid::system_info_of(m, registry, ordering)?;
        entries.extend([
            ("CIDFontType", Object::Int(0)),
            ("CIDFontName", name),
            ("CIDSystemInfo", info),
        ]);
    } else {
        let glyphs = m.memory.new_dict(face.glyph_count().into(), global)?;
        let mut names =
            vec![Object::name(m.memory.name(b".notdef")?); usize::from(face.glyph_count())];
        for (glyph, gid) in face.names() {
            let key = Object::name(m.memory.name(glyph)?);
            m.memory.put(glyphs, key, Object::Int(gid.into()))?;
            if let Some(slot) = names.get_mut(usize::from(gid)) {
                *slot = key;
            }
        }
        put(&mut m.memory, glyphs, ".notdef", Object::Int(0))?;
        let missing = Object::name(m.memory.name(b".notdef")?);
        let of = |code: u8| {
            let glyph = face.glyph_by_code(code).map(usize::from);
            glyph.and_then(|g| names.get(g)).copied().unwrap_or(missing)
        };
        let encoding: Vec<Object> = (0..=u8::MAX).map(of).collect();
        let encoding = m.memory.array(&encoding, global)?;
        entries.extend([
            ("FontType", Object::Int(2)),
            ("FontName", name),
            ("Encoding", Object::array(encoding)),
            ("CharStrings", Object::dict(glyphs)),
        ]);
    }
    for (key, value) in entries {
        put(&mut m.memory, font, key, value)?;
    }
    Ok(font)
}

/// Glyph `glyph` of the font that `holder` stands for: a standard one, or one that the program has brought.
pub(super) fn drawn(
    m: &mut Machine<'_>,
    holder: DictId,
    glyph: u16,
    fuel: &mut Fuel,
) -> Result<Drawn, Error> {
    if let Some(face) = face(m, holder)? {
        return outlines::of_cff(&face, glyph, fuel);
    }
    let Some(Object::Int(number)) = entry(m, holder, FACE_KEY)? else {
        return Err(Error::InvalidFont);
    };
    m.fonts.standard(usize::try_from(number).unwrap_or(usize::MAX))?.drawn(glyph, fuel)
}

/// The CFF font out of the program's file that `holder` says its glyphs are of, if it does.
pub(super) fn face(m: &mut Machine<'_>, holder: DictId) -> Result<Option<Rc<Face>>, Error> {
    let Some(Object::Int(number)) = entry(m, holder, FACE_KEY)? else { return Ok(None) };
    let Some(Object::String { part, .. }) = entry(m, holder, FILE_KEY)? else { return Ok(None) };
    let number = u32::try_from(number).map_err(|_e| Error::InvalidFont)?;
    if let Some(face) = m.fonts.faces.cffs.get(number) {
        return Ok(Some(face));
    }
    let bytes = m.memory.bytes(part).to_vec();
    let length = bytes.len();
    m.charge(u64::try_from(length).unwrap_or(u64::MAX)).map_err(|_halt| Error::LimitCheck)?;
    let face = cff::Font::parse(Cow::Owned(bytes)).map_err(|_e| Error::InvalidFont)?;
    let length = length.saturating_add(face.footprint());
    m.owe(length);
    Ok(Some(m.fonts.faces.cffs.keep(number, length, face)))
}
