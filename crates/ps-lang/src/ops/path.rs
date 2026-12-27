//! Path construction (§8.1). A path is kept in dots: each point goes through the matrix there is when it is added.

#![expect(
    clippy::many_single_char_names,
    reason = "points and their coordinates, as the reference has them"
)]

use std::rc::Rc;

use mainsheet_raster::{
    Cap, Dash, FillRule, Join, Path, Point, Segment, StrokeStyle, Transform, flattened,
    intersection, stroked,
};

use super::matrix::turned;
use crate::error::Error;
use crate::graphics::outline;
use crate::machine::{Done, Frame, Halt, Machine, Walk};
use crate::object::Object;

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("newpath", |m| Ok(m.graphics.new_path()?)),
    ("currentpoint", |m| {
        let p = m.graphics.current()?;
        let p = m.inverse()?.apply(p);
        m.push_point(p)
    }),
    ("moveto", |m| popped::<2>(m, Build::MoveTo)),
    ("rmoveto", |m| popped::<2>(m, Build::RMoveTo)),
    ("lineto", |m| popped::<2>(m, Build::LineTo)),
    ("rlineto", |m| popped::<2>(m, Build::RLineTo)),
    ("curveto", |m| popped::<6>(m, Build::CurveTo)),
    ("rcurveto", |m| popped::<6>(m, Build::RCurveTo)),
    ("arc", |m| popped::<5>(m, Build::Arc)),
    ("arcn", |m| popped::<5>(m, Build::Arcn)),
    ("arct", |m| popped::<5>(m, Build::Arct)),
    ("arcto", |m| {
        let v: [f64; 5] = m.pop_numbers()?;
        for p in arc_between(m, v)? {
            m.push_point(p)?;
        }
        Ok(())
    }),
    ("closepath", |m| build(m, Build::Close, &[])),
    ("setbbox", |m| popped::<4>(m, Build::SetBounds)),
    ("ucache", |_| Ok(())),
    ("flattenpath", |m| {
        let path = m.geometry(|g, budget| flattened(g.look.path.path(), GRAIN, budget))?;
        Ok(m.graphics.set_path(path)?)
    }),
    ("reversepath", |m| {
        m.charge(segments(m.graphics.look.path.path()).saturating_mul(COPY))?;
        let path = reversed(m.graphics.look.path.path());
        Ok(m.graphics.set_path(path)?)
    }),
    ("strokepath", |m| {
        let matrix = m.graphics.look.matrix;
        let path = stroke_outline(m, &matrix)?;
        Ok(m.graphics.set_path(path)?)
    }),
    ("pathbbox", bounds),
    ("pathforall", |m| {
        let mut procedures = [m.pop_procedure()?; 4];
        for slot in procedures.iter_mut().rev().skip(1) {
            *slot = m.pop_procedure()?;
        }
        let path = Rc::clone(&m.graphics.look.path);
        let walk = Walk { path, back: m.inverse()?, next: 0, procedures };
        m.push_frame(Frame::Walk(Box::new(walk)))
    }),
    ("clip", |m| clip(m, false)),
    ("eoclip", |m| clip(m, true)),
    ("initclip", |m| {
        m.graphics.look.clip = Rc::default();
        Ok(())
    }),
    ("clippath", |m| {
        let path = visible(m)?;
        m.graphics.look.bounds = None;
        Ok(m.graphics.set_path(path)?)
    }),
    ("clipsave", |m| Ok(m.graphics.save_clip()?)),
    ("cliprestore", |m| {
        if let Some(clip) = m.graphics.look.clips.pop() {
            m.graphics.look.clip = clip;
        }
        Ok(())
    }),
];

/// Units for copying a segment.
pub(super) const COPY: u64 = 16;

/// For geometry that goes back to the program, in dots: as fine as a page at 150 dpi needs it to look right.
pub(super) const GRAIN: f64 = 8.0;

/// What builds a path: these come from operators, and from user paths (§4.6.2), where each has a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Build {
    SetBounds,
    MoveTo,
    RMoveTo,
    LineTo,
    RLineTo,
    CurveTo,
    RCurveTo,
    Arc,
    Arcn,
    Arct,
    Close,
    /// `ucache`: there is no such cache.
    Cache,
}

fn popped<const N: usize>(m: &mut Machine<'_>, what: Build) -> Done {
    let values: [f64; N] = m.pop_numbers()?;
    build(m, what, &values)
}

