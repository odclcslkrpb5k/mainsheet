//! User paths (§4.6): a path as one operand, as numbers and operators in an array, or as two strings or arrays, one of
//! numbers and one of codes. Its operators mean what they mean here, whatever the program has made of their names; so
//! nothing of it is executed.

use std::rc::Rc;

use mainsheet_raster::Segment;

use super::path::{Build, build, segments};
use crate::error::Error;
use crate::machine::{Done, Machine};
use crate::number;
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("uappend", |m| {
        let path = m.pop()?;
        let before = m.graphics.look.bounds.take();
        let outcome = append(m, path);
        m.graphics.look.bounds = before;
        outcome
    }),
    ("upath", upath),
];

/// The operators of a user path, each at the place that is its code (§4.6.2), and how many numbers it takes.
const CODES: [(&str, Build, usize); 12] = [
    ("setbbox", Build::SetBounds, 4),
    ("moveto", Build::MoveTo, 2),
    ("rmoveto", Build::RMoveTo, 2),
    ("lineto", Build::LineTo, 2),
    ("rlineto", Build::RLineTo, 2),
    ("curveto", Build::CurveTo, 6),
    ("rcurveto", Build::RCurveTo, 6),
    ("arc", Build::Arc, 5),
    ("arcn", Build::Arcn, 5),
    ("arct", Build::Arct, 5),
    ("closepath", Build::Close, 0),
    ("ucache", Build::Cache, 0),
];

/// A code above this says how often the next one is meant: so many times more than this.
const REPEATS: u8 = 32;

/// The longest list of numbers: they are taken out of the program's memory, in twice as many bytes.
const MOST_NUMBERS: u32 = 2 << 20;

/// Units for reading a number or a code.
const READ: u64 = 8;

/// Whether `top` is six numbers, and not a user path, which has an operator in it or an array.
pub(super) fn is_matrix(m: &Machine<'_>, top: Object) -> bool {
    let Object::Array { part, .. } = top else { return false };
    if part.len() != 6 {
        return false;
    }
    let items = m.memory.items(part);
    items.iter().all(|o| o.number().is_some())
}

/// Puts the current path aside for one of an operand; `paint.rs` has it back.
pub(super) fn put_aside(m: &mut Machine<'_>) -> Done {
    let bounds = m.graphics.look.bounds.take();
    let empty = m.graphics.counted(mainsheet_raster::Path::new())?;
    m.graphics.aside = Some((std::mem::replace(&mut m.graphics.look.path, empty), bounds));
    Ok(())
}

/// Takes a user path, and puts it in the place of the current one.
pub(super) fn pop(m: &mut Machine<'_>) -> Done {
    let path = m.pop()?;
    put_aside(m)?;
    let outcome = append(m, path);
    if outcome.is_err()
        && let Some((path, bounds)) = m.graphics.aside.take()
    {
        (m.graphics.look.path, m.graphics.look.bounds) = (path, bounds);
    }
    outcome
}

fn append(m: &mut Machine<'_>, path: Object) -> Done {
    let Object::Array { part, access, .. } = path else { return Err(Error::TypeCheck.into()) };
    if access < Access::ExecuteOnly {
        return Err(Error::InvalidAccess.into());
    }
    m.charge(u64::from(part.len()).saturating_mul(READ))?;
    let items = m.memory.items(part).to_vec();
    if let [data @ (Object::Array { .. } | Object::String { .. }), Object::String { part, .. }] =
        *items.as_slice()
    {
        let codes = m.memory.bytes(part).to_vec();
        return encoded(m, data, &codes);
    }
    let mut numbers: Vec<f64> = Vec::new();
    for item in items {
        if let Some(v) = item.number() {
            // The operator that takes the most takes six.
            if numbers.len() >= 6 {
                return Err(Error::TypeCheck.into());
            }
            numbers.push(f64::from(v));
            continue;
        }
        let name = match item {
            Object::Name { id, .. } => String::from_utf8_lossy(m.memory.name_text(id)).into_owned(),
            Object::Operator(op) => super::name_of(op).to_owned(),
            _ => return Err(Error::TypeCheck.into()),
        };
        let (_, what, count) =
            CODES.iter().find(|(known, ..)| *known == name).ok_or(Error::TypeCheck)?;
        if numbers.len() != *count {
            return Err(Error::TypeCheck.into());
        }
        build(m, *what, &numbers)?;
        numbers.clear();
    }
    if numbers.is_empty() { Ok(()) } else { Err(Error::TypeCheck.into()) }
}

fn encoded(m: &mut Machine<'_>, data: Object, codes: &[u8]) -> Done {
    let numbers = numbers(m, data)?;
    let mut rest = numbers.as_slice();
    let mut times = 1u8;
    for code in codes {
        if *code > REPEATS {
            times = code.saturating_sub(REPEATS);
            continue;
        }
        let (_, what, count) = CODES.get(usize::from(*code)).ok_or(Error::TypeCheck)?;
        for _ in 0..std::mem::replace(&mut times, 1) {
            m.charge(READ.saturating_mul(8))?;
            let (now, later) = rest.split_at_checked(*count).ok_or(Error::TypeCheck)?;
            build(m, *what, now)?;
            rest = later;
        }
    }
    Ok(())
}

