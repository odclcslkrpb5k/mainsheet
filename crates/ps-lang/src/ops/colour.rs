//! Colour spaces (§4.8, §8.1): those of devices, and tables of their colours. The ones that are based on how colours are
//! seen (CIE) are taken for the device's that has as many components.

use std::rc::Rc;

use mainsheet_ps_page::{Colour, Pattern, Samples, Tile, Under};
use mainsheet_raster::Transform;

use super::font::entry;
use crate::error::Error;
use crate::machine::{Done, Frame, Machine};
use crate::number;
use crate::object::{Access, DictId, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("setcolorspace", |m| {
        let object = m.pop()?;
        let space = read(m, object, 0)?;
        let first = vec![0.0; space.components()];
        let first = match space {
            // Black, where the first colour is none at all; and an ink is there in full (§8.2).
            Space::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Space::Tint { .. } => vec![1.0; first.len()],
            _ => first,
        };
        choose(m, space, object, first)
    }),
    ("currentcolorspace", |m| {
        let chosen = Rc::clone(&m.graphics.look.space);
        if matches!(chosen.object, Object::Array { .. }) {
            return m.push(chosen.object);
        }
        // A name is as good as the array that holds it, and that is what is told (§8.2).
        let name = Object::name(m.memory.name(chosen.space.name().as_bytes())?);
        let part = m.memory.array(&[name], m.state.global)?;
        m.push(Object::array(part))
    }),
    ("setcolor", |m| {
        let chosen = Rc::clone(&m.graphics.look.space);
        if matches!(chosen.space, Space::Pattern { .. }) {
            let Object::Dict { id, .. } = m.operands.peek(0)? else {
                return Err(Error::TypeCheck.into());
            };
            return choose_pattern(m, id);
        }
        let mut values = vec![0.0; chosen.space.components()];
        for slot in values.iter_mut().rev() {
            *slot = m.pop_number()?;
        }
        choose(m, chosen.space.clone(), chosen.object, values)
    }),
    ("makepattern", make_pattern),
    ("setpattern", |m| {
        let Object::Dict { id, .. } = m.operands.peek(0)? else {
            return Err(Error::TypeCheck.into());
        };
        let chosen = Rc::clone(&m.graphics.look.space);
        let under = match &chosen.space {
            Space::Pattern { under } => under.clone(),
            other => Some(Box::new(other.clone())),
        };
        let space = Space::Pattern { under };
        m.graphics.look.space =
            Rc::new(Chosen { space, object: Object::Null, components: Vec::new() });
        choose_pattern(m, id)
    }),
    // What the procedure of an ink left: the colour of a device that stands for it.
    ("%tint", |m| {
        let chosen = Rc::clone(&m.graphics.look.space);
        if let Space::Tint { other, .. } = &chosen.space {
            let values = popped(m, other.components())?;
            m.graphics.look.colour = other.colour(&values);
        }
        Ok(())
    }),
    ("currentcolor", |m| {
        let chosen = Rc::clone(&m.graphics.look.space);
        chosen.components.iter().try_for_each(|v| m.push(Object::Real(*v)))
    }),
];

/// The most inks at once: as many as the reference has room for (Appendix B).
pub(super) const MAX_INKS: usize = 32;

/// A colour space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// Each colour a place in a table of colours of a device, of 1, 3 or 4 bytes.
    Indexed {
        components: u8,
        table: Rc<Vec<u8>>,
    },
    /// Inks by name, which the procedure turns into a colour of the other space.
    Tint {
        inks: usize,
        other: Box<Self>,
        procedure: Part,
    },
    /// Patterns, and the space of the colours that those without their own are painted in.
    Pattern {
        under: Option<Box<Self>>,
    },
}

/// The numbers on top of the operands, that many.
fn popped(m: &mut Machine<'_>, count: usize) -> Result<Vec<f32>, Error> {
    let mut values = vec![0.0; count];
    for slot in values.iter_mut().rev() {
        *slot = m.pop_number()?;
    }
    Ok(values)
}

