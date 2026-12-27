//! Colour spaces (§4.8, §8.1): those of devices, and tables of their colours. The ones that are based on how colours are
//! seen (CIE) are taken for the device's that has as many components.

use std::rc::Rc;

use mainsheet_ps_page::{Colour, Samples};

use crate::error::Error;
use crate::machine::Machine;
use crate::number;
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("setcolorspace", |m| {
        let object = m.pop()?;
        let space = read(m, object, 0)?;
        let first = vec![0.0; space.components()];
        // Black, where the first colour is none at all.
        let first = if matches!(space, Space::Cmyk) { vec![0.0, 0.0, 0.0, 1.0] } else { first };
        m.graphics.look.colour = space.colour(&first);
        m.graphics.look.space = Rc::new(Chosen { space, object, components: first });
        Ok(())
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
        let mut values = vec![0.0; chosen.space.components()];
        for slot in values.iter_mut().rev() {
            *slot = m.pop_number()?;
        }
        m.graphics.look.colour = chosen.space.colour(&values);
        let (space, object) = (chosen.space.clone(), chosen.object);
        m.graphics.look.space = Rc::new(Chosen { space, object, components: values });
        Ok(())
    }),
    ("currentcolor", |m| {
        let chosen = Rc::clone(&m.graphics.look.space);
        chosen.components.iter().try_for_each(|v| m.push(Object::Real(*v)))
    }),
];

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
        };
        Self { space, object: Object::Null, components }
    }
}

impl Space {
    pub(crate) fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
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
        }
    }

    /// The colour of the device that these components are.
    fn colour(&self, values: &[f32]) -> Colour {
        let of = |n: usize| {
            values.get(n).copied().filter(|v| !v.is_nan()).unwrap_or(0.0).clamp(0.0, 1.0)
        };
        match self {
            Self::Gray => Colour::Gray(of(0)),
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
            Self::Gray => Samples::Gray,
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
            m.memory.items(part).iter().take(5).copied().collect()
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
