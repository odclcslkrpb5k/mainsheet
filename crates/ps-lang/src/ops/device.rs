//! Pages and the page device (§6; docs/plan-postscript.md §6): what a program sets decides the size of its pages, and its
//! procedures for the beginning and the end of a page are run.

use super::put;
use crate::error::Error;
use crate::machine::{Done, Frame, Machine};
use crate::memory::Memory;
use crate::object::{Access, DictId, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("showpage", |m| end_page(m, false)),
    ("copypage", |m| end_page(m, true)),
    // After `EndPage`, which says whether there is to be a page.
    ("%showpage", |m| {
        let is_wanted = m.pop_bool()?;
        if is_wanted {
            m.page_ready(false)?;
        } else {
            m.graphics.page.begin();
        }
        m.graphics.reset()?;
        begin_page(m)
    }),
    ("%copypage", |m| {
        if m.pop_bool()? {
            m.page_ready(true)?;
        }
        begin_page(m)
    }),
    // Before `BeginPage`, and after it: what it paints is on every page, and makes none.
    ("%beginpage", begin_page),
    ("%begun", |m| {
        m.graphics.page.forget_marks();
        Ok(())
    }),
    ("setpagedevice", set_device),
    ("currentpagedevice", |m| m.push(Object::dict(m.graphics.look.device))),
    ("nulldevice", |m| {
        m.graphics.look.nowhere = true;
        Ok(m.graphics.reset()?)
    }),
    ("pdfmark", |m| {
        m.pop_to_mark()?;
        Ok(())
    }),
];

/// What a page device is asked and told about, in the order of [`initial`].
const PAGE_SIZE: &str = "PageSize";
const INSTALL: &str = "Install";
const BEGIN_PAGE: &str = "BeginPage";
const END_PAGE: &str = "EndPage";

fn operator(name: &str) -> Object {
    super::named(name).map_or(Object::Null, Object::Operator)
}

/// The parameters at the beginning, for a page of this size in points.
pub(super) fn initial(memory: &mut Memory, width: f64, height: f64) -> Result<DictId, Error> {
    let real = |v: f64| Object::Real(crate::number::single(v));
    let size = Object::array(memory.array(&[real(width), real(height)], false)?);
    let dots = real(mainsheet_ps_page::DOTS);
    let resolution = Object::array(memory.array(&[dots, dots], false)?);
    let nothing = Object::procedure(memory.new_array(0, false)?);
    let begin = Object::procedure(memory.array(&[operator("pop")], false)?);
    // `{exch pop 2 ne}`: a page, unless the device is only being taken away.
    let end = [operator("exch"), operator("pop"), Object::Int(2), operator("ne")];
    let end = Object::procedure(memory.array(&end, false)?);
    let policies = memory.new_dict(1, false)?;
    put(memory, policies, "PolicyNotFound", Object::Int(1))?;
    let device = memory.new_dict(16, false)?;
    for (name, value) in [
        (PAGE_SIZE, size),
        (INSTALL, nothing),
        (BEGIN_PAGE, begin),
        (END_PAGE, end),
        ("HWResolution", resolution),
        ("ImagingBBox", Object::Null),
        ("NumCopies", Object::Null),
        ("Policies", Object::dict(policies)),
        ("Duplex", Object::Bool(false)),
        ("Tumble", Object::Bool(false)),
        ("ManualFeed", Object::Bool(false)),
    ] {
        put(memory, device, name, value)?;
    }
    memory.set_dict_access(device, Access::ReadOnly)?;
    Ok(device)
}

/// Paper by the names of the procedures that printers have for it (they are in no list of operators, but in every
/// printer's `userdict`), in points.
const PAPERS: [(&str, i32, i32); 13] = [
    ("letter", 612, 792),
    ("lettersmall", 612, 792),
    ("legal", 612, 1008),
    ("ledger", 1224, 792),
    ("11x17", 792, 1224),
    ("note", 612, 792),
    ("a3", 842, 1191),
    ("a4", 595, 842),
    ("a4small", 595, 842),
    ("a5", 420, 595),
    ("a6", 297, 420),
    ("b4", 729, 1032),
    ("b5", 516, 729),
];

