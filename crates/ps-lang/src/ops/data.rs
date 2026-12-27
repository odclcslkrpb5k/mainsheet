//! Arrays, strings, dictionaries, and `save` and `restore` (§8.1).

use crate::error::Error;
use crate::machine::{Building, Done, Frame, Halt, Machine, Scanned};
use crate::object::{Access, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("array", |m| {
        let len = m.pop_count()?;
        let part = m.memory.new_array(len, m.state.global)?;
        m.push(Object::array(part))
    }),
    ("string", |m| {
        let len = m.pop_count()?;
        let part = m.memory.new_string(len, m.state.global)?;
        m.push(Object::string(part))
    }),
    ("dict", |m| {
        let max = m.pop_count()?;
        let id = m.memory.new_dict(max, m.state.global)?;
        m.push(Object::dict(id))
    }),
    ("[", |m| m.push(Object::Mark)),
    ("<<", |m| m.push(Object::Mark)),
    ("]", |m| {
        let items = m.pop_to_mark()?;
        let part = m.memory.array(&items, m.state.global)?;
        m.push(Object::array(part))
    }),
    (">>", |m| {
        let items = m.pop_to_mark()?;
        let (pairs, odd) = items.as_chunks::<2>();
        if !odd.is_empty() {
            return Err(Error::RangeCheck.into());
        }
        let count = u32::try_from(pairs.len()).map_err(|_e| Error::LimitCheck)?;
        let id = m.memory.new_dict(count, m.state.global)?;
        for [key, value] in pairs {
            let key = m.key(*key)?;
            m.memory.put(id, key, *value)?;
        }
        m.push(Object::dict(id))
    }),
    ("length", |m| {
        let len = match m.pop()? {
            Object::Array { part, .. } | Object::String { part, .. } => part.len(),
            Object::Dict { id, .. } => m.memory.dict_len(id),
            Object::Name { id, .. } => {
                u32::try_from(m.memory.name_text(id).len()).unwrap_or(u32::MAX)
            }
            _ => return Err(Error::TypeCheck.into()),
        };
        m.push(Object::Int(crate::number::count(len)))
    }),
    ("maxlength", |m| {
        let id = m.pop_dict(Access::ReadOnly)?;
        m.push(Object::Int(crate::number::count(m.memory.dict_max(id))))
    }),
    ("get", get),
    ("put", put),
    ("getinterval", |m| {
        let (len, from) = (m.pop_count()?, m.pop_count()?);
        let part = match m.pop()? {
            Object::Array { part, exec, access, packed } if access >= Access::ReadOnly => {
                let part = part.part(from, len).ok_or(Error::RangeCheck)?;
                Object::Array { part, exec, access, packed }
            }
            Object::String { part, exec, access } if access >= Access::ReadOnly => {
                let part = part.part(from, len).ok_or(Error::RangeCheck)?;
                Object::String { part, exec, access }
            }
            Object::Array { .. } | Object::String { .. } => return Err(Error::InvalidAccess.into()),
            _ => return Err(Error::TypeCheck.into()),
        };
        m.push(part)
    }),
    ("putinterval", put_interval),
    ("aload", |m| {
        let object = m.pop()?;
        let Object::Array { part, access, .. } = object else {
            return Err(Error::TypeCheck.into());
        };
        if access < Access::ReadOnly {
            return Err(Error::InvalidAccess.into());
        }
        m.charge(u64::from(part.len()))?;
        for index in 0..part.len() {
            let item = m.memory.item(part, index).unwrap_or(Object::Null);
            m.push(item)?;
        }
        m.push(object)
    }),
    ("astore", |m| {
        let object = m.pop()?;
        let Object::Array { part, access: Access::Unlimited, .. } = object else {
            let is_array = matches!(object, Object::Array { .. });
            return Err(if is_array { Error::InvalidAccess } else { Error::TypeCheck }.into());
        };
        m.charge(u64::from(part.len()))?;
        let count = usize::try_from(part.len()).map_err(|_e| Error::RangeCheck)?;
        let items = m.operands.top(count)?.to_vec();
        for (index, item) in (0u32..).zip(items) {
            m.memory.set_item(part, index, item)?;
        }
        m.operands.drop(count);
        m.push(object)
    }),
    ("packedarray", |m| {
        let count = usize::try_from(m.pop_count()?).map_err(|_e| Error::RangeCheck)?;
        let items = m.operands.top(count)?.to_vec();
        let part = m.memory.array(&items, m.state.global)?;
        m.operands.drop(count);
        m.push(Object::array(part).packed(true))
    }),
    ("setpacking", |m| {
        m.state.packing = m.pop_bool()?;
        Ok(())
    }),
    ("currentpacking", |m| m.push(Object::Bool(m.state.packing))),
    ("begin", |m| {
        let id = m.pop_dict(Access::ExecuteOnly)?;
        m.open_dict(id)
    }),
    ("end", |m| Ok(m.end_dict()?)),
    ("def", |m| {
        let value = m.pop()?;
        let key = m.pop_key()?;
        let dict = *m.dicts.last().ok_or(Error::DictStackUnderflow)?;
        store(m, dict, key, value)
    }),
    ("load", |m| {
        let key = m.pop_key()?;
        let found = m.dicts.iter().rev().find_map(|dict| m.memory.get(*dict, key));
        let value = found.ok_or_else(|| missing(m, key))?;
        m.push(value)
    }),
    ("store", |m| {
        let value = m.pop()?;
        let key = m.pop_key()?;
        let holder = m.dicts.iter().rev().find(|dict| m.memory.get(**dict, key).is_some());
        let dict = *holder.or(m.dicts.last()).ok_or(Error::DictStackUnderflow)?;
        store(m, dict, key, value)
    }),
    ("known", |m| {
        let key = m.pop_key()?;
        let id = m.pop_dict(Access::ReadOnly)?;
        let is = m.memory.get(id, key).is_some();
        m.push(Object::Bool(is))
    }),
    ("where", |m| {
        let key = m.pop_key()?;
        let holder = m.dicts.iter().rev().find(|dict| m.memory.get(**dict, key).is_some()).copied();
        if let Some(dict) = holder {
            m.push(Object::dict(dict))?;
        }
        m.push(Object::Bool(holder.is_some()))
    }),
    ("undef", |m| {
        let key = m.pop_key()?;
        let id = m.pop_dict(Access::Unlimited)?;
        m.memory.remove(id, key)?;
        Ok(())
    }),
    ("currentdict", |m| {
        let dict = *m.dicts.last().ok_or(Error::DictStackUnderflow)?;
        m.push(Object::dict(dict))
    }),
    ("countdictstack", |m| {
        let count = i32::try_from(m.dicts.len()).unwrap_or(i32::MAX);
        m.push(Object::Int(count))
    }),
    ("dictstack", |m| {
        let into = m.pop_array(Access::Unlimited)?;
        let count = u32::try_from(m.dicts.len()).map_err(|_e| Error::RangeCheck)?;
        let part = into.part(0, count).ok_or(Error::RangeCheck)?;
        for (index, dict) in (0u32..).zip(m.dicts.clone()) {
            m.memory.set_item(part, index, Object::dict(dict))?;
        }
        m.push(Object::array(part))
    }),
    ("cleardictstack", |m| {
        m.dicts.truncate(super::ALWAYS_OPEN);
        Ok(())
    }),
    ("search", |m| {
        let (sought, whole) = (m.pop()?, m.pop()?);
        let (Object::String { part: sought, .. }, Object::String { part, exec, access }) =
            (sought, whole)
        else {
            return Err(Error::TypeCheck.into());
        };
        // At most twice the length of both, whatever they are.
        m.charge(u64::from(part.len()).saturating_add(u64::from(sought.len())).saturating_mul(2))?;
        let place = find(m.memory.bytes(part), m.memory.bytes(sought));
        let of = |part| Object::String { part, exec, access };
        let Some(at) = place.and_then(|at| u32::try_from(at).ok()) else {
            m.push(whole)?;
            return m.push(Object::Bool(false));
        };
        let after = at.saturating_add(sought.len());
        let rest = part.part(after, part.len().saturating_sub(after)).ok_or(Error::RangeCheck)?;
        let found = part.part(at, sought.len()).ok_or(Error::RangeCheck)?;
        let before = part.part(0, at).ok_or(Error::RangeCheck)?;
        for piece in [rest, found, before] {
            m.push(of(piece))?;
        }
        m.push(Object::Bool(true))
    }),
    ("anchorsearch", |m| {
        let (sought, whole) = (m.pop()?, m.pop()?);
        let (Object::String { part: sought, .. }, Object::String { part, exec, access }) =
            (sought, whole)
        else {
            return Err(Error::TypeCheck.into());
        };
        m.charge(u64::from(sought.len()) / 8)?;
        if !m.memory.bytes(part).starts_with(m.memory.bytes(sought)) {
            m.push(whole)?;
            return m.push(Object::Bool(false));
        }
        let of = |part| Object::String { part, exec, access };
        let rest = part.part(sought.len(), part.len().saturating_sub(sought.len()));
        m.push(of(rest.ok_or(Error::RangeCheck)?))?;
        m.push(of(part.part(0, sought.len()).ok_or(Error::RangeCheck)?))?;
        m.push(Object::Bool(true))
    }),
    ("token", token),
    ("bind", bind),
    ("null", |m| m.push(Object::Null)),
    ("save", |m| {
        // Before the memory is saved, or half of it would have happened.
        m.graphics.has_room()?;
        let save = m.memory.save()?;
        let states = m.graphics.states.len();
        m.graphics.save(Some(save))?;
        let files = m.files.mark();
        m.state.saves.push(super::Saved { save, files, states, global: m.state.global });
        m.push(Object::Save(save))
    }),
    ("restore", restore),
    ("setglobal", |m| {
        m.state.global = m.pop_bool()?;
        Ok(())
    }),
    ("currentglobal", |m| m.push(Object::Bool(m.state.global))),
    ("gcheck", |m| {
        let is_local = m.pop()?.is_local();
        m.push(Object::Bool(!is_local))
    }),
];