/// The numbers of an array, or of a string that holds them in binary (§3.14.5): four bytes that say how, and how
/// many, and then each in two or four.
pub(super) fn numbers(m: &mut Machine<'_>, list: Object) -> Result<Vec<f64>, crate::machine::Halt> {
    let (Object::Array { part, access, .. } | Object::String { part, access, .. }) = list else {
        return Err(Error::TypeCheck.into());
    };
    if access < Access::ReadOnly {
        return Err(Error::InvalidAccess.into());
    }
    if part.len() > MOST_NUMBERS {
        return Err(Error::LimitCheck.into());
    }
    m.charge(u64::from(part.len()).saturating_mul(READ))?;
    if matches!(list, Object::Array { .. }) {
        let items = m.memory.items(part).iter();
        let all: Option<Vec<f64>> = items.map(|o| o.number().map(f64::from)).collect();
        return Ok(all.ok_or(Error::TypeCheck)?);
    }
    decoded(m.memory.bytes(part)).ok_or_else(|| Error::TypeCheck.into())
}

fn decoded(bytes: &[u8]) -> Option<Vec<f64>> {
    /// The byte that says that numbers follow.
    const NUMBERS: u8 = 149;
    let (&[mark, form, a, b], data) = bytes.split_first_chunk::<4>()?;
    // From 128 on the low byte comes first.
    let (low_first, form) = (form >= 128, form % 128);
    let count = usize::from(if low_first {
        u16::from_le_bytes([a, b])
    } else {
        u16::from_be_bytes([a, b])
    });
    if mark != NUMBERS {
        return None;
    }
    let fraction = |bits: u8| (-f64::from(bits)).exp2();
    let two = |c: &[u8; 2]| if low_first { i16::from_le_bytes(*c) } else { i16::from_be_bytes(*c) };
    let four =
        |c: &[u8; 4]| if low_first { u32::from_le_bytes(*c) } else { u32::from_be_bytes(*c) };
    let all: Vec<f64> = match form {
        // Whole numbers with so many bits behind the point.
        0..=31 => {
            let (all, _) = data.as_chunks::<4>();
            all.iter()
                .take(count)
                .map(|c| f64::from(four(c).cast_signed()) * fraction(form))
                .collect()
        }
        32..=47 => {
            let (all, _) = data.as_chunks::<2>();
            let bits = form.saturating_sub(32);
            all.iter().take(count).map(|c| f64::from(two(c)) * fraction(bits)).collect()
        }
        // Reals, as IEEE has them; 49 is as this machine has them, which is the same with the low byte first.
        48 | 49 => {
            let (all, _) = data.as_chunks::<4>();
            let native = form == 49;
            let real =
                |c: &[u8; 4]| if native { f32::from_le_bytes(*c) } else { f32::from_bits(four(c)) };
            all.iter().take(count).map(|c| f64::from(real(c))).collect()
        }
        _ => return None,
    };
    (all.len() == count && all.iter().all(|v| v.is_finite())).then_some(all)
}

/// `upath`: the current path as a user path.
fn upath(m: &mut Machine<'_>) -> Done {
    let caches = m.pop_bool()?;
    m.graphics.current()?;
    let path = Rc::clone(&m.graphics.look.path);
    // Seven items for a curve.
    m.charge(segments(path.path()).saturating_mul(READ.saturating_mul(7)))?;
    let back = m.inverse()?;
    let depth = m.operands.len();
    super::named("pathbbox").map(super::act).ok_or(Error::Undefined)?(m)?;
    let mut items = m.operands.top(4)?.to_vec();
    m.operands.drop(m.operands.len().saturating_sub(depth));
    let operator = |name: &str| super::named(name).map_or(Object::Null, Object::Operator);
    items.push(operator("setbbox"));
    if caches {
        items.insert(0, operator("ucache"));
    }
    let (moves, lines) = (operator("moveto"), operator("lineto"));
    let (curves, closes) = (operator("curveto"), operator("closepath"));
    for segment in path.path().segments() {
        let (points, name) = match *segment {
            Segment::MoveTo(p) => (vec![p], moves),
            Segment::LineTo(p) => (vec![p], lines),
            Segment::CurveTo(a, b, c) => (vec![a, b, c], curves),
            Segment::Close => (Vec::new(), closes),
        };
        for p in points.into_iter().map(|p| back.apply(p)) {
            items.extend([p.x, p.y].map(|v| Object::Real(number::single(v))));
        }
        items.push(name);
    }
    let part = m.memory.array(&items, m.state.global)?;
    m.push(Object::procedure(part))
}
