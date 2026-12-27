//! What a program asks about the interpreter and tells it (§8.1, Appendix C). It is told the same everywhere
//! (docs/plan-postscript.md §3): nothing about the machine, and a time that follows the work done.

use super::put;
use crate::error::Error;
use crate::machine::{Done, Machine};
use crate::memory::Memory;
use crate::object::{Access, DictId, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("vmstatus", |m| {
        /// What it says is in use, and at most to be had, in bytes: enough for any program that asks.
        const USED: i32 = 1 << 20;
        const MOST: i32 = 1 << 28;
        let level = i32::try_from(m.state.saves.len()).unwrap_or(i32::MAX);
        for value in [level, USED, MOST] {
            m.push(Object::Int(value))?;
        }
        Ok(())
    }),
    ("usertime", clock),
    ("realtime", clock),
    ("vmreclaim", |m| ignored(m, 1)),
    ("setvmthreshold", |m| ignored(m, 1)),
    ("setobjectformat", |m| ignored(m, 1)),
    ("currentobjectformat", |m| m.push(Object::Int(0))),
    ("setuserparams", |m| ignored(m, 1)),
    ("setsystemparams", |m| ignored(m, 1)),
    ("setdevparams", |m| ignored(m, 2)),
    ("setcacheparams", |m| {
        m.pop_to_mark()?;
        Ok(())
    }),
    ("setcachelimit", |m| ignored(m, 1)),
    ("setucacheparams", |m| {
        m.pop_to_mark()?;
        Ok(())
    }),
    ("currentuserparams", limits),
    ("currentsystemparams", limits),
    ("currentdevparams", |m| {
        m.pop()?;
        let id = m.memory.new_dict(0, m.state.global)?;
        m.push(Object::dict(id))
    }),
    ("currentcacheparams", |m| {
        m.push(Object::Mark)?;
        for value in [CACHE, CACHE, CACHE] {
            m.push(Object::Int(value))?;
        }
        Ok(())
    }),
    ("cachestatus", |m| {
        for value in [0, CACHE, 0, CACHE, 0, CACHE, CACHE] {
            m.push(Object::Int(value))?;
        }
        Ok(())
    }),
    ("ucachestatus", |m| {
        m.push(Object::Mark)?;
        for value in [0, CACHE, 0, CACHE, CACHE] {
            m.push(Object::Int(value))?;
        }
        Ok(())
    }),
    ("startjob", |m| {
        m.pop()?;
        m.pop_bool()?;
        m.push(Object::Bool(false))
    }),
    ("echo", |m| ignored(m, 1)),
    ("defineuserobject", |m| {
        let value = m.pop()?;
        let index = m.pop_count()?;
        let objects = user_objects(m)?;
        m.memory.put(objects, Object::Int(crate::number::count(index)), value)?;
        Ok(())
    }),
    ("undefineuserobject", |m| {
        let index = m.pop_count()?;
        let objects = user_objects(m)?;
        m.memory.remove(objects, Object::Int(crate::number::count(index)))?;
        Ok(())
    }),
    ("execuserobject", |m| {
        let index = m.pop_count()?;
        let objects = user_objects(m)?;
        let object = m.memory.get(objects, Object::Int(crate::number::count(index)));
        m.push_frame(crate::machine::Frame::One(object.ok_or(Error::RangeCheck)?))
    }),
];

/// What the caches are said to hold, in bytes or glyphs: there is nothing of the kind for a program to see to.
const CACHE: i32 = 100_000;

/// Milliseconds that pass for 2^10 units of work: a thousand times what they take, so that a program that waits a
/// while waits a thousandth of it.
fn clock(m: &mut Machine<'_>) -> Done {
    /// It starts anew after 12 days, as it may (§8.2).
    const AROUND: u64 = 1 << 30;
    let milliseconds = (m.work() >> 10) % AROUND;
    m.push(Object::Int(i32::try_from(milliseconds).unwrap_or(0)))
}

fn ignored(m: &mut Machine<'_>, operands: usize) -> Done {
    for _ in 0..operands {
        m.pop()?;
    }
    Ok(())
}