/// Sets a key in a dictionary of the program's; `systemdict` is not one.
fn store(m: &mut Machine<'_>, dict: crate::object::DictId, key: Object, value: Object) -> Done {
    if m.memory.dict_access(dict) < Access::Unlimited {
        return Err(Error::InvalidAccess.into());
    }
    Ok(m.memory.put(dict, key, value)?)
}

fn missing(m: &mut Machine<'_>, key: Object) -> Error {
    if let Object::Name { id, .. } = key {
        m.state.missing = Some(id);
    }
    Error::Undefined
}

fn get(m: &mut Machine<'_>) -> Done {
    let index = m.pop()?;
    let object = m.pop()?;
    let value = match (object, index) {
        (Object::Dict { id, .. }, _) => {
            if m.memory.dict_access(id) < Access::ReadOnly {
                return Err(Error::InvalidAccess.into());
            }
            let key = m.key(index)?;
            m.memory.get(id, key).ok_or_else(|| missing(m, key))?
        }
        (Object::Array { access, .. } | Object::String { access, .. }, Object::Int(_))
            if access < Access::ReadOnly =>
        {
            return Err(Error::InvalidAccess.into());
        }
        (Object::Array { part, .. }, Object::Int(at)) => {
            let at = u32::try_from(at).map_err(|_e| Error::RangeCheck)?;
            m.memory.item(part, at).ok_or(Error::RangeCheck)?
        }
        (Object::String { part, .. }, Object::Int(at)) => {
            let one = u32::try_from(at).ok().and_then(|at| part.part(at, 1));
            let byte = m.memory.bytes(one.ok_or(Error::RangeCheck)?).first();
            Object::Int(i32::from(*byte.ok_or(Error::RangeCheck)?))
        }
        _ => return Err(Error::TypeCheck.into()),
    };
    m.push(value)
}

