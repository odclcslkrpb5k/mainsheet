//! Type, attribute and conversion operators (§8.1).

use super::arithmetic::to_int;
use crate::error::Error;
use crate::lexer::{self, Ahead, Word};
use crate::machine::{Done, Machine};
use crate::number;
use crate::object::{Access, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("type", |m| {
        let name = m.pop()?.type_name();
        m.push_name(name, true)
    }),
    ("cvlit", |m| {
        let object = m.pop()?.with_exec(false);
        m.push(object)
    }),
    ("cvx", |m| {
        let object = m.pop()?.with_exec(true);
        m.push(object)
    }),
    ("xcheck", |m| {
        let is = m.pop()?.is_executable();
        m.push(Object::Bool(is))
    }),
    ("executeonly", |m| restrict(m, Access::ExecuteOnly)),
    ("noaccess", |m| restrict(m, Access::None)),
    ("readonly", |m| restrict(m, Access::ReadOnly)),
    ("rcheck", |m| check(m, Access::ReadOnly)),
    ("wcheck", |m| check(m, Access::Unlimited)),
    ("cvi", |m| {
        let value = match numeric(m)? {
            Object::Real(v) => to_int(v)?,
            Object::Int(v) => v,
            _ => return Err(Error::TypeCheck.into()),
        };
        m.push(Object::Int(value))
    }),
    ("cvr", |m| {
        let value = numeric(m)?.number().ok_or(Error::TypeCheck)?;
        m.push(Object::Real(value))
    }),
    ("cvn", |m| {
        let Object::String { part, exec, .. } = m.pop()? else {
            return Err(Error::TypeCheck.into());
        };
        let text = m.memory.bytes(part).to_vec();
        m.push_name(&text, exec)
    }),
    ("cvs", |m| {
        let into = m.pop_string(Access::Unlimited)?;
        let object = m.pop()?;
        let text = spelt(m, object);
        write(m, into, &text)
    }),
    ("cvrs", |m| {
        let into = m.pop_string(Access::Unlimited)?;
        let (base, value) = (m.pop_int()?, m.pop()?);
        let base =
            u32::try_from(base).ok().filter(|b| (2..=36).contains(b)).ok_or(Error::RangeCheck)?;
        let text = match value {
            _ if base == 10 && value.number().is_some() => spelt(m, value),
            Object::Int(v) => in_base(v.cast_unsigned(), base),
            Object::Real(v) => in_base(to_int(v)?.cast_unsigned(), base),
            _ => return Err(Error::TypeCheck.into()),
        };
        write(m, into, &text)
    }),
];

/// Takes rights away from a composite object; none come back (§3.3.2).
fn restrict(m: &mut Machine<'_>, to: Access) -> Done {
    let object = match m.pop()? {
        Object::Array { part, exec, access, packed } => {
            Object::Array { part, exec, access: access.min(to), packed }
        }
        Object::String { part, exec, access } => {
            Object::String { part, exec, access: access.min(to) }
        }
        Object::Dict { id, exec } => {
            let access = m.memory.dict_access(id).min(to);
            m.memory.set_dict_access(id, access)?;
            Object::Dict { id, exec }
        }
        // A file here has no rights that could go.
        file @ Object::File { .. } => file,
        _ => return Err(Error::TypeCheck.into()),
    };
    m.push(object)
}

fn check(m: &mut Machine<'_>, needed: Access) -> Done {
    let access = match m.pop()? {
        Object::Array { access, .. } | Object::String { access, .. } => access,
        Object::Dict { id, .. } => m.memory.dict_access(id),
        Object::File { id, .. } if m.files.is_sink(id) => Access::Unlimited,
        Object::File { .. } => Access::ReadOnly,
        _ => return Err(Error::TypeCheck.into()),
    };
    m.push(Object::Bool(access >= needed))
}

/// A number, or the one that a string spells.
fn numeric(m: &mut Machine<'_>) -> Result<Object, Error> {
    let object = m.pop()?;
    let Object::String { part, .. } = object else { return Ok(object) };
    match lexer::next(m.memory.bytes(part), true)? {
        Ahead::Word(Word::Plain(text), _) => number::parse(text).ok_or(Error::TypeCheck),
        _ => Err(Error::Syntax),
    }
}

/// How `cvs` and `==` write `object`.
pub(super) fn spelt(m: &Machine<'_>, object: Object) -> Vec<u8> {
    match object {
        Object::Bool(v) => v.to_string().into_bytes(),
        Object::Int(v) => v.to_string().into_bytes(),
        Object::Real(v) => number::text(v).into_bytes(),
        Object::Name { id, .. } => m.memory.name_text(id).to_vec(),
        Object::String { part, .. } => m.memory.bytes(part).to_vec(),
        Object::Operator(op) => super::name_of(op).as_bytes().to_vec(),
        _ => b"--nostringval--".to_vec(),
    }
}

/// `value` in `base`, in capital letters, as its 32 bits stand.
fn in_base(value: u32, base: u32) -> Vec<u8> {
    let mut digits = Vec::new();
    let mut rest = value;
    loop {
        let digit = char::from_digit(rest.checked_rem(base).unwrap_or(0), base).unwrap_or('0');
        digits.push(u8::try_from(digit.to_ascii_uppercase()).unwrap_or(b'0'));
        rest = rest.checked_div(base).unwrap_or(0);
        if rest == 0 {
            break;
        }
    }
    digits.reverse();
    digits
}

/// Puts `text` at the beginning of the string `into`, and that part of it on the stack.
pub(super) fn write(m: &mut Machine<'_>, into: Part, text: &[u8]) -> Done {
    let len = u32::try_from(text.len()).map_err(|_e| Error::RangeCheck)?;
    let part = into.part(0, len).ok_or(Error::RangeCheck)?;
    for (to, from) in m.memory.bytes_mut(part).iter_mut().zip(text) {
        *to = *from;
    }
    m.push(Object::string(part))
}