/// Defines those names in `user`: each `{<< /PageSize [WIDTH HEIGHT] >> setpagedevice}`, with the dictionary made once.
pub(super) fn papers(memory: &mut Memory, user: DictId) -> Result<(), Error> {
    for (name, width, height) in PAPERS {
        let size = Object::array(memory.array(&[Object::Int(width), Object::Int(height)], false)?);
        let request = memory.new_dict(1, false)?;
        put(memory, request, PAGE_SIZE, size)?;
        let body = memory.array(&[Object::dict(request), operator("setpagedevice")], false)?;
        put(memory, user, name, Object::procedure(body))?;
    }
    Ok(())
}

fn entry(m: &mut Machine<'_>, name: &str) -> Result<Option<Object>, Error> {
    let key = Object::name(m.memory.name(name.as_bytes())?);
    Ok(m.memory.get(m.graphics.look.device, key))
}

/// Has the procedure called `name` run next, if the program has set one.
fn call(m: &mut Machine<'_>, name: &str) -> Done {
    match entry(m, name)? {
        Some(Object::Array { part, .. }) => m.enter(part),
        _ => Ok(()),
    }
}

/// `showpage` and `copypage`: `EndPage` is asked first, with the number of the page and why.
fn end_page(m: &mut Machine<'_>, stays: bool) -> Done {
    /// Units for making a page, some microseconds; and for each line that ends it, for one that is copied has more and
    /// more of them.
    const PAGE: u64 = 1 << 14;
    const LINE: u64 = 256;
    if m.graphics.look.nowhere {
        return Ok(());
    }
    let lines = u64::try_from(m.graphics.page.end_cost()).unwrap_or(u64::MAX);
    m.charge(lines.saturating_mul(LINE).saturating_add(PAGE))?;
    m.push_frame(Frame::One(operator(if stays { "%copypage" } else { "%showpage" })))?;
    m.push(Object::Int(crate::number::count(m.graphics.shown)))?;
    m.push(Object::Int(i32::from(stays)))?;
    call(m, END_PAGE)
}

/// `BeginPage`, with the number of the page.
fn begin_page(m: &mut Machine<'_>) -> Done {
    m.push_frame(Frame::One(operator("%begun")))?;
    m.push(Object::Int(crate::number::count(m.graphics.shown)))?;
    call(m, BEGIN_PAGE)
}

/// `setpagedevice`: what the program asks for goes over what there is.
fn set_device(m: &mut Machine<'_>) -> Done {
    let request = m.pop_dict(Access::ReadOnly)?;
    let before = m.graphics.look.device;
    let room = m.memory.dict_len(before).saturating_add(m.memory.dict_len(request));
    // A dictionary of its own each time, for `grestore` brings the last one back.
    let device = m.memory.new_dict(room, false)?;
    for from in [before, request] {
        for slot in 0u32.. {
            let Some(entry) = m.memory.entry(from, slot) else { break };
            m.charge(8)?;
            if let Some((key, value)) = entry {
                m.memory.put(device, key, value)?;
            }
        }
    }
    let key = Object::name(m.memory.name(PAGE_SIZE.as_bytes())?);
    let size = m.memory.get(device, key);
    let (width, height) = page_size(m, size)?;
    m.memory.set_dict_access(device, Access::ReadOnly)?;
    m.graphics.look.device = device;
    m.graphics.look.nowhere = false;
    m.graphics.set_size(width, height);
    m.graphics.page.begin();
    m.graphics.reset()?;
    m.push_frame(Frame::One(operator("%beginpage")))?;
    call(m, INSTALL)
}

fn page_size(m: &Machine<'_>, size: Option<Object>) -> Result<(f64, f64), Error> {
    /// The longest side of a page in points: 200 inches, as PDF has it (ISO 32000-2, Annex C).
    const LONGEST: f64 = 14_400.0;
    let Some(Object::Array { part, .. }) = size else { return Err(Error::TypeCheck) };
    let &[width, height] = m.memory.items(part.head(3)) else { return Err(Error::RangeCheck) };
    let length = |o: Object| o.number().map(f64::from).ok_or(Error::TypeCheck);
    let (width, height) = (length(width)?, length(height)?);
    let fits = |v: f64| (1.0..=LONGEST).contains(&v);
    if fits(width) && fits(height) { Ok((width, height)) } else { Err(Error::RangeCheck) }
}
