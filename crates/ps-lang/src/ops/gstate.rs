//! The graphics state (§8.1): saving it, how lines are drawn, colours of the device, and what is kept for the program
//! that asks and has no effect on a screen.

use std::rc::Rc;

use mainsheet_ps_page::Colour;

use super::put;
use crate::error::Error;
use crate::graphics::{KEPT_OBJECTS, Kept};
use crate::machine::{Done, Machine};
use crate::memory::Memory;
use crate::number;
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("gsave", |m| {
        m.charge(SAVE)?;
        Ok(m.graphics.save(None)?)
    }),
    ("grestore", |m| {
        m.charge(SAVE)?;
        m.graphics.restore();
        Ok(())
    }),
    ("grestoreall", |m| {
        m.charge(SAVE)?;
        m.graphics.restore_all();
        Ok(())
    }),
    ("gstate", |m| {
        m.charge(SAVE)?;
        let state = m.graphics.note()?;
        m.push(Object::State(state))
    }),
    ("currentgstate", |m| {
        m.charge(SAVE)?;
        let top = m.pop()?;
        let look = m.graphics.look.clone();
        *state(m, top)? = look;
        m.push(top)
    }),
    ("setgstate", |m| {
        m.charge(SAVE)?;
        let top = m.pop()?;
        m.graphics.look = state(m, top)?.clone();
        Ok(())
    }),
    ("initgraphics", |m| Ok(m.graphics.reset()?)),
    ("setlinewidth", |m| {
        let [width] = m.pop_numbers()?;
        m.graphics.look.pen.width = width.abs();
        Ok(())
    }),
    ("currentlinewidth", |m| m.push_real(m.graphics.look.pen.width)),
    ("setlinecap", |m| {
        m.graphics.look.pen.cap = pop_choice(m)?;
        Ok(())
    }),
    ("currentlinecap", |m| m.push(Object::Int(m.graphics.look.pen.cap.into()))),
    ("setlinejoin", |m| {
        m.graphics.look.pen.join = pop_choice(m)?;
        Ok(())
    }),
    ("currentlinejoin", |m| m.push(Object::Int(m.graphics.look.pen.join.into()))),
    ("setmiterlimit", |m| {
        let [limit] = m.pop_numbers()?;
        if limit < 1.0 {
            return Err(Error::RangeCheck.into());
        }
        m.graphics.look.pen.miter = limit;
        Ok(())
    }),
    ("currentmiterlimit", |m| m.push_real(m.graphics.look.pen.miter)),
    ("setdash", set_dash),
    ("currentdash", |m| {
        let (dash, phase) = (Rc::clone(&m.graphics.look.pen.dash), m.graphics.look.pen.phase);
        let items: Vec<Object> = dash.iter().map(|v| Object::Real(number::single(*v))).collect();
        let part = m.memory.array(&items, m.state.global)?;
        m.push(Object::array(part))?;
        m.push_real(phase)
    }),
    ("setgray", |m| {
        let [v] = m.pop_unit()?;
        m.graphics.set_colour(Colour::Gray(v));
        Ok(())
    }),
    ("setrgbcolor", |m| {
        let rgb = m.pop_unit()?;
        m.graphics.set_colour(Colour::Rgb(rgb));
        Ok(())
    }),
    ("setcmykcolor", |m| {
        let cmyk = m.pop_unit()?;
        m.graphics.set_colour(Colour::Cmyk(cmyk));
        Ok(())
    }),
    ("sethsbcolor", |m| {
        let hsb = m.pop_unit()?;
        m.graphics.set_colour(Colour::Rgb(from_hsb(hsb)));
        Ok(())
    }),
    ("currentgray", |m| {
        let gray = match m.graphics.look.colour {
            Colour::Gray(v) => v,
            Colour::Rgb(rgb) => brightness(rgb),
            Colour::Pattern { .. } => 0.0,
            Colour::Cmyk([c, y, n, k]) => 1.0 - (brightness([c, y, n]) + k).min(1.0),
        };
        m.push(Object::Real(gray))
    }),
    ("currentrgbcolor", |m| {
        let rgb = rgb(m.graphics.look.colour);
        push_all(m, &rgb)
    }),
    ("currenthsbcolor", |m| {
        let hsb = to_hsb(rgb(m.graphics.look.colour));
        push_all(m, &hsb)
    }),
    ("currentcmykcolor", |m| {
        let cmyk = match m.graphics.look.colour {
            Colour::Gray(v) => [0.0, 0.0, 0.0, 1.0 - v],
            // Without black generation, as the state says at the beginning.
            Colour::Rgb([r, g, b]) => [1.0 - r, 1.0 - g, 1.0 - b, 0.0],
            Colour::Cmyk(cmyk) => cmyk,
            Colour::Pattern { .. } => [0.0, 0.0, 0.0, 1.0],
        };
        push_all(m, &cmyk)
    }),
    ("setflat", |m| keep(m, Kept::Flat, Is::Number)),
    ("currentflat", |m| kept(m, Kept::Flat)),
    ("setsmoothness", |m| keep(m, Kept::Smoothness, Is::Number)),
    ("currentsmoothness", |m| kept(m, Kept::Smoothness)),
    ("setoverprint", |m| keep(m, Kept::Overprint, Is::Bool)),
    ("currentoverprint", |m| kept(m, Kept::Overprint)),
    ("setstrokeadjust", |m| keep(m, Kept::StrokeAdjust, Is::Bool)),
    ("currentstrokeadjust", |m| kept(m, Kept::StrokeAdjust)),
    ("setscreen", |m| keep(m, Kept::Screen, Is::Screen)),
    ("currentscreen", |m| kept(m, Kept::Screen)),
    ("setcolorscreen", |m| keep(m, Kept::ColorScreen, Is::Screen)),
    ("currentcolorscreen", |m| kept(m, Kept::ColorScreen)),
    ("sethalftone", |m| keep(m, Kept::Halftone, Is::Dict)),
    ("currenthalftone", |m| kept(m, Kept::Halftone)),
    ("setblackgeneration", |m| keep(m, Kept::BlackGeneration, Is::Procedure)),
    ("currentblackgeneration", |m| kept(m, Kept::BlackGeneration)),
    ("setundercolorremoval", |m| keep(m, Kept::UndercolorRemoval, Is::Procedure)),
    ("currentundercolorremoval", |m| kept(m, Kept::UndercolorRemoval)),
    ("currenttransfer", |m| kept(m, Kept::Transfer)),
    ("currentcolortransfer", |m| kept(m, Kept::ColorTransfer)),
    ("setcolorrendering", |m| keep(m, Kept::ColorRendering, Is::Dict)),
    ("currentcolorrendering", |m| kept(m, Kept::ColorRendering)),
];