/// Has the colour be `values` in `space`; for inks the procedure says which that is, before anything else runs.
fn choose(m: &mut Machine<'_>, space: Space, object: Object, values: Vec<f32>) -> Done {
    let ink = if let Space::Tint { procedure, .. } = &space { Some(*procedure) } else { None };
    if ink.is_none() {
        m.graphics.look.colour = space.colour(&values);
    }
    let inks = values.clone();
    m.graphics.look.space = Rc::new(Chosen { space, object, components: values });
    if let Some(procedure) = ink {
        let done = crate::ops::named("%tint").map_or(Object::Null, Object::Operator);
        m.push_frame(Frame::One(done))?;
        for ink in inks {
            m.push(Object::Real(ink))?;
        }
        return m.enter(procedure);
    }
    Ok(())
}

/// The space that is chosen, as the program gave it, and the colour in it.
#[derive(Debug)]
pub(crate) struct Chosen {
    pub(crate) space: Space,
    pub(crate) object: Object,
    pub(crate) components: Vec<f32>,
}

impl Chosen {
    /// A colour of the device, which says its space by itself.
    pub(crate) fn of(colour: Colour) -> Self {
        let (space, components) = match colour {
            Colour::Gray(v) => (Space::Gray, vec![v]),
            Colour::Rgb(v) => (Space::Rgb, v.to_vec()),
            Colour::Cmyk(v) => (Space::Cmyk, v.to_vec()),
            Colour::Pattern { .. } => (Space::Pattern { under: None }, Vec::new()),
        };
        Self { space, object: Object::Null, components }
    }
}

impl Space {
    pub(crate) fn is_ink(&self) -> bool {
        matches!(self, Self::Tint { .. })
    }

    pub(crate) fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
            Self::Tint { inks, .. } => *inks,
            Self::Pattern { .. } => 0,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Gray => "DeviceGray",
            Self::Rgb => "DeviceRGB",
            Self::Cmyk => "DeviceCMYK",
            Self::Indexed { .. } => "Indexed",
            Self::Tint { .. } => "Separation",
            Self::Pattern { .. } => "Pattern",
        }
    }

    /// The colour of the device that these components are.
    pub(crate) fn colour(&self, values: &[f32]) -> Colour {
        let of = |n: usize| {
            values.get(n).copied().filter(|v| !v.is_nan()).unwrap_or(0.0).clamp(0.0, 1.0)
        };
        match self {
            // Until its procedure has said.
            Self::Tint { .. } | Self::Pattern { .. } | Self::Gray => Colour::Gray(of(0)),
            Self::Rgb => Colour::Rgb([of(0), of(1), of(2)]),
            Self::Cmyk => Colour::Cmyk([of(0), of(1), of(2), of(3)]),
            Self::Indexed { components, table } => {
                let width = usize::from(*components);
                let last = (table.len().checked_div(width).unwrap_or(0)).saturating_sub(1);
                let index = values.first().copied().and_then(number::cut).unwrap_or(0);
                let index = usize::try_from(index).unwrap_or(0).min(last);
                let at = |n: usize| {
                    let byte = table.get(index.saturating_mul(width).saturating_add(n));
                    f32::from(byte.copied().unwrap_or(0)) / 255.0
                };
                match components {
                    1 => Colour::Gray(at(0)),
                    3 => Colour::Rgb([at(0), at(1), at(2)]),
                    _ => Colour::Cmyk([at(0), at(1), at(2), at(3)]),
                }
            }
        }
    }

    /// What the samples of an image in this space are.
    pub(crate) fn samples(&self) -> Samples {
        match self {
            // Of an ink they are places in a table that is made first (`image.rs`).
            Self::Tint { .. } | Self::Pattern { .. } | Self::Gray => Samples::Gray,
            Self::Rgb => Samples::Rgb,
            Self::Cmyk => Samples::Cmyk,
            Self::Indexed { components, table } => {
                Samples::Indexed { components: *components, table: table.to_vec() }
            }
        }
    }
}

