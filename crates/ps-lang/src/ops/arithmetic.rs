//! Arithmetic and mathematics (§8.1): integers stay integers for as long as they fit, and all else is single precision.

use super::{Pair, finite};
use crate::error::Error;
use crate::machine::{Done, Machine};
use crate::number::{cut, real, single};
use crate::object::Object;

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("add", |m| both(m, i32::checked_add, |a, b| a + b)),
    ("sub", |m| both(m, i32::checked_sub, |a, b| a - b)),
    ("mul", |m| both(m, i32::checked_mul, |a, b| a * b)),
    ("div", |m| {
        let (b, a) = (m.pop_number()?, m.pop_number()?);
        if b == 0.0 {
            return Err(Error::UndefinedResult.into());
        }
        let result = finite(a / b)?;
        m.push(result)
    }),
    ("idiv", |m| ints(m, i32::checked_div)),
    // The least integer by -1 has no quotient, but it has a remainder: none.
    ("mod", |m| ints(m, |a, b| if b == -1 { Some(0) } else { a.checked_rem(b) })),
    ("abs", |m| one(m, i32::checked_abs, f32::abs)),
    ("neg", |m| one(m, i32::checked_neg, |v| -v)),
    ("ceiling", |m| one(m, Some, f32::ceil)),
    ("floor", |m| one(m, Some, f32::floor)),
    // A half goes up, also below 0.
    ("round", |m| one(m, Some, |v| single((f64::from(v) + 0.5).floor()))),
    ("truncate", |m| one(m, Some, f32::trunc)),
    ("sqrt", |m| {
        let v = m.pop_number()?;
        if v < 0.0 {
            return Err(Error::RangeCheck.into());
        }
        m.push(Object::Real(v.sqrt()))
    }),
    ("atan", |m| {
        let (den, num) = (m.pop_number()?, m.pop_number()?);
        if num == 0.0 && den == 0.0 {
            return Err(Error::UndefinedResult.into());
        }
        let angle = f64::from(num).atan2(f64::from(den)).to_degrees();
        let angle = single(if angle < 0.0 { angle + 360.0 } else { angle });
        m.push(Object::Real(if angle >= 360.0 { 0.0 } else { angle }))
    }),
    ("sin", |m| {
        let v = m.pop_number()?;
        m.push(Object::Real(single(sine_cosine(f64::from(v)).0)))
    }),
    ("cos", |m| {
        let v = m.pop_number()?;
        m.push(Object::Real(single(sine_cosine(f64::from(v)).1)))
    }),
    ("exp", |m| {
        let (exponent, base) = (m.pop_number()?, m.pop_number()?);
        let result = finite(single(f64::from(base).powf(f64::from(exponent))))?;
        m.push(result)
    }),
    ("ln", |m| logarithm(m, f64::ln)),
    ("log", |m| logarithm(m, f64::log10)),
    ("rand", |m| {
        m.state.seed = next_random(m.state.seed);
        m.push(Object::Int(m.state.seed.cast_signed()))
    }),
    ("srand", |m| {
        let seed = m.pop_int()?.unsigned_abs() % MODULUS;
        m.state.seed = seed.max(1);
        Ok(())
    }),
    ("rrand", |m| m.push(Object::Int(m.state.seed.cast_signed()))),
];

/// Park and Miller's generator ("Random number generators: good ones are hard to find", 1988): what Adobe's
/// interpreters use too, so that a program's random pattern is the one its author saw. It begins at 1 for every
/// document.
const MULTIPLIER: u64 = 16_807;
const MODULUS: u32 = 2_147_483_647;

fn next_random(seed: u32) -> u32 {
    let next =
        u64::from(seed).saturating_mul(MULTIPLIER).checked_rem(u64::from(MODULUS)).unwrap_or(1);
    u32::try_from(next).unwrap_or(1)
}

/// The sine and the cosine of an angle in degrees, exact at the quarters, on which programs count.
#[expect(clippy::float_cmp, reason = "exactly the quarters, which `rem_euclid` leaves exact")]
pub(crate) fn sine_cosine(degrees: f64) -> (f64, f64) {
    let turned = degrees.rem_euclid(360.0);
    if turned == 0.0 {
        (0.0, 1.0)
    } else if turned == 90.0 {
        (1.0, 0.0)
    } else if turned == 180.0 {
        (0.0, -1.0)
    } else if turned == 270.0 {
        (-1.0, 0.0)
    } else {
        turned.to_radians().sin_cos()
    }
}

/// Of two integers an integer if it fits, else a real.
fn both(
    m: &mut Machine<'_>,
    of_ints: fn(i32, i32) -> Option<i32>,
    of_reals: fn(f64, f64) -> f64,
) -> Done {
    let result = match m.pop_pair()? {
        Pair::Ints(a, b) => match of_ints(a, b) {
            Some(v) => Object::Int(v),
            None => finite(single(of_reals(f64::from(a), f64::from(b))))?,
        },
        Pair::Reals(a, b) => finite(single(of_reals(f64::from(a), f64::from(b))))?,
    };
    m.push(result)
}

fn ints(m: &mut Machine<'_>, of: fn(i32, i32) -> Option<i32>) -> Done {
    let (b, a) = (m.pop_int()?, m.pop_int()?);
    if b == 0 {
        return Err(Error::UndefinedResult.into());
    }
    let result = of(a, b).ok_or(Error::UndefinedResult)?;
    m.push(Object::Int(result))
}

/// Of an integer an integer if it fits, else a real.
fn one(m: &mut Machine<'_>, of_int: fn(i32) -> Option<i32>, of_real: fn(f32) -> f32) -> Done {
    let result = match m.pop()? {
        Object::Int(v) => of_int(v).map_or_else(|| Object::Real(of_real(real(v))), Object::Int),
        Object::Real(v) => Object::Real(of_real(v)),
        _ => return Err(Error::TypeCheck.into()),
    };
    m.push(result)
}

fn logarithm(m: &mut Machine<'_>, of: fn(f64) -> f64) -> Done {
    let v = m.pop_number()?;
    if v <= 0.0 {
        return Err(Error::RangeCheck.into());
    }
    m.push(Object::Real(single(of(f64::from(v)))))
}

/// A real cut off to an integer, or an error if there is none.
pub(super) fn to_int(v: f32) -> Result<i32, Error> {
    cut(v).ok_or(Error::RangeCheck)
}
