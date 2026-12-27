//! Character maps (§5.11.4), and the procedures of the set `CIDInit` with which a program says what is in one.

use std::rc::Rc;

use mainsheet_cmap::CMap;

use super::font::entry;
use super::{put, resource};
use crate::error::Error;
use crate::faces::{self, Draft};
use crate::machine::{Done, Halt, Machine};
use crate::object::{Access, DictId, Object};

/// The category of them among the resources.
pub(super) const CMAP: &str = "CMap";

/// The key in a map's dictionary that says which of ours it is; no program can come upon it by chance.
const MAP_KEY: &str = "%map";

/// The procedures of `CIDInit`; those for lists that say nothing about glyphs only take their operands.
pub(super) const OPERATORS: super::Group = &[
    ("%cid begincmap", |m| {
        m.fonts.faces.draft = Some(Draft::default());
        Ok(())
    }),
    ("%cid endcmap", |m| {
        let dict = m.dicts.last().copied().ok_or(Error::DictStackUnderflow)?;
        let vertical = entry(m, dict, "WMode")? == Some(Object::Int(1));
        if let Some((number, ranges)) = m.fonts.faces.finished(vertical)? {
            charge(m, ranges)?;
            mark(m, dict, number)?;
        }
        Ok(())
    }),
    ("%cid usecmap", |m| {
        let key = m.pop_key()?;
        let Some(Object::Dict { id, .. }) = find(m, key)? else {
            return Err(Error::UndefinedResource.into());
        };
        let base = of(m, id)?;
        charge(m, base.as_ref().map_or(0, |b| b.ranges.len().saturating_add(b.spaces.len())))?;
        if let Some(draft) = &mut m.fonts.faces.draft {
            draft.base = base;
        }
        Ok(())
    }),
    ("%cid beginrearrangedfont", |m| m.pop().and(m.pop()).map(|_| ()).map_err(Into::into)),
    ("%cid endrearrangedfont", |_| Ok(())),
    ("%cid usefont", |m| m.pop().map(|_| ()).map_err(Into::into)),
    ("%cid begincodespacerange", begin_list),
    ("%cid endcodespacerange", |m| {
        listed(m, |m, entry: &[Object; 2]| {
            let (low, high) = (text(m, entry[0])?, text(m, entry[1])?);
            draft(m, |d| d.space(&low, &high))
        })
    }),
    ("%cid begincidchar", begin_list),
    ("%cid endcidchar", |m| {
        listed(m, |m, entry: &[Object; 2]| {
            let (code, cid) = (text(m, entry[0])?, number(entry[1])?);
            draft(m, |d| d.range(&code, &code, cid))
        })
    }),
    ("%cid begincidrange", begin_list),
    ("%cid endcidrange", |m| {
        listed(m, |m, entry: &[Object; 3]| {
            let (first, last) = (text(m, entry[0])?, text(m, entry[1])?);
            let cid = number(entry[2])?;
            draft(m, |d| d.range(&first, &last, cid))
        })
    }),
    ("%cid beginbfchar", begin_list),
    ("%cid endbfchar", end_list),
    ("%cid beginbfrange", begin_list),
    ("%cid endbfrange", end_list),
    ("%cid beginnotdefchar", begin_list),
    ("%cid endnotdefchar", end_list),
    ("%cid beginnotdefrange", begin_list),
    ("%cid endnotdefrange", end_list),
];

/// A list in a map: how many entries come, for which a mark is as good.
fn begin_list(m: &mut Machine<'_>) -> Done {
    m.pop_int()?;
    m.push(Object::Mark)
}

fn end_list(m: &mut Machine<'_>) -> Done {
    m.pop_to_mark()?;
    Ok(())
}

/// Hands the entries of a list, of `N` operands each, to `each`.
fn listed<const N: usize>(
    m: &mut Machine<'_>,
    each: impl Fn(&mut Machine<'_>, &[Object; N]) -> Result<(), Error>,
) -> Done {
    let all = m.pop_to_mark()?;
    charge(m, all.len())?;
    let (entries, rest) = all.as_chunks::<N>();
    if !rest.is_empty() {
        return Err(Error::RangeCheck.into());
    }
    for entry in entries {
        each(m, entry)?;
    }
    Ok(())
}

fn draft(
    m: &mut Machine<'_>,
    add: impl FnOnce(&mut Draft) -> Result<(), Error>,
) -> Result<(), Error> {
    m.fonts.faces.draft.as_mut().map_or(Err(Error::Undefined), add)
}

/// The bytes of a code.
fn text(m: &Machine<'_>, object: Object) -> Result<Vec<u8>, Error> {
    let Object::String { part, .. } = object else { return Err(Error::TypeCheck) };
    let bytes = m.memory.bytes(part);
    if bytes.len() > mainsheet_cmap::MAX_CODE_LEN {
        Err(Error::RangeCheck)
    } else {
        Ok(bytes.to_vec())
    }
}

fn number(object: Object) -> Result<u32, Error> {
    let Object::Int(value) = object else { return Err(Error::TypeCheck) };
    u32::try_from(value).map_err(|_e| Error::RangeCheck)
}

/// Units for `ranges` of a map: they are put in order, one by one, among all.
fn charge(m: &mut Machine<'_>, ranges: usize) -> Done {
    m.charge(u64::try_from(ranges).unwrap_or(u64::MAX).saturating_mul(16))
}

fn mark(m: &mut Machine<'_>, dict: DictId, map: u32) -> Result<(), Error> {
    let map = i32::try_from(map).map_err(|_e| Error::LimitCheck)?;
    put(&mut m.memory, dict, MAP_KEY, Object::Int(map))
}

/// The map that the dictionary `dict` stands for.
pub(super) fn of(m: &mut Machine<'_>, dict: DictId) -> Result<Option<Rc<CMap>>, Error> {
    let Some(Object::Int(number)) = entry(m, dict, MAP_KEY)? else { return Ok(None) };
    Ok(u32::try_from(number).ok().and_then(|n| m.fonts.faces.map(n)))
}

/// The map called `key`: the program's own, or a predefined one.
pub(super) fn find(m: &mut Machine<'_>, key: Object) -> Result<Option<Object>, Halt> {
    if let Some(found) = resource::find_in(m, CMAP, key)? {
        return Ok(Some(found));
    }
    let Object::Name { id, .. } = key else { return Ok(None) };
    let name = m.memory.name_text(id).to_vec();
    let number = if let Some(number) = m.fonts.faces.unpacked(&name) {
        number
    } else {
        let Some(map) = CMap::named(faces::as_known(&name)) else { return Ok(None) };
        // Whether there is room for it or not.
        charge(m, map.ranges.len())?;
        m.fonts.faces.keep_predefined(&name, map)?
    };
    let vertical = m.fonts.faces.map(number).is_some_and(|map| map.vertical);
    let global = m.state.global;
    let dict = m.memory.new_dict(5, global)?;
    let info = super::cid::system_info(m, faces::ordering(&name).unwrap_or(b"Identity"))?;
    for (name, value) in [
        ("CMapName", key),
        ("CMapType", Object::Int(1)),
        ("WMode", Object::Int(i32::from(vertical))),
        ("CIDSystemInfo", info),
    ] {
        put(&mut m.memory, dict, name, value)?;
    }
    mark(m, dict, number)?;
    m.memory.set_dict_access(dict, Access::ReadOnly)?;
    Ok(Some(Object::dict(dict)))
}