/// The space that `object` says: a name, or an array that begins with one. `depth` levels down in another.
fn read(m: &mut Machine<'_>, object: Object, depth: u32) -> Result<Space, Error> {
    let items = match object {
        Object::Name { .. } => vec![object],
        Object::Array { part, access, .. } if access >= Access::ReadOnly => {
            m.memory.items(part.head(5)).to_vec()
        }
        Object::Array { .. } => return Err(Error::InvalidAccess),
        _ => return Err(Error::TypeCheck),
    };
    let Some(Object::Name { id, .. }) = items.first().copied() else {
        return Err(Error::TypeCheck);
    };
    let name = m.memory.name_text(id).to_vec();
    match name.as_slice() {
        b"DeviceGray" | b"CIEBasedA" => Ok(Space::Gray),
        b"DeviceRGB" | b"CIEBasedABC" | b"CIEBasedDEF" => Ok(Space::Rgb),
        b"DeviceCMYK" | b"CIEBasedDEFG" => Ok(Space::Cmyk),
        b"Separation" | b"DeviceN" if depth == 0 => {
            let [_, names, other, procedure, ..] = *items.as_slice() else {
                return Err(Error::RangeCheck);
            };
            let inks = match names {
                Object::Array { part, .. } if name == b"DeviceN" => {
                    usize::try_from(part.len()).unwrap_or(0)
                }
                Object::Name { .. } | Object::String { .. } => 1,
                _ => return Err(Error::TypeCheck),
            };
            if inks == 0 || inks > MAX_INKS {
                return Err(Error::LimitCheck);
            }
            let Object::Array { part: procedure, .. } = procedure else {
                return Err(Error::TypeCheck);
            };
            Ok(Space::Tint { inks, other: Box::new(read(m, other, 1)?), procedure })
        }
        b"Pattern" if depth == 0 => {
            let under = match items.get(1) {
                Some(under) => Some(Box::new(read(m, *under, 1)?)),
                None => None,
            };
            Ok(Space::Pattern { under })
        }
        // A table of a table there is not.
        b"Indexed" if depth == 0 => {
            let [_, base, highest, lookup, ..] = *items.as_slice() else {
                return Err(Error::RangeCheck);
            };
            let base = read(m, base, 1)?;
            let Object::Int(highest) = highest else { return Err(Error::TypeCheck) };
            let count = usize::try_from(highest).map_err(|_e| Error::RangeCheck)?.saturating_add(1);
            let Object::String { part, .. } = lookup else { return Err(Error::TypeCheck) };
            let width = base.components();
            let length = count.min(4096).saturating_mul(width);
            let table: Vec<u8> = m.memory.bytes(part).iter().take(length).copied().collect();
            if table.len() < length {
                return Err(Error::RangeCheck);
            }
            let components = u8::try_from(width).unwrap_or(1);
            Ok(Space::Indexed { components, table: Rc::new(table) })
        }
        _ => Err(Error::Undefined),
    }
}

// --- patterns ---

/// The key by which the dictionary of a pattern that was made says which it is.
const MADE: &str = "Implementation";

