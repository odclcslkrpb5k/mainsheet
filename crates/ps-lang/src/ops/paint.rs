//! Painting and insideness (§8.1): fills, strokes and rectangles, by the path or by a user path.

use std::rc::Rc;

use mainsheet_raster::{FillRule, Path, Point, Transform, contains, intersection};

use super::path::{Build, GRAIN, build, clip, segments, stroke_outline};
use super::userpath;
use crate::error::Error;
use crate::machine::{Done, End, Halt, Machine};
use crate::object::Object;

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("fill", |m| fill(m, false)),
    ("eofill", |m| fill(m, true)),
    ("stroke", |m| {
        let matrix = m.graphics.look.matrix;
        stroke(m, &matrix)
    }),
    ("rectfill", |m| {
        rectangles(m)?;
        aside(m, |m| fill(m, false))
    }),
    ("rectstroke", |m| {
        let pen = pen_matrix(m, |_, top| matches!(top, Object::Array { .. }))?;
        rectangles(m)?;
        aside(m, |m| stroke(m, &pen))
    }),
    ("rectclip", |m| {
        rectangles(m)?;
        // The path that was there is gone after this one (§8.2).
        m.graphics.look.path = path_of(m)?;
        clip(m, false)?;
        Ok(m.graphics.new_path()?)
    }),
    ("ufill", |m| {
        userpath::pop(m)?;
        aside(m, |m| fill(m, false))
    }),
    ("ueofill", |m| {
        userpath::pop(m)?;
        aside(m, |m| fill(m, true))
    }),
    ("ustroke", |m| {
        let pen = pen_matrix(m, userpath::is_matrix)?;
        userpath::pop(m)?;
        aside(m, |m| stroke(m, &pen))
    }),
    ("ustrokepath", |m| {
        let pen = pen_matrix(m, userpath::is_matrix)?;
        userpath::pop(m)?;
        m.graphics.look.path = path_of(m)?;
        let path = stroke_outline(m, &pen)?;
        m.graphics.look.bounds = None;
        Ok(m.graphics.set_path(path)?)
    }),
    ("infill", |m| hits(m, |_| Ok(()), Inside::Fill(FillRule::NonZero))),
    ("ineofill", |m| hits(m, |_| Ok(()), Inside::Fill(FillRule::EvenOdd))),
    ("instroke", |m| hits(m, |_| Ok(()), Inside::Stroke)),
    ("inufill", |m| hits(m, userpath::pop, Inside::Fill(FillRule::NonZero))),
    ("inueofill", |m| hits(m, userpath::pop, Inside::Fill(FillRule::EvenOdd))),
    ("inustroke", |m| hits(m, userpath::pop, Inside::Stroke)),
    ("execform", |m| {
        let form = m.pop_dict(crate::object::Access::ReadOnly)?;
        let part = |m: &mut Machine<'_>, name: &str| {
            Ok::<Object, Halt>(super::font::entry(m, form, name)?.ok_or(Error::Undefined)?)
        };
        let (matrix, bounds) = (part(m, "Matrix")?, part(m, "BBox")?);
        let Object::Array { part: body, .. } = part(m, "PaintProc")? else {
            return Err(Error::TypeCheck.into());
        };
        let [left, bottom, right, top] = userpath::numbers(m, bounds)?[..] else {
            return Err(Error::RangeCheck.into());
        };
        m.graphics.save(None)?;
        let back = super::named("grestore").map_or(Object::Null, Object::Operator);
        m.push_frame(crate::machine::Frame::One(back))?;
        m.push(matrix)?;
        let matrix = m.pop_matrix()?;
        m.graphics.look.matrix = matrix.then(&m.graphics.look.matrix);
        for v in [left, bottom, right - left, top - bottom] {
            m.push_real(v)?;
        }
        rectangles(m)?;
        m.graphics.look.path = path_of(m)?;
        clip(m, false)?;
        m.graphics.new_path()?;
        m.push(Object::dict(form))?;
        m.enter(body)
    }),
    ("erasepage", |m| {
        if !m.graphics.look.nowhere {
            m.graphics.page.begin();
        }
        Ok(())
    }),
];

/// Units for painting anything at all, for each segment that is written, and for each number of a dash pattern:
/// `tests/meter.rs` measures them.
const PAINT: u64 = 256;
const WRITE: u64 = 128;

/// Charges what painting the path will write.
fn pay(m: &mut Machine<'_>, dash: usize) -> Done {
    let clip = u64::try_from(m.graphics.page.clip_cost(&m.graphics.look.clip)).unwrap_or(u64::MAX);
    let dash = u64::try_from(dash).unwrap_or(u64::MAX);
    let written = segments(m.graphics.look.path.path()).saturating_add(clip).saturating_add(dash);
    m.charge(written.saturating_mul(WRITE).saturating_add(PAINT))
}

