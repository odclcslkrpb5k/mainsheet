//! Resources (§3.9): named things in categories. Those that come with the interpreter are few; a program brings its own.

use crate::error::Error;
use crate::machine::{Done, Frame, Machine};
use crate::object::{Access, DictId, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("findresource", |m| {
        let (category, key) = (m.pop_key()?, m.pop_key()?);
        let found = find(m, category, key)?.ok_or(Error::UndefinedResource)?;
        m.push(found)
    }),
    ("defineresource", |m| {
        let category = m.pop_key()?;
        let value = m.pop()?;
        let key = m.pop_key()?;
        if is_font(m, category)? {
            super::font::define(m, key, value)?;
        } else {
            put_in(m, category, key, value)?;
        }
        m.push(value)
    }),
    ("undefineresource", |m| {
        let (category, key) = (m.pop_key()?, m.pop_key()?);
        remove_from(m, category, key)
    }),
    ("resourcestatus", |m| {
        let (category, key) = (m.pop_key()?, m.pop_key()?);
        let is_there = find(m, category, key)?.is_some();
        if is_there {
            // In memory by a `defineresource`, and of no size anybody could use (§8.2).
            m.push(Object::Int(0))?;
            m.push(Object::Int(0))?;
        }
        m.push(Object::Bool(is_there))
    }),
    ("resourceforall", for_all),
    ("%cmap begincmap", |_| Ok(())),
    ("%cmap endcmap", |_| Ok(())),
    ("%cmap usecmap", |m| m.pop().map(|_| ()).map_err(Into::into)),
    ("%cmap beginrearrangedfont", |m| m.pop().and(m.pop()).map(|_| ()).map_err(Into::into)),
    ("%cmap endrearrangedfont", |_| Ok(())),
    ("%cmap usefont", |m| m.pop().map(|_| ()).map_err(Into::into)),
    ("%cmap begincodespacerange", begin_list),
    ("%cmap endcodespacerange", end_list),
    ("%cmap beginbfchar", begin_list),
    ("%cmap endbfchar", end_list),
    ("%cmap beginbfrange", begin_list),
    ("%cmap endbfrange", end_list),
    ("%cmap begincidchar", begin_list),
    ("%cmap endcidchar", end_list),
    ("%cmap begincidrange", begin_list),
    ("%cmap endcidrange", end_list),
    ("%cmap beginnotdefchar", begin_list),
    ("%cmap endnotdefchar", end_list),
    ("%cmap beginnotdefrange", begin_list),
    ("%cmap endnotdefrange", end_list),
];

/// A list in a character map: how many entries come, for which a mark is as good.
fn begin_list(m: &mut Machine<'_>) -> Done {
    m.pop_int()?;
    m.push(Object::Mark)
}

fn end_list(m: &mut Machine<'_>) -> Done {
    m.pop_to_mark()?;
    Ok(())
}

fn is_font(m: &mut Machine<'_>, category: Object) -> Result<bool, Error> {
    Ok(category == Object::name(m.memory.name(super::font::FONT.as_bytes())?))
}

fn put_in(m: &mut Machine<'_>, category: Object, key: Object, value: Object) -> Done {
    let instances =
        instances(m, category, m.state.global, true)?.ok_or(Error::UndefinedResource)?;
    Ok(m.memory.put(instances, key, value)?)
}

fn remove_from(m: &mut Machine<'_>, category: Object, key: Object) -> Done {
    for global in [false, true] {
        if let Some(instances) = instances(m, category, global, false)? {
            m.memory.remove(instances, key)?;
        }
    }
    Ok(())
}

/// Notes `value` as the program's resource `key` of `category`.
pub(super) fn define(m: &mut Machine<'_>, category: &str, key: Object, value: Object) -> Done {
    let category = Object::name(m.memory.name(category.as_bytes())?);
    put_in(m, category, key, value)
}

pub(super) fn undefine(m: &mut Machine<'_>, category: &str, key: Object) -> Done {
    let category = Object::name(m.memory.name(category.as_bytes())?);
    remove_from(m, category, key)
}

/// The resource `key` of `category`, if the program has defined it, or it is an encoding.
pub(super) fn find_in(
    m: &mut Machine<'_>,
    category: &str,
    key: Object,
) -> Result<Option<Object>, Error> {
    let category = Object::name(m.memory.name(category.as_bytes())?);
    own(m, category, key)
}

/// The resource `key` of `category`: the program's own first.
pub(crate) fn find(
    m: &mut Machine<'_>,
    category: Object,
    key: Object,
) -> Result<Option<Object>, Error> {
    match own(m, category, key)? {
        Some(found) => Ok(Some(found)),
        None => built_in(m, category, key),
    }
}

