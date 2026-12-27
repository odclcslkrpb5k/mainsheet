//! Transfer functions (§7.3, §8.1): what becomes of each component of a colour before it is painted. The procedure is run
//! once for each of 256 values, when it is set.

use std::rc::Rc;

use mainsheet_ps_page::{Colour, Samples, Under};

use crate::error::Error;
use crate::graphics::Kept;
use crate::machine::{Done, Frame, Machine};
use crate::object::{Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("settransfer", |m| {
        let body = m.pop_procedure()?;
        super::gstate::note(m, Kept::Transfer, &[Object::procedure(body)]);
        super::gstate::note(m, Kept::ColorTransfer, &[Object::procedure(body); 4]);
        begin(m, vec![body])
    }),
    ("setcolortransfer", |m| {
        let mut bodies = [m.pop_procedure()?; 4];
        for slot in bodies.iter_mut().rev().skip(1) {
            *slot = m.pop_procedure()?;
        }
        super::gstate::note(m, Kept::ColorTransfer, &bodies.map(Object::procedure));
        if let Some(gray) = bodies.last() {
            super::gstate::note(m, Kept::Transfer, &[Object::procedure(*gray)]);
        }
        begin(m, bodies.to_vec())
    }),
];

/// What each value of a component becomes: one curve for all, or for red, green, blue and gray.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Curves(Vec<Vec<u8>>);

/// Curves that are being worked out.
#[derive(Debug)]
pub(crate) struct Curving {
    bodies: Vec<Part>,
    curves: Vec<Vec<u8>>,
}

impl Curving {
    pub(crate) fn holds(&self) -> Vec<Object> {
        self.bodies.iter().map(|body| Object::array(*body)).collect()
    }
}

fn begin(m: &mut Machine<'_>, bodies: Vec<Part>) -> Done {
    // Nothing changes nothing.
    if bodies.iter().all(Part::is_empty) {
        m.graphics.look.curves = None;
        return Ok(());
    }
    let curves = vec![Vec::new()];
    m.push_frame(Frame::Curve(Box::new(Curving { bodies, curves })))
}

/// One value further; after the last the curves are in effect.
pub(crate) fn step(m: &mut Machine<'_>, mut curving: Box<Curving>) -> Done {
    /// The values of a component: a byte's.
    const VALUES: usize = 256;
    let number = curving.curves.len().saturating_sub(1);
    let Some(curve) = curving.curves.last_mut() else { return Ok(()) };
    // The first call has nothing to take yet; later ones have what the procedure left.
    if m.graphics.curve_asked {
        m.graphics.curve_asked = false;
        let value = m.pop_number()?;
        curve.push(byte(value));
    }
    let next = curve.len();
    if next >= VALUES {
        if curving.curves.len() >= curving.bodies.len() {
            m.graphics.look.curves = Some(Rc::new(Curves(curving.curves)));
            return Ok(());
        }
        curving.curves.push(Vec::new());
        return m.push_frame(Frame::Curve(curving));
    }
    let body = *curving.bodies.get(number).ok_or(Error::RangeCheck)?;
    m.graphics.curve_asked = true;
    m.push_frame(Frame::Curve(curving))?;
    let value = u8::try_from(next).unwrap_or(u8::MAX);
    m.push(Object::Real(f32::from(value) / 255.0))?;
    m.enter(body)
}

/// A component between 0 and 1 as a byte, a half up.
pub(super) fn byte(v: f32) -> u8 {
    (0..=u8::MAX).find(|b| f32::from(*b) + 0.5 > v * 255.0).unwrap_or(u8::MAX)
}

impl Curves {
    /// What becomes of `value`; `which` is red, green, blue or gray.
    fn of(&self, which: usize, value: u8) -> u8 {
        let curve = self.0.get(which).or(self.0.first());
        curve.and_then(|c| c.get(usize::from(value))).copied().unwrap_or(value)
    }

    fn real(&self, which: usize, value: f32) -> f32 {
        f32::from(self.of(which, byte(value))) / 255.0
    }

    /// Of an ink it is the light that is left that goes through the curve (§7.3).
    fn ink(&self, which: usize, value: f32) -> f32 {
        1.0 - self.real(which, 1.0 - value)
    }

    pub(crate) fn colour(&self, colour: Colour) -> Colour {
        let rgb = |[r, g, b]: [f32; 3]| [self.real(0, r), self.real(1, g), self.real(2, b)];
        let cmyk = |[c, m, y, k]: [f32; 4]| {
            [self.ink(0, c), self.ink(1, m), self.ink(2, y), self.ink(3, k)]
        };
        match colour {
            Colour::Gray(v) => Colour::Gray(self.real(3, v)),
            Colour::Rgb(v) => Colour::Rgb(rgb(v)),
            Colour::Cmyk(v) => Colour::Cmyk(cmyk(v)),
            Colour::Pattern { number, under } => {
                let under = match under {
                    Under::None => Under::None,
                    Under::Gray(v) => Under::Gray(self.real(3, v)),
                    Under::Rgb(v) => Under::Rgb(rgb(v)),
                    Under::Cmyk(v) => Under::Cmyk(cmyk(v)),
                };
                Colour::Pattern { number, under }
            }
        }
    }

    /// Changes bytes of colours with so many components, the first of which is component `from` of one: where the next
    /// goes on.
    pub(crate) fn bytes(&self, components: usize, from: usize, bytes: &mut [u8]) -> usize {
        let mut at = from;
        for value in bytes {
            *value = match components {
                1 => self.of(3, *value),
                3 => self.of(at, *value),
                _ => !self.of(at, !*value),
            };
            at = at.saturating_add(1);
            if at >= components {
                at = 0;
            }
        }
        at
    }

    /// The table for gray samples of `bits` bits, which stand for `decode`.
    pub(crate) fn table(&self, bits: u8, decode: &[f64]) -> Samples {
        let count = 1u32.wrapping_shl(bits.min(8).into());
        let last = f64::from(count.saturating_sub(1).max(1));
        let (from, to) = match *decode {
            [from, to] => (from, to),
            _ => (0.0, 1.0),
        };
        let value = |n: u32| crate::number::single(from + (to - from) * f64::from(n) / last);
        let table = (0..count).map(|n| self.of(3, byte(value(n)))).collect();
        Samples::Indexed { components: 1, table }
    }
}