/// Adds to the path what `what` says, with its operands.
pub(super) fn build(m: &mut Machine<'_>, what: Build, values: &[f64]) -> Done {
    let matrix = m.graphics.look.matrix;
    let to = |x: f64, y: f64| matrix.apply(Point::new(x, y));
    // From the current point, whatever the matrix was when it was set.
    let level = Transform { e: 0.0, f: 0.0, ..matrix };
    let by = |at: Point, x: f64, y: f64| at + level.apply(Point::new(x, y));
    match (what, values) {
        (Build::MoveTo, &[x, y]) => {
            let p = checked(m, to(x, y))?;
            change(m, |path| path.move_to(p))
        }
        (Build::RMoveTo, &[x, y]) => {
            let p = checked(m, by(m.graphics.current()?, x, y))?;
            change(m, |path| path.move_to(p))
        }
        (Build::LineTo, &[x, y]) => {
            m.graphics.current()?;
            line_to(m, to(x, y))
        }
        (Build::RLineTo, &[x, y]) => {
            let at = m.graphics.current()?;
            line_to(m, by(at, x, y))
        }
        (Build::CurveTo, &[a, b, c, d, x, y]) => {
            m.graphics.current()?;
            curve_to(m, [to(a, b), to(c, d), to(x, y)])
        }
        (Build::RCurveTo, &[a, b, c, d, x, y]) => {
            let at = m.graphics.current()?;
            curve_to(m, [by(at, a, b), by(at, c, d), by(at, x, y)])
        }
        (Build::Arc, &[x, y, r, from, to]) => arc(m, Point::new(x, y), r, from, to, true),
        (Build::Arcn, &[x, y, r, from, to]) => arc(m, Point::new(x, y), r, from, to, false),
        (Build::Arct, &[a, b, c, d, r]) => arc_between(m, [a, b, c, d, r]).map(|_| ()),
        (Build::Close, _) => change(m, Path::close),
        (Build::SetBounds, &[left, bottom, right, top]) => {
            if left > right || bottom > top {
                return Err(Error::RangeCheck.into());
            }
            let corners = [to(left, bottom), to(right, bottom), to(right, top), to(left, top)];
            let mut all = around(&corners);
            if let Some(before) = m.graphics.look.bounds {
                all = joined(all, before);
            }
            m.graphics.look.bounds = Some(all);
            Ok(())
        }
        (Build::Cache, _) => Ok(()),
        // Not that many operands: no caller does that.
        _ => Err(Error::RangeCheck.into()),
    }
}

fn change(m: &mut Machine<'_>, with: impl FnOnce(&mut Path)) -> Done {
    if m.graphics.is_shared() {
        m.charge(segments(m.graphics.look.path.path()).saturating_mul(COPY))?;
    }
    Ok(m.graphics.change_path(with)?)
}

/// `p`, if it is somewhere, and within the box that `setbbox` set.
fn checked(m: &Machine<'_>, p: Point) -> Result<Point, Error> {
    /// What rounding may put a point outside of its box, in dots.
    const ROUNDING: f64 = 0.1;
    if !p.is_finite() {
        return Err(Error::LimitCheck);
    }
    match m.graphics.look.bounds {
        Some([left, bottom, right, top])
            if p.x < left - ROUNDING
                || p.x > right + ROUNDING
                || p.y < bottom - ROUNDING
                || p.y > top + ROUNDING =>
        {
            Err(Error::RangeCheck)
        }
        _ => Ok(p),
    }
}

fn line_to(m: &mut Machine<'_>, p: Point) -> Done {
    let p = checked(m, p)?;
    change(m, |path| path.line_to(p))
}

fn curve_to(m: &mut Machine<'_>, [a, b, c]: [Point; 3]) -> Done {
    let (a, b, c) = (checked(m, a)?, checked(m, b)?, checked(m, c)?);
    change(m, |path| path.curve_to(a, b, c))
}

/// Part of a circle, with a line to where it begins.
fn arc(m: &mut Machine<'_>, centre: Point, radius: f64, from: f64, to: f64, left: bool) -> Done {
    // The end is as far on as it takes to lie ahead of the beginning; what goes around more than once covers no more
    // than once around.
    let ahead = if left { to - from } else { from - to };
    let sweep = if (0.0..=360.0).contains(&ahead) {
        ahead
    } else if ahead < 0.0 {
        ahead.rem_euclid(360.0)
    } else {
        360.0 + ahead.rem_euclid(360.0)
    };
    if !sweep.is_finite() {
        return Err(Error::LimitCheck.into());
    }
    let matrix = m.graphics.look.matrix;
    let at = |angle: f64| {
        let (sin, cos) = turned(angle);
        (centre + Point::new(cos, sin) * radius, Point::new(-sin, cos) * radius)
    };
    let (start, _) = at(from);
    let begin = matrix.apply(start);
    if m.graphics.current().is_ok() {
        line_to(m, begin)?;
    } else {
        let begin = checked(m, begin)?;
        change(m, |path| path.move_to(begin))?;
    }
    // A curve for every quarter or less: it leaves the circle by no more than 0.03% of the radius.
    let mut done = 0.0;
    while done < sweep {
        let next = (done + 90.0f64).min(sweep);
        let sign = if left { 1.0 } else { -1.0 };
        let handle = 4.0 / 3.0 * ((next - done).to_radians() / 4.0).tan() * sign;
        let ((p, along), (q, on)) = (at(from + sign * done), at(from + sign * next));
        let points = [p + along * handle, q - on * handle, q];
        curve_to(m, points.map(|p| matrix.apply(p)))?;
        done = next;
    }
    Ok(())
}