/// The limits that programs ask for (Appendix C), as they are here.
fn limits(m: &mut Machine<'_>) -> Done {
    /// Each by its name there: the stacks as the machine has them, and caches there are none of.
    const LIMITS: [(&str, i32); 16] = [
        ("MaxDictStack", 1_000),
        ("MaxExecStack", 10_000),
        ("MaxOpStack", 100_000),
        ("MaxLocalVM", 1 << 27),
        ("MaxFontItem", CACHE),
        ("MaxFormItem", CACHE),
        ("MaxPatternItem", CACHE),
        ("MaxScreenItem", CACHE),
        ("MaxUPathItem", CACHE),
        ("MaxFormCache", CACHE),
        ("MaxPatternCache", CACHE),
        ("MaxFontCache", CACHE),
        ("MaxOutlineCache", CACHE),
        ("MaxUPathCache", CACHE),
        ("VMReclaim", 0),
        ("VMThreshold", 1 << 20),
    ];
    let count = u32::try_from(LIMITS.len()).unwrap_or(0);
    let id = m.memory.new_dict(count, m.state.global)?;
    for (name, value) in LIMITS {
        put(&mut m.memory, id, name, Object::Int(value))?;
    }
    m.push(Object::dict(id))
}

/// The dictionary of user objects, in `userdict`, as `UserObjects` (§3.7.6): an array there, which no program looks at.
fn user_objects(m: &mut Machine<'_>) -> Result<DictId, Error> {
    let name = Object::name(m.memory.name(b"UserObjects")?);
    let user = *m.dicts.get(super::ALWAYS_OPEN.saturating_sub(1)).ok_or(Error::Undefined)?;
    if let Some(Object::Dict { id, .. }) = m.memory.get(user, name) {
        return Ok(id);
    }
    let id = m.memory.new_dict(0, false)?;
    m.memory.put(user, name, Object::dict(id))?;
    Ok(id)
}

/// What has a value in `systemdict` and `statusdict` from the beginning.
pub(super) fn constants(memory: &mut Memory, system: DictId, status: DictId) -> Result<(), Error> {
    /// The product and its version, as programs that know printers by name are told: one that none of them knows.
    const PRODUCT: &[u8] = b"Mainsheet";
    const VERSION: &[u8] = b"3010";
    for (name, text) in [("product", PRODUCT), ("version", VERSION)] {
        let part = memory.string(text, true)?;
        let value = Object::String { part, exec: false, access: Access::ReadOnly };
        put(memory, system, name, value)?;
        put(memory, status, name, value)?;
    }
    for (name, value) in [("languagelevel", 3), ("revision", 0), ("serialnumber", 0)] {
        put(memory, system, name, Object::Int(value))?;
        put(memory, status, name, Object::Int(value))?;
    }
    // Asked by prologs for printers (the reference leaves this dictionary to each product).
    for (name, value) in [
        ("jobtimeout", 0),
        ("waittimeout", 0),
        ("papertray", 0),
        ("pagecount", 0),
        // Inks of the device: by this Photoshop's files find out whether it has colours.
        ("processcolors", 4),
        ("ramsize", 1 << 28),
    ] {
        put(memory, status, name, Object::Int(value))?;
    }
    for name in ["duplexmode", "tumble", "manualfeed", "pagestackorder"] {
        put(memory, status, name, Object::Bool(false))?;
    }
    // Procedures that take their operands and do nothing.
    for (name, operands) in [
        ("setjobtimeout", 1),
        ("setdefaulttimeouts", 1),
        ("setduplexmode", 1),
        ("settumble", 1),
        ("setpapertray", 1),
        ("setmargins", 2),
        ("setsccbatch", 2),
        ("setresolution", 1),
        ("setpagestackorder", 1),
        ("setprintername", 1),
    ] {
        let pop = super::named("pop").map_or(Object::Null, Object::Operator);
        let part = memory.array(&vec![pop; operands], false)?;
        put(memory, status, name, Object::procedure(part))?;
    }
    Ok(())
}