/// Charges what the clip takes that something else is painted under.
pub(super) fn pay_for_clip(m: &mut Machine<'_>) -> Done {
    let clip = u64::try_from(m.graphics.page.clip_cost(&m.graphics.look.clip)).unwrap_or(u64::MAX);
    m.charge(clip.saturating_mul(WRITE).saturating_add(PAINT))
}

/// Whether there was room for what was painted: a page that is full ends the program, and is shown.
pub(super) fn found_room(m: &Machine<'_>) -> Done {
    if m.graphics.page.is_full() { Err(Halt::End(End::PageFull)) } else { Ok(()) }
}

fn fill(m: &mut Machine<'_>, even_odd: bool) -> Done {
    pay(m, 0)?;
    let path = Rc::clone(&m.graphics.look.path);
    m.graphics.fill(path.path(), even_odd);
    m.graphics.new_path()?;
    found_room(m)
}

fn stroke(m: &mut Machine<'_>, pen: &Transform) -> Done {
    pay(m, m.graphics.look.pen.dash.len())?;
    let path = Rc::clone(&m.graphics.look.path);
    m.graphics.stroke(path.path(), pen);
    m.graphics.new_path()?;
    found_room(m)
}

/// The path that [`rectangles`] or a user path has put in the place of the current one, which is back.
fn path_of(m: &mut Machine<'_>) -> Result<Rc<mainsheet_ps_page::Counted>, Error> {
    let aside = m.graphics.aside.take().ok_or(Error::NoCurrentPoint)?;
    m.graphics.look.bounds = aside.1;
    Ok(std::mem::replace(&mut m.graphics.look.path, aside.0))
}

/// Does `what` with the path of an operand, and has the current one back afterwards, whatever happens.
fn aside(m: &mut Machine<'_>, what: impl FnOnce(&mut Machine<'_>) -> Done) -> Done {
    let outcome = what(m);
    path_of(m)?;
    outcome
}

/// The matrix a stroke is made under: one more on top of the operands goes before the current one.
fn pen_matrix(
    m: &mut Machine<'_>,
    is_one: fn(&Machine<'_>, Object) -> bool,
) -> Result<Transform, Error> {
    let top = m.operands.peek(0)?;
    let current = m.graphics.look.matrix;
    Ok(if is_one(m, top) { m.pop_matrix()?.then(&current) } else { current })
}

/// Puts the rectangles of the operands in the place of the path: four numbers, or an array or a string of them.
fn rectangles(m: &mut Machine<'_>) -> Done {
    let top = m.operands.peek(0)?;
    let numbers = if top.number().is_some() {
        let four: [f64; 4] = m.pop_numbers()?;
        four.to_vec()
    } else {
        let list = m.pop()?;
        userpath::numbers(m, list)?
    };
    let (all, rest) = numbers.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(Error::RangeCheck.into());
    }
    userpath::put_aside(m)?;
    let outcome = all.iter().try_for_each(|[x, y, width, height]| {
        build(m, Build::MoveTo, &[*x, *y])?;
        build(m, Build::RLineTo, &[*width, 0.0])?;
        build(m, Build::RLineTo, &[0.0, *height])?;
        build(m, Build::RLineTo, &[-*width, 0.0])?;
        build(m, Build::Close, &[])
    });
    if outcome.is_err() {
        path_of(m)?;
    }
    outcome
}

/// What a point may be inside of.
#[derive(Debug, Clone, Copy)]
enum Inside {
    Fill(FillRule),
    Stroke,
}

/// Whether what would be painted has the point of the operands in it, or any of the inside of a user path there
/// (§8.2, `infill`); of the current path, or of one that `taken` takes from the operands first.
fn hits(m: &mut Machine<'_>, taken: fn(&mut Machine<'_>) -> Done, inside: Inside) -> Done {
    let matrix = m.graphics.look.matrix;
    // For `ustroke` a matrix may lie on top.
    let pen = match inside {
        Inside::Stroke => pen_matrix(m, userpath::is_matrix)?,
        Inside::Fill(_) => matrix,
    };
    taken(m)?;
    let of_user_path = m.graphics.aside.is_some();
    let (path, rule) = match inside {
        Inside::Fill(rule) => (m.graphics.look.path.path().clone(), rule),
        Inside::Stroke => (stroke_outline(m, &pen)?, FillRule::NonZero),
    };
    if of_user_path {
        path_of(m)?;
    }
    let found = probe(m, &path, rule)?;
    m.push(Object::Bool(found))
}

fn probe(m: &mut Machine<'_>, path: &Path, rule: FillRule) -> Result<bool, Halt> {
    if m.operands.peek(0)?.number().is_some() {
        let [x, y] = m.pop_numbers()?;
        let point = m.graphics.look.matrix.apply(Point::new(x, y));
        return m.geometry(|_, budget| contains(path, rule, point, GRAIN, budget));
    }
    userpath::pop(m)?;
    let probe = path_of(m)?;
    let both = [(path, rule), (probe.path(), FillRule::NonZero)];
    let common = m.geometry(|_, budget| intersection(&both, GRAIN, budget))?;
    Ok(!common.is_empty())
}