/// `arcto`: the part of a circle that touches the lines from the current point to the first given and on to the second.
/// Returns where it touches them.
fn arc_between(m: &mut Machine<'_>, v: [f64; 5]) -> Result<[Point; 2], Halt> {
    /// Lines that lie on each other have no circle between them.
    const FLAT: f64 = 1e-6;
    let [x1, y1, x2, y2, radius] = v;
    let from = m.inverse()?.apply(m.graphics.current()?);
    let corner = Point::new(x1, y1);
    let (Some(a), Some(b)) =
        ((from - corner).with_length(1.0), (Point::new(x2, y2) - corner).with_length(1.0))
    else {
        return corner_only(m, corner);
    };
    // The angle between the lines, halved: its tangent says how far from the corner the circle touches.
    let half = a.dot(b).clamp(-1.0, 1.0).acos() / 2.0;
    let reach = radius.abs() / half.tan();
    let middle = (a + b).with_length(radius.abs() / half.sin());
    let (Some(middle), true) = (middle, a.cross(b).abs() > FLAT && reach.is_finite()) else {
        return corner_only(m, corner);
    };
    let (p, q, centre) = (corner + a * reach, corner + b * reach, corner + middle);
    let angle = |p: Point| (p.y - centre.y).atan2(p.x - centre.x).to_degrees();
    arc(m, centre, radius.abs(), angle(p), angle(q), a.cross(b) < 0.0)?;
    Ok([p, q])
}

fn corner_only(m: &mut Machine<'_>, corner: Point) -> Result<[Point; 2], Halt> {
    let to = m.graphics.look.matrix.apply(corner);
    line_to(m, to)?;
    Ok([corner, corner])
}

pub(super) fn segments(path: &Path) -> u64 {
    u64::try_from(path.len()).unwrap_or(u64::MAX)
}

/// The smallest box around `points`: left, bottom, right and top.
fn around(points: &[Point]) -> [f64; 4] {
    let far = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    points.iter().fold(far, |all, p| joined(all, [p.x, p.y, p.x, p.y]))
}

fn joined(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a, b);
    [a0.min(b0), a1.min(b1), a2.max(b2), a3.max(b3)]
}

/// The box around `path` in dots, control points included; a point at its end that nothing was drawn from does not count.
fn extent(path: &Path) -> [f64; 4] {
    let drawn = match path.segments() {
        [some @ .., Segment::MoveTo(_)] if !some.is_empty() => some,
        all => all,
    };
    drawn.iter().fold(around(&[]), |all, segment| match *segment {
        Segment::MoveTo(p) | Segment::LineTo(p) => joined(all, around(&[p])),
        Segment::CurveTo(a, b, c) => joined(all, around(&[a, b, c])),
        Segment::Close => all,
    })
}

/// `pathbbox`.
fn bounds(m: &mut Machine<'_>) -> Done {
    m.graphics.current()?;
    m.charge(segments(m.graphics.look.path.path()))?;
    let area = m.graphics.look.bounds.unwrap_or_else(|| extent(m.graphics.look.path.path()));
    let [left, bottom, right, top] = area;
    let back = m.inverse()?;
    let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
    for side in around(&corners.map(|(x, y)| back.apply(Point::new(x, y)))) {
        m.push_real(side)?;
    }
    Ok(())
}