fn put(m: &mut Machine<'_>) -> Done {
    let (value, index, object) = (m.pop()?, m.pop()?, m.pop()?);
    match (object, index) {
        (Object::Dict { id, .. }, _) => {
            let key = m.key(index)?;
            store(m, id, key, value)
        }
        (Object::Array { access, .. } | Object::String { access, .. }, Object::Int(_))
            if access < Access::Unlimited =>
        {
            Err(Error::InvalidAccess.into())
        }
        (Object::Array { part, .. }, Object::Int(at)) => {
            let at = u32::try_from(at).map_err(|_e| Error::RangeCheck)?;
            Ok(m.memory.set_item(part, at, value)?)
        }
        (Object::String { part, .. }, Object::Int(at)) => {
            let Object::Int(value) = value else { return Err(Error::TypeCheck.into()) };
            let one = u32::try_from(at).ok().and_then(|at| part.part(at, 1));
            let byte = u8::try_from(value).map_err(|_e| Error::RangeCheck)?;
            let one = m.memory.bytes_mut(one.ok_or(Error::RangeCheck)?).first_mut();
            *one.ok_or(Error::RangeCheck)? = byte;
            Ok(())
        }
        _ => Err(Error::TypeCheck.into()),
    }
}

fn put_interval(m: &mut Machine<'_>) -> Done {
    let from = m.pop()?;
    let at = m.pop_count()?;
    let into = m.pop()?;
    match (into, from) {
        (Object::Array { access, .. } | Object::String { access, .. }, _)
            if access < Access::Unlimited =>
        {
            Err(Error::InvalidAccess.into())
        }
        (Object::Array { part: into, .. }, Object::Array { part: from, .. }) => {
            let part = into.part(at, from.len()).ok_or(Error::RangeCheck)?;
            m.charge(u64::from(from.len()).saturating_mul(4))?;
            // They may lie over one another.
            let items = m.memory.items(from).to_vec();
            for (index, item) in (0u32..).zip(items) {
                m.memory.set_item(part, index, item)?;
            }
            Ok(())
        }
        (Object::String { part: into, .. }, Object::String { part: from, .. }) => {
            let part = into.part(at, from.len()).ok_or(Error::RangeCheck)?;
            m.charge(u64::from(from.len()) / 4)?;
            let bytes = m.memory.bytes(from).to_vec();
            for (to, from) in m.memory.bytes_mut(part).iter_mut().zip(bytes) {
                *to = from;
            }
            Ok(())
        }
        _ => Err(Error::TypeCheck.into()),
    }
}