/// Units for copying a graphics state, some 700 bytes.
const SAVE: u64 = 256;

fn state<'a>(
    m: &'a mut Machine<'_>,
    object: Object,
) -> Result<&'a mut crate::graphics::Look, Error> {
    let Object::State(number) = object else { return Err(Error::TypeCheck) };
    let at = usize::try_from(number).map_err(|_e| Error::InvalidAccess)?;
    // One that a `restore` took away is no more.
    m.graphics.states.get_mut(at).ok_or(Error::InvalidAccess)
}

/// 0, 1 or 2.
fn pop_choice(m: &mut Machine<'_>) -> Result<u8, Error> {
    let choice = m.pop_int()?;
    u8::try_from(choice).ok().filter(|c| *c <= 2).ok_or(Error::RangeCheck)
}

fn set_dash(m: &mut Machine<'_>) -> Done {
    /// The most lengths of a pattern. The language has it at 11 (Appendix B); this is what the longest found in real
    /// files comes to, times a good deal.
    const MOST: usize = 1024;
    let [phase] = m.pop_numbers()?;
    let part = m.pop_array(Access::ReadOnly)?;
    let lengths: Option<Vec<f64>> =
        m.memory.items(part).iter().take(MOST).map(|o| o.number().map(f64::from)).collect();
    let lengths = lengths.ok_or(Error::TypeCheck)?;
    let is_solid = lengths.iter().all(|v| *v == 0.0);
    if lengths.iter().any(|v| *v < 0.0) || (is_solid && !lengths.is_empty()) {
        return Err(Error::RangeCheck.into());
    }
    if part.len() > u32::try_from(MOST).unwrap_or(0) {
        return Err(Error::LimitCheck.into());
    }
    m.graphics.look.pen.dash = Rc::new(lengths);
    m.graphics.look.pen.phase = phase;
    Ok(())
}

// --- colours ---

impl Machine<'_> {
    /// The top `N` operands, each brought to between 0 and 1 (§8.2, `setgray`).
    fn pop_unit<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut values = [0.0; N];
        for slot in values.iter_mut().rev() {
            let v = self.pop_number()?;
            *slot = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        }
        Ok(values)
    }
}

fn push_all(m: &mut Machine<'_>, values: &[f32]) -> Done {
    values.iter().try_for_each(|v| m.push(Object::Real(*v)))
}