/// Every subpath from its end to its beginning.
fn reversed(path: &Path) -> Path {
    let mut out = Path::new();
    let segments = path.segments();
    let is_start = |s: &Segment| matches!(s, Segment::MoveTo(_));
    for part in segments.chunk_by(|_, next| !is_start(next)) {
        let ends: Vec<Point> = part
            .iter()
            .filter_map(|s| match *s {
                Segment::MoveTo(p) | Segment::LineTo(p) | Segment::CurveTo(_, _, p) => Some(p),
                Segment::Close => None,
            })
            .collect();
        let mut back = ends.iter().rev();
        if let Some(p) = back.next() {
            out.move_to(*p);
        }
        for segment in part.iter().rev() {
            // The beginning, which is the last one here, is where the one before it leads to.
            match *segment {
                Segment::LineTo(_) => {
                    if let Some(p) = back.next() {
                        out.line_to(*p);
                    }
                }
                Segment::CurveTo(a, b, _) => {
                    if let Some(p) = back.next() {
                        out.curve_to(b, a, *p);
                    }
                }
                Segment::MoveTo(_) | Segment::Close => {}
            }
        }
        if part.iter().any(|s| matches!(s, Segment::Close)) {
            out.close();
        }
    }
    out
}

/// What a stroke of the path covers, with the pen under `matrix`.
pub(super) fn stroke_outline(m: &mut Machine<'_>, matrix: &Transform) -> Result<Path, Halt> {
    // Under a matrix with no inverse there is no stroke.
    let Some(back) = matrix.invert() else { return Ok(Path::new()) };
    let pen = m.graphics.look.pen.clone();
    let style = StrokeStyle {
        width: pen.width,
        cap: match pen.cap {
            0 => Cap::Butt,
            1 => Cap::Round,
            _ => Cap::Square,
        },
        join: match pen.join {
            0 => Join::Miter,
            1 => Join::Round,
            _ => Join::Bevel,
        },
        miter_limit: pen.miter,
        dash: Some(Dash { array: pen.dash.to_vec(), phase: pen.phase }),
    };
    m.geometry(|g, budget| {
        budget.spend(segments(g.look.path.path()).saturating_mul(COPY))?;
        let mut path = Path::new();
        for segment in g.look.path.path().segments() {
            match *segment {
                Segment::MoveTo(p) => path.move_to(back.apply(p)),
                Segment::LineTo(p) => path.line_to(back.apply(p)),
                Segment::CurveTo(a, b, c) => {
                    path.curve_to(back.apply(a), back.apply(b), back.apply(c));
                }
                Segment::Close => path.close(),
            }
        }
        stroked(&path, matrix, &style, GRAIN, budget)
    })
}

/// Clips that are narrowed one after another before they are made into one: enough for any drawing, and few enough to go
/// through.
const MAX_STEPS: usize = 64;

/// Narrows the clip by the path.
pub(super) fn clip(m: &mut Machine<'_>, even_odd: bool) -> Done {
    let steps = m.graphics.look.clip.len();
    m.charge(u64::try_from(steps).unwrap_or(0).saturating_mul(COPY))?;
    if steps >= MAX_STEPS {
        let all = visible(m)?;
        let all = m.graphics.counted(all)?;
        m.graphics.look.clip = Rc::default();
        m.graphics.clip_to(all, false);
    }
    let path = Rc::clone(&m.graphics.look.path);
    m.graphics.clip_to(path, even_odd);
    Ok(())
}

/// The inside of the clip, on the page.
fn visible(m: &mut Machine<'_>) -> Result<Path, Halt> {
    m.geometry(|g, budget| {
        let page = outline(g.look.sheet.area);
        let rule = |even_odd| if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let mut all = vec![(&page, FillRule::NonZero)];
        all.extend(g.look.clip.iter().map(|step| (step.path.path(), rule(step.even_odd))));
        if let [_, (only, _)] = *all.as_slice() {
            budget.spend(segments(only).saturating_mul(COPY))?;
            let ([left, bottom, right, top], [l, b, r, t]) = (extent(only), extent(&page));
            // As the program made it, curves and all, if it is all on the page.
            if left >= l && bottom >= b && right <= r && top <= t {
                return Ok(only.clone());
            }
        }
        if all.len() == 1 {
            return Ok(page.clone());
        }
        intersection(&all, GRAIN, budget)
    })
}

/// The next piece of a path for `pathforall`: its operands and its procedure.
pub(crate) fn next_piece(walk: &mut Walk) -> Option<(Vec<Object>, crate::object::Part)> {
    let segment = walk.path.path().segments().get(walk.next)?;
    walk.next = walk.next.saturating_add(1);
    let [moves, lines, curves, closes] = walk.procedures;
    let (points, procedure) = match *segment {
        Segment::MoveTo(p) => (vec![p], moves),
        Segment::LineTo(p) => (vec![p], lines),
        Segment::CurveTo(a, b, c) => (vec![a, b, c], curves),
        Segment::Close => (Vec::new(), closes),
    };
    let real = |v: f64| Object::Real(crate::number::single(v));
    let points = points.into_iter().map(|p| walk.back.apply(p));
    Some((points.flat_map(|p| [real(p.x), real(p.y)]).collect(), procedure))
}