/// Where `sought` first is in `whole`, in time that grows with the two lengths and not their product (Knuth, Morris
/// and Pratt).
fn find(whole: &[u8], sought: &[u8]) -> Option<usize> {
    let Some(first) = sought.first() else { return Some(0) };
    if sought.len() == 1 {
        return whole.iter().position(|b| b == first);
    }
    let mut shorter = vec![0usize; sought.len()];
    let mut length = 0usize;
    let back = |shorter: &[usize], length: usize| {
        shorter.get(length.saturating_sub(1)).copied().unwrap_or(0)
    };
    for at in 1..sought.len() {
        while length > 0 && sought.get(at) != sought.get(length) {
            length = back(&shorter, length);
        }
        length = length.saturating_add(usize::from(sought.get(at) == sought.get(length)));
        if let Some(slot) = shorter.get_mut(at) {
            *slot = length;
        }
    }
    length = 0;
    for (at, byte) in whole.iter().enumerate() {
        while length > 0 && sought.get(length) != Some(byte) {
            length = back(&shorter, length);
        }
        length = length.saturating_add(usize::from(sought.get(length) == Some(byte)));
        if length == sought.len() {
            return at.saturating_add(1).checked_sub(length);
        }
    }
    None
}

/// The next object of a file or a string.
fn token(m: &mut Machine<'_>) -> Done {
    let from = m.pop()?;
    let (id, string) = match from {
        Object::File { id, .. } => (id, None),
        Object::String { part, .. } => {
            m.charge(u64::from(part.len()) / 8)?;
            let bytes = m.memory.bytes(part).to_vec();
            (m.files.of_bytes(bytes)?, Some((part, from)))
        }
        _ => return Err(Error::TypeCheck.into()),
    };
    let mut open: Option<Box<Building>> = None;
    let scanned = loop {
        match m.scan(id, &mut open, string.is_some()) {
            Ok(Scanned::Part) => m.charge(16)?,
            other => break other,
        }
    };
    let left = u32::try_from(m.files.window(id).len()).unwrap_or(u32::MAX);
    if string.is_some() {
        m.files.close(id);
    }
    let object = match scanned {
        Ok(Scanned::Object(object)) => object,
        Ok(Scanned::Part | Scanned::End) if open.is_some() => return Err(Error::Syntax.into()),
        Ok(Scanned::Part | Scanned::End) => return m.push(Object::Bool(false)),
        // Within braces the words before are gone: a procedure that gives a procedure in pieces is not read here.
        Err(Halt::Ask(..)) if open.is_some() => return Err(Error::Io.into()),
        Err(why) => return Err(why),
    };
    if let Some((part, Object::String { exec, access, .. })) = string {
        let rest = part.part(part.len().saturating_sub(left), left).ok_or(Error::RangeCheck)?;
        m.push(Object::String { part: rest, exec, access })?;
    }
    m.push(object)?;
    m.push(Object::Bool(true))
}

