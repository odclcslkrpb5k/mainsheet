//! Operand stack operators (§8.1).

use crate::error::Error;
use crate::machine::{Done, Machine};
use crate::number::count;
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("pop", |m| m.pop().map(|_| ()).map_err(Into::into)),
    ("exch", |m| {
        let (b, a) = (m.pop()?, m.pop()?);
        m.push(b)?;
        m.push(a)
    }),
    ("dup", |m| {
        let top = m.operands.peek(0)?;
        m.push(top)
    }),
    ("copy", copy),
    ("index", |m| {
        let down = usize::try_from(m.pop_count()?).map_err(|_e| Error::RangeCheck)?;
        let object = m.operands.peek(down)?;
        m.push(object)
    }),
    ("roll", roll),
    ("clear", |m| {
        m.operands.drop(m.operands.len());
        Ok(())
    }),
    ("count", |m| {
        let count = i32::try_from(m.operands.len()).unwrap_or(i32::MAX);
        m.push(Object::Int(count))
    }),
    ("mark", |m| m.push(Object::Mark)),
    ("cleartomark", |m| {
        let count = m.above_mark()?;
        m.operands.drop(count.saturating_add(1));
        Ok(())
    }),
    ("counttomark", |m| {
        let count = m.above_mark()?;
        m.push(Object::Int(i32::try_from(count).unwrap_or(i32::MAX)))
    }),
];

/// Units for moving an item from one array to another, which may have to be noted for `restore`.
const ITEM: u64 = 4;

/// The top operands once more, or one composite object into another.
fn copy(m: &mut Machine<'_>) -> Done {
    let top = m.pop()?;
    match top {
        Object::Int(count) => {
            let count = usize::try_from(count).map_err(|_e| Error::RangeCheck)?;
            m.charge(u64::try_from(count).unwrap_or(u64::MAX))?;
            let items = m.operands.top(count)?.to_vec();
            items.into_iter().try_for_each(|item| m.push(item))
        }
        Object::Array { part: to, access, exec, packed } => {
            if access < Access::Unlimited {
                return Err(Error::InvalidAccess.into());
            }
            let from = m.pop_array(Access::ReadOnly)?;
            let part = to.part(0, from.len()).ok_or(Error::RangeCheck)?;
            m.charge(u64::from(from.len()).saturating_mul(ITEM))?;
            for index in 0..from.len() {
                let item = m.memory.item(from, index).unwrap_or(Object::Null);
                m.memory.set_item(part, index, item)?;
            }
            m.push(Object::Array { part, access, exec, packed })
        }
        Object::String { part: to, access, exec } => {
            if access < Access::Unlimited {
                return Err(Error::InvalidAccess.into());
            }
            let from = m.pop_string(Access::ReadOnly)?;
            let part = to.part(0, from.len()).ok_or(Error::RangeCheck)?;
            m.charge(u64::from(from.len()) / 8)?;
            let bytes = m.memory.bytes(from).to_vec();
            for (to, from) in m.memory.bytes_mut(part).iter_mut().zip(bytes) {
                *to = from;
            }
            m.push(Object::String { part, access, exec })
        }
        Object::Dict { id: to, .. } => {
            let from = m.pop_dict(Access::ReadOnly)?;
            if m.memory.dict_access(to) < Access::Unlimited {
                return Err(Error::InvalidAccess.into());
            }
            let mut slot = 0u32;
            while let Some(entry) = m.memory.entry(from, slot) {
                if slot.is_multiple_of(64) {
                    m.charge(ITEM.saturating_mul(4 * 64))?;
                }
                slot = slot.saturating_add(1);
                if let Some((key, value)) = entry {
                    m.memory.put(to, key, value)?;
                }
            }
            m.push(top)
        }
        _ => Err(Error::TypeCheck.into()),
    }
}

fn roll(m: &mut Machine<'_>) -> Done {
    let by = m.pop_int()?;
    let count = m.pop_count()?;
    let items = m.operands.top(usize::try_from(count).map_err(|_e| Error::RangeCheck)?)?;
    if !items.is_empty() {
        let by = by.rem_euclid(self::count(count));
        items.rotate_right(usize::try_from(by).unwrap_or(0));
    }
    m.charge(u64::from(count) / 4)
}