fn own(m: &mut Machine<'_>, category: Object, key: Object) -> Result<Option<Object>, Error> {
    for global in [false, true] {
        if let Some(instances) = instances(m, category, global, false)?
            && let Some(found) = m.memory.get(instances, key)
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The dictionary of `category`, in local memory or global; made if it is to be there.
fn instances(
    m: &mut Machine<'_>,
    category: Object,
    global: bool,
    make: bool,
) -> Result<Option<DictId>, Error> {
    let all = if global { m.state.global_resources } else { m.state.resources };
    if let Some(Object::Dict { id, .. }) = m.memory.get(all, category) {
        return Ok(Some(id));
    }
    if !make {
        return Ok(None);
    }
    let id = m.memory.new_dict(0, global)?;
    m.memory.put(all, category, Object::dict(id))?;
    Ok(Some(id))
}

/// The categories of the reference (table 3.8) that a program may ask about.
const CATEGORIES: [&[u8]; 14] = [
    b"Font",
    b"CIDFont",
    b"CMap",
    b"FontSet",
    b"Encoding",
    b"Form",
    b"Pattern",
    b"ProcSet",
    b"ColorSpace",
    b"ColorRendering",
    b"Halftone",
    b"Filter",
    b"Category",
    b"Generic",
];

/// Its filters.
const FILTERS: [&[u8]; 9] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"RunLengthDecode",
    b"LZWDecode",
    b"FlateDecode",
    b"SubFileDecode",
    b"DCTDecode",
    b"CCITTFaxDecode",
    b"ReusableStreamDecode",
];

/// What there is without the program's doing: a set of procedures for reading character maps, and that there are
/// categories and filters at all.
fn built_in(m: &mut Machine<'_>, category: Object, key: Object) -> Result<Option<Object>, Error> {
    if is_font(m, category)? {
        return super::font::stand_in(m, key).map(Some);
    }
    let (Object::Name { id: category, .. }, Object::Name { id: key, .. }) = (category, key) else {
        return Ok(None);
    };
    let (category, key) = (m.memory.name_text(category).to_vec(), m.memory.name_text(key).to_vec());
    let is_known = match category.as_slice() {
        b"Category" => CATEGORIES.contains(&key.as_slice()),
        b"Filter" => FILTERS.contains(&key.as_slice()),
        b"ProcSet" => matches!(key.as_slice(), b"CIDInit" | b"FontSetInit" | b"ColorRendering"),
        b"ColorRendering" => key == b"DefaultColorRendering",
        _ => false,
    };
    if !is_known {
        return Ok(None);
    }
    let id = m.memory.new_dict(0, m.state.global)?;
    if key == b"CIDInit" {
        character_maps(m, id)?;
    }
    Ok(Some(Object::dict(id)))
}

/// The operators that a character map is written with: they take their operands, and nothing reads the map yet.
fn character_maps(m: &mut Machine<'_>, into: DictId) -> Result<(), Error> {
    for name in crate::ops::names().filter(|n| n.starts_with("%cmap ")) {
        let Some(op) = crate::ops::named(name) else { continue };
        let name = name.trim_start_matches("%cmap ");
        super::put(&mut m.memory, into, name, Object::Operator(op))?;
    }
    Ok(())
}

/// `template procedure scratch category resourceforall`: the names of the program's own that fit.
fn for_all(m: &mut Machine<'_>) -> Done {
    let category = m.pop_key()?;
    let scratch = m.pop_string(Access::Unlimited)?;
    let body = m.pop_procedure()?;
    let template = m.pop_string(Access::ReadOnly)?;
    let template = m.memory.bytes(template).to_vec();
    let mut names = Vec::new();
    for global in [false, true] {
        let Some(instances) = instances(m, category, global, false)? else { continue };
        let mut slot = 0u32;
        while let Some(entry) = m.memory.entry(instances, slot) {
            m.charge(16)?;
            slot = slot.saturating_add(1);
            let Some((Object::Name { id, .. }, _)) = entry else { continue };
            let text = m.memory.name_text(id).to_vec();
            let steps = text.len().saturating_mul(template.len().max(1));
            m.charge(u64::try_from(steps).unwrap_or(u64::MAX))?;
            if fits(&template, &text)
                && u32::try_from(text.len()).is_ok_and(|len| len <= scratch.len())
            {
                let part = m.memory.string(&text, m.state.global)?;
                names.push(Object::string(part));
            }
        }
    }
    let part = m.memory.array(&names, m.state.global)?;
    m.push_frame(Frame::Each { of: Object::array(part), next: 0, body })
}

/// Whether `text` fits `template`, in which `*` stands for any characters and `?` for one (§8.2, `filenameforall`).
fn fits(template: &[u8], text: &[u8]) -> bool {
    // Where to go on after a `*` that took too little: with one character more.
    let (mut pattern, mut rest) = (template, text);
    let mut again: Option<(&[u8], &[u8])> = None;
    loop {
        match (pattern.split_first(), rest.split_first()) {
            (Some((b'*', after)), _) => {
                again = Some((after, rest));
                pattern = after;
            }
            (Some((p, after)), Some((t, left))) if *p == b'?' || p == t => {
                pattern = after;
                rest = left;
            }
            (None, None) => return true,
            _ => match again {
                Some((after, from)) if !from.is_empty() => {
                    let from = from.get(1..).unwrap_or_default();
                    again = Some((after, from));
                    pattern = after;
                    rest = from;
                }
                _ => return false,
            },
        }
    }
}
