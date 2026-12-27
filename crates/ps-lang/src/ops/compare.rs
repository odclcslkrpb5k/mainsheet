//! Relational, boolean and bitwise operators (§8.1).

use std::cmp::Ordering;

use crate::error::Error;
use crate::machine::{Done, Machine};
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("eq", |m| {
        let equal = equal(m)?;
        m.push(Object::Bool(equal))
    }),
    ("ne", |m| {
        let equal = equal(m)?;
        m.push(Object::Bool(!equal))
    }),
    ("gt", |m| ordered(m, Ordering::is_gt)),
    ("ge", |m| ordered(m, Ordering::is_ge)),
    ("lt", |m| ordered(m, Ordering::is_lt)),
    ("le", |m| ordered(m, Ordering::is_le)),
    ("and", |m| logic(m, |a, b| a & b, |a, b| a & b)),
    ("or", |m| logic(m, |a, b| a | b, |a, b| a | b)),
    ("xor", |m| logic(m, |a, b| a ^ b, |a, b| a ^ b)),
    ("not", |m| {
        let result = match m.pop()? {
            Object::Bool(v) => Object::Bool(!v),
            Object::Int(v) => Object::Int(!v),
            _ => return Err(Error::TypeCheck.into()),
        };
        m.push(result)
    }),
    ("bitshift", |m| {
        let (by, value) = (m.pop_int()?, m.pop_int()?.cast_unsigned());
        let far = by.unsigned_abs();
        let shifted = if by >= 0 { value.checked_shl(far) } else { value.checked_shr(far) };
        m.push(Object::Int(shifted.unwrap_or(0).cast_signed()))
    }),
    ("true", |m| m.push(Object::Bool(true))),
    ("false", |m| m.push(Object::Bool(false))),
];

fn logic(m: &mut Machine<'_>, bools: fn(bool, bool) -> bool, ints: fn(i32, i32) -> i32) -> Done {
    let (b, a) = (m.pop()?, m.pop()?);
    let result = match (a, b) {
        (Object::Bool(a), Object::Bool(b)) => Object::Bool(bools(a, b)),
        (Object::Int(a), Object::Int(b)) => Object::Int(ints(a, b)),
        _ => return Err(Error::TypeCheck.into()),
    };
    m.push(result)
}

/// Numbers by value, strings and names by their text, other composite objects by being the same one.
fn equal(m: &mut Machine<'_>) -> Result<bool, Error> {
    let (b, a) = (m.pop()?, m.pop()?);
    match (a, b) {
        (Object::Int(a), Object::Int(b)) => return Ok(a == b),
        _ => {
            if let (Some(a), Some(b)) = (a.number(), b.number()) {
                return Ok(a.partial_cmp(&b) == Some(Ordering::Equal));
            }
        }
    }
    let text = |o: Object| match o {
        Object::Name { id, .. } => Some(m.memory.name_text(id)),
        Object::String { part, access, .. } if access >= Access::ReadOnly => {
            Some(m.memory.bytes(part))
        }
        _ => None,
    };
    if let (Some(a), Some(b)) = (text(a), text(b)) {
        return Ok(a == b);
    }
    Ok(match (a, b) {
        (Object::Array { part: a, .. }, Object::Array { part: b, .. }) => a == b,
        _ => a.with_exec(false) == b.with_exec(false),
    })
}

/// Two numbers, or two strings byte by byte.
fn ordered(m: &mut Machine<'_>, is: fn(Ordering) -> bool) -> Done {
    let (b, a) = (m.pop()?, m.pop()?);
    let order = match (a, b) {
        (Object::Int(a), Object::Int(b)) => a.cmp(&b),
        (Object::String { part: a, .. }, Object::String { part: b, .. }) => {
            m.charge(u64::from(a.len().min(b.len())) / 8)?;
            m.memory.bytes(a).cmp(m.memory.bytes(b))
        }
        _ => {
            let (a, b) = (a.number().ok_or(Error::TypeCheck)?, b.number().ok_or(Error::TypeCheck)?);
            a.partial_cmp(&b).ok_or(Error::UndefinedResult)?
        }
    };
    m.push(Object::Bool(is(order)))
}