/// `makepattern`: the cell is drawn now, once, and kept as it is.
fn make_pattern(m: &mut Machine<'_>) -> Done {
    let matrix = m.pop_matrix()?;
    let prototype = m.pop_dict(Access::ReadOnly)?;
    let copy = m.memory.new_dict(m.memory.dict_len(prototype).saturating_add(1), false)?;
    for slot in 0u32.. {
        let Some(entry) = m.memory.entry(prototype, slot) else { break };
        m.charge(8)?;
        if let Some((key, value)) = entry {
            m.memory.put(copy, key, value)?;
        }
    }
    let part = |m: &mut Machine<'_>, name: &str| entry(m, copy, name)?.ok_or(Error::Undefined);
    let number = |m: &mut Machine<'_>, name: &str| {
        part(m, name)?.number().map(f64::from).ok_or(Error::TypeCheck)
    };
    let whole = matrix.then(&m.graphics.look.matrix);
    if part(m, "PatternType")? == Object::Int(2) {
        let Object::Dict { id, .. } = part(m, "Shading")? else {
            return Err(Error::TypeCheck.into());
        };
        let shading = super::shading::shading(m, id)?;
        note(m, copy, Pattern::Shading(shading, whole))?;
        return m.push(Object::dict(copy));
    }
    let is_coloured = part(m, "PaintType")? == Object::Int(1);
    let step = (number(m, "XStep")?, number(m, "YStep")?);
    let bounds = part(m, "BBox")?;
    let [left, bottom, right, top] = super::userpath::numbers(m, bounds)?[..] else {
        return Err(Error::RangeCheck.into());
    };
    if step.0 == 0.0 || step.1 == 0.0 {
        return Err(Error::RangeCheck.into());
    }
    let Object::Array { part: body, .. } = part(m, "PaintProc")? else {
        return Err(Error::TypeCheck.into());
    };
    // The cell is drawn in units about as large as dots, whatever the pattern's own are.
    let (scale, _) = whole.singular_values();
    if !scale.is_normal() || whole.invert().is_none() {
        return Err(Error::UndefinedResult.into());
    }
    let units = Transform::new(scale, 0.0, 0.0, scale, 0.0, 0.0);
    let back = units.invert().ok_or(Error::UndefinedResult)?;
    let tile = Tile {
        drawing: Vec::new(),
        bounds: [left, bottom, right, top].map(|v| v * scale),
        step: (step.0 * scale, step.1 * scale),
        matrix: back.then(&whole),
        is_coloured,
    };
    let number = note(m, copy, Pattern::Tile(tile))?;
    m.push(Object::dict(copy))?;
    if m.graphics.page.is_in_glyph() || m.graphics.page.image_left() > 0 {
        // Within another drawing there is none of its own: it stays empty.
        return Ok(());
    }
    m.graphics.save(None)?;
    m.graphics.begin_tile(units, is_coloured)?;
    m.push_frame(Frame::Tile { saves: m.state.saves.len(), number })?;
    m.push(Object::dict(copy))?;
    m.enter(body)
}

/// Notes `pattern`, and in the dictionary which it is: its number.
fn note(
    m: &mut Machine<'_>,
    dict: DictId,
    pattern: Pattern,
) -> Result<usize, crate::machine::Halt> {
    let number = m.graphics.patterns.len();
    if number >= MAX_PATTERNS || !m.graphics.has_room_for(&pattern) {
        return Err(Error::LimitCheck.into());
    }
    m.graphics.patterns.push(Rc::new(pattern));
    let made = i32::try_from(number).map_err(|_e| Error::LimitCheck)?;
    super::put(&mut m.memory, dict, MADE, Object::Int(made))?;
    m.memory.set_dict_access(dict, Access::ReadOnly)?;
    Ok(number)
}

/// Patterns that a program can make: their drawings lie outside of its memory.
const MAX_PATTERNS: usize = 4096;

/// The cell is drawn.
pub(crate) fn end_pattern(m: &mut Machine<'_>, number: usize) -> Done {
    let drawing = m.graphics.page.end_glyph();
    m.charge(u64::try_from(drawing.len()).unwrap_or(u64::MAX))?;
    m.graphics.restore();
    if !m.graphics.keep_tile(number, drawing) {
        return Err(Error::LimitCheck.into());
    }
    super::paint::found_room(m)
}

/// The colour is the pattern on top, over the colour below it if it has none of its own.
fn choose_pattern(m: &mut Machine<'_>, dict: DictId) -> Done {
    let Some(Object::Int(made)) = entry(m, dict, MADE)? else {
        return Err(Error::TypeCheck.into());
    };
    let number = u32::try_from(made).map_err(|_e| Error::RangeCheck)?;
    let at = usize::try_from(number).unwrap_or(usize::MAX);
    let pattern = m.graphics.patterns.get(at).map(Rc::clone).ok_or(Error::RangeCheck)?;
    let is_coloured = !matches!(pattern.as_ref(), Pattern::Tile(tile) if !tile.is_coloured);
    m.pop()?;
    let mut under = Under::None;
    if !is_coloured {
        let chosen = Rc::clone(&m.graphics.look.space);
        let Space::Pattern { under: Some(space) } = &chosen.space else {
            return Err(Error::RangeCheck.into());
        };
        let values = popped(m, space.components())?;
        under = match space.colour(&values) {
            Colour::Gray(v) => Under::Gray(v),
            Colour::Rgb(v) => Under::Rgb(v),
            Colour::Cmyk(v) => Under::Cmyk(v),
            Colour::Pattern { .. } => Under::None,
        };
    }
    m.graphics.look.colour = Colour::Pattern { number, under };
    Ok(())
}