/// Puts operators in the place of their names, in a procedure and those within it (§3.12.1). Those that contain
/// themselves are met once: what has been bound holds no such name any more.
fn bind(m: &mut Machine<'_>) -> Done {
    let top = m.operands.peek(0)?;
    let Object::Array { part, access, .. } = top else { return Err(Error::TypeCheck.into()) };
    // One that cannot be written was bound before, where its names may have meant something else (§8.2).
    if access < Access::Unlimited {
        return Ok(());
    }
    let mut left: Vec<Part> = vec![part];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(part) = left.pop() {
        if !seen.insert((part.global, part.start, part.len)) {
            continue;
        }
        m.charge(u64::from(part.len()).saturating_add(8))?;
        for index in 0..part.len() {
            match m.memory.item(part, index) {
                Some(Object::Name { id, exec: true }) => {
                    if let Some(operator @ Object::Operator(_)) = m.look_up(id) {
                        m.memory.set_item(part, index, operator)?;
                    }
                }
                Some(Object::Array {
                    part: inner,
                    exec: true,
                    access: Access::Unlimited,
                    packed,
                }) => {
                    let access = Access::ReadOnly;
                    let bound = Object::Array { part: inner, exec: true, access, packed };
                    m.memory.set_item(part, index, bound)?;
                    left.push(inner);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn restore(m: &mut Machine<'_>) -> Done {
    let Object::Save(save) = m.pop()? else { return Err(Error::TypeCheck.into()) };
    if !m.memory.is_saved(save) {
        return Err(Error::InvalidRestore.into());
    }
    let looked_at = m.operands.len().saturating_add(m.frames.len().saturating_mul(16));
    m.charge(u64::try_from(looked_at).unwrap_or(u64::MAX))?;
    let before = m.state.saves.iter().position(|s| s.save == save);
    let found = before.and_then(|at| m.state.saves.get(at)).copied();
    // The state that a font's or a pattern's procedure has to go back to is of a time after that `save`.
    if m.frames.iter().any(|f| f.began_with().is_some_and(|saves| Some(saves) > before)) {
        return Err(Error::InvalidRestore.into());
    }
    let states = found.map_or(0, |s| s.states);
    let is_newer = |o: &Object| match o {
        Object::State(number) => usize::try_from(*number).is_ok_and(|n| n >= states),
        _ => m.memory.is_newer(*o, save),
    };
    let open = m.dicts.iter().map(|d| Object::dict(*d)).any(|o| is_newer(&o));
    let running = m.frames.iter().flat_map(Frame::holds).any(|o| is_newer(&o));
    if open || running || m.operands.all().iter().any(is_newer) {
        return Err(Error::InvalidRestore.into());
    }
    m.memory.restore(save)?;
    m.graphics.restore_to(save);
    if let Some(found) = found {
        m.files.cut(found.files);
        m.state.global = found.global;
        m.graphics.states.truncate(states);
        // A file that was opened since is at its end, wherever it is still under way.
        m.frames.retain(|frame| frame.file().is_none_or(|id| m.files.is_open(id)));
        m.state.saves.retain(|s| s.save < save);
    }
    Ok(())
}
