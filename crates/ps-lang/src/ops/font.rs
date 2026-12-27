//! Fonts as dictionaries (§5.2, §8.1): finding, defining, scaling and choosing them.

use super::{put, resource};
use crate::error::Error;
use crate::fonts;
use crate::machine::{Done, Machine};
use crate::object::{Access, DictId, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("findfont", |m| {
        let key = m.pop_key()?;
        let font = find(m, key)?;
        m.push(font)
    }),
    ("definefont", |m| {
        let font = m.pop()?;
        let key = m.pop_key()?;
        define(m, key, font)?;
        m.push(font)
    }),
    ("undefinefont", |m| {
        let key = m.pop_key()?;
        resource::undefine(m, FONT, key)
    }),
    ("makefont", |m| {
        let matrix = m.pop_matrix()?;
        let font = m.pop_dict(Access::ReadOnly)?;
        scaled(m, font, &matrix)
    }),
    ("scalefont", |m| {
        let [size] = m.pop_numbers()?;
        let font = m.pop_dict(Access::ReadOnly)?;
        scaled(m, font, &mainsheet_raster::Transform::new(size, 0.0, 0.0, size, 0.0, 0.0))
    }),
    ("setfont", |m| {
        let font = m.pop_dict(Access::ReadOnly)?;
        set(m, font)
    }),
    ("selectfont", |m| {
        let matrix = if matches!(m.operands.peek(0)?, Object::Array { .. }) {
            m.pop_matrix()?
        } else {
            let [size] = m.pop_numbers()?;
            mainsheet_raster::Transform::new(size, 0.0, 0.0, size, 0.0, 0.0)
        };
        let key = m.pop_key()?;
        let Object::Dict { id, .. } = find(m, key)? else { return Err(Error::InvalidFont.into()) };
        scaled(m, id, &matrix)?;
        let font = m.pop_dict(Access::ReadOnly)?;
        set(m, font)
    }),
    ("currentfont", current),
    ("rootfont", current),
    ("findencoding", |m| {
        let key = m.pop_key()?;
        let found = resource::find_in(m, "Encoding", key)?.ok_or(Error::UndefinedResource)?;
        m.push(found)
    }),
    // Not before the fonts that are made of others are drawn (docs/plan-postscript.md §11, P5).
    ("composefont", |_| Err(Error::InvalidFont.into())),
    ("internaldict", |m| {
        /// What a Type 1 font says to be let in (Adobe Type 1 Font Format, §2.4).
        const PASSWORD: i32 = 1_183_615_869;
        if m.pop_int()? != PASSWORD {
            return Err(Error::InvalidAccess.into());
        }
        m.push(Object::dict(m.state.internal))
    }),
];

/// The category of fonts among the resources.
pub(super) const FONT: &str = "Font";

fn current(m: &mut Machine<'_>) -> Done {
    let font = m.graphics.look.font.ok_or(Error::InvalidFont)?;
    m.push(Object::dict(font))
}

/// The font called `key`: the program's own, or one of ours; there is always one.
fn find(m: &mut Machine<'_>, key: Object) -> Result<Object, Error> {
    if let Some(found) = resource::find_in(m, FONT, key)? {
        return Ok(found);
    }
    stand_in(m, key)
}

/// The dictionary of our font that stands for the one called `key`.
pub(super) fn stand_in(m: &mut Machine<'_>, key: Object) -> Result<Object, Error> {
    let name = if let Object::Name { id, .. } = key {
        m.memory.name_text(id).to_vec()
    } else {
        Vec::new()
    };
    let face = fonts::stand_in(&name);
    if let Some(id) = m.fonts.built.get(face).copied().flatten() {
        return Ok(Object::dict(id));
    }
    let id = fonts::dictionary(&mut m.memory, &mut m.fonts, face)?;
    if let Some(slot) = m.fonts.built.get_mut(face) {
        *slot = Some(id);
    }
    Ok(Object::dict(id))
}

/// `definefont`: the font gets a number of its own, by which its glyphs are kept.
pub(super) fn define(m: &mut Machine<'_>, key: Object, font: Object) -> Done {
    let Object::Dict { id, .. } = font else { return Err(Error::TypeCheck.into()) };
    if !matches!(entry(m, id, "FontType")?, Some(Object::Int(_))) {
        return Err(Error::InvalidFont.into());
    }
    let matrix = matrix(m, id)?;
    let number = m.fonts.define(matrix)?;
    put(&mut m.memory, id, "FID", Object::Font(number))?;
    resource::define(m, FONT, key, font)
}

/// The value of `name` in `font`.
pub(super) fn entry(
    m: &mut Machine<'_>,
    font: DictId,
    name: &str,
) -> Result<Option<Object>, Error> {
    let key = Object::name(m.memory.name(name.as_bytes())?);
    Ok(m.memory.get(font, key))
}

/// The font's matrix, from its own space to that of text of size 1.
pub(super) fn matrix(
    m: &mut Machine<'_>,
    font: DictId,
) -> Result<mainsheet_raster::Transform, Error> {
    let matrix = entry(m, font, "FontMatrix")?.ok_or(Error::InvalidFont)?;
    m.push(matrix).map_err(|_halt| Error::StackOverflow)?;
    m.pop_matrix().map_err(|_e| Error::InvalidFont)
}

/// A copy of `font`, whose matrix goes on by `by`: all else it shares with it, its number too.
fn scaled(m: &mut Machine<'_>, font: DictId, by: &mainsheet_raster::Transform) -> Done {
    let matrix = matrix(m, font)?.then(by);
    let copy = m.memory.new_dict(m.memory.dict_len(font), false)?;
    for slot in 0u32.. {
        let Some(entry) = m.memory.entry(font, slot) else { break };
        m.charge(8)?;
        if let Some((key, value)) = entry {
            m.memory.put(copy, key, value)?;
        }
    }
    let part = m.memory.new_array(6, false)?;
    m.write_matrix(part, &matrix)?;
    put(&mut m.memory, copy, "FontMatrix", Object::array(part))?;
    m.memory.set_dict_access(copy, Access::ReadOnly)?;
    m.push(Object::dict(copy))
}

fn set(m: &mut Machine<'_>, font: DictId) -> Done {
    if !matches!(entry(m, font, "FID")?, Some(Object::Font(_))) {
        return Err(Error::InvalidFont.into());
    }
    m.graphics.look.font = Some(font);
    Ok(())
}