/// How bright a colour is (§7.2.1).
fn brightness([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn rgb(colour: Colour) -> [f32; 3] {
    match colour {
        Colour::Gray(v) => [v; 3],
        Colour::Rgb(rgb) => rgb,
        Colour::Pattern { .. } => [0.0; 3],
        // §7.2.4
        Colour::Cmyk([c, m, y, k]) => [c, m, y].map(|v| 1.0 - (v + k).min(1.0)),
    }
}

/// Hue, saturation and brightness, as the reference has them (§4.8.2): the hue goes once around the six colours.
fn from_hsb([hue, saturation, brightness]: [f32; 3]) -> [f32; 3] {
    let sixths = hue * 6.0;
    let part = |shift: f32| {
        // How far the hue is from this component's own colour, going around.
        let away = ((sixths + shift).rem_euclid(6.0) - 3.0).abs() - 1.0;
        brightness * (1.0 - saturation * (1.0 - away.clamp(0.0, 1.0)))
    };
    [part(0.0), part(4.0), part(2.0)]
}

fn to_hsb([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let range = most - least;
    if range <= 0.0 {
        return [0.0, 0.0, most];
    }
    let sixths = if r >= most {
        (g - b) / range
    } else if g >= most {
        2.0 + (b - r) / range
    } else {
        4.0 + (r - g) / range
    };
    [sixths.rem_euclid(6.0) / 6.0, range / most, most]
}

// --- what is only kept ---

/// What the objects of such a parameter have to be.
#[derive(Debug, Clone, Copy)]
enum Is {
    Number,
    Bool,
    Procedure,
    Dict,
    /// Two numbers and a procedure, or a dictionary in its place; once or more.
    Screen,
}

fn keep(m: &mut Machine<'_>, what: Kept, is: Is) -> Done {
    for place in what.places().rev() {
        let object = m.pop()?;
        let last = what.places().end.saturating_sub(1);
        let is_procedure = matches!(object, Object::Array { .. });
        let is_dict = matches!(object, Object::Dict { .. });
        let fits = match is {
            Is::Bool => matches!(object, Object::Bool(_)),
            Is::Procedure => is_procedure,
            Is::Dict => is_dict,
            Is::Screen if last.saturating_sub(place).is_multiple_of(3) => is_procedure || is_dict,
            Is::Number | Is::Screen => object.number().is_some(),
        };
        if !fits {
            return Err(Error::TypeCheck.into());
        }
        if let Some(slot) = Rc::make_mut(&mut m.graphics.look.kept).get_mut(place) {
            *slot = object;
        }
    }
    Ok(())
}

/// Has the state keep `objects` for `what`.
pub(super) fn note(m: &mut Machine<'_>, what: Kept, objects: &[Object]) {
    let all = Rc::make_mut(&mut m.graphics.look.kept);
    let places = all.get_mut(what.places()).unwrap_or_default();
    for (slot, object) in places.iter_mut().zip(objects) {
        *slot = *object;
    }
}

fn kept(m: &mut Machine<'_>, what: Kept) -> Done {
    let all = Rc::clone(&m.graphics.look.kept);
    all.get(what.places()).unwrap_or_default().iter().try_for_each(|o| m.push(*o))
}

/// What those parameters are at the beginning.
pub(super) fn initial(memory: &mut Memory) -> Result<[Object; KEPT_OBJECTS], Error> {
    let nothing = Object::procedure(memory.new_array(0, false)?);
    // A spot function takes two numbers and gives one.
    let pop = super::named("pop").map_or(Object::Null, Object::Operator);
    let spot = Object::procedure(memory.array(&[pop], false)?);
    // Lines to an inch and an angle, as printers have them.
    let (frequency, angle) = (Object::Real(60.0), Object::Real(45.0));
    let halftone = memory.new_dict(4, false)?;
    for (name, value) in [
        ("HalftoneType", Object::Int(1)),
        ("Frequency", frequency),
        ("Angle", angle),
        ("SpotFunction", spot),
    ] {
        put(memory, halftone, name, value)?;
    }
    let rendering = memory.new_dict(1, false)?;
    put(memory, rendering, "ColorRenderingType", Object::Int(1))?;
    let mut all = [Object::Null; KEPT_OBJECTS];
    let mut set = |what: Kept, values: &[Object]| {
        let places = all.get_mut(what.places()).unwrap_or_default();
        for (slot, value) in places.iter_mut().zip(values.iter().cycle()) {
            *slot = *value;
        }
    };
    set(Kept::Flat, &[Object::Real(1.0)]);
    set(Kept::Overprint, &[Object::Bool(false)]);
    set(Kept::Smoothness, &[Object::Real(0.02)]);
    set(Kept::StrokeAdjust, &[Object::Bool(true)]);
    set(Kept::Screen, &[frequency, angle, spot]);
    set(Kept::ColorScreen, &[frequency, angle, spot]);
    set(Kept::Halftone, &[Object::dict(halftone)]);
    set(Kept::BlackGeneration, &[nothing]);
    set(Kept::UndercolorRemoval, &[nothing]);
    set(Kept::Transfer, &[nothing]);
    set(Kept::ColorTransfer, &[nothing]);
    set(Kept::ColorRendering, &[Object::dict(rendering)]);
    Ok(all)
}
