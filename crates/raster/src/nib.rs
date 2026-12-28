//! Strokes as XPS has them (ECMA-388 §18.6). They differ from PDF's ([`crate::stroke()`], whose pieces are used)
//! where a reader of XPS may not: there is no least width; the start of a line, its end and the ends of its dashes
//! each have a cap of their own; a miter that is too long is cut off, and not made a bevel; a figure may have parts
//! that are not stroked.

use crate::coverage::{PixelBox, Rasterizer};
use crate::flatten::{Polyline, Space, TOLERANCE, polylines};
use crate::geom::{Point, Transform};
use crate::num::f;
use crate::path::Path;
use crate::stroke::{Join, Pen, circle};
use crate::{Budget, Exhausted};

/// How a line or a dash ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum End {
    #[default]
    Flat,
    Round,
    Square,
    Triangle,
}

/// How a path is stroked.
#[derive(Debug, Clone, PartialEq)]
pub struct Nib {
    pub width: f64,
    pub start: End,
    pub end: End,
    /// Both ends of every dash, but where the line itself starts or ends.
    pub dash_end: End,
    pub join: Join,
    /// How far a miter reaches at most, in half widths.
    pub miter_limit: f64,
    /// Lengths of dashes and gaps in turn; none for a line without gaps. An odd one at the end is left out.
    pub dashes: Vec<f64>,
    /// Where in that pattern a line begins.
    pub offset: f64,
}

impl Default for Nib {
    fn default() -> Self {
        Self {
            width: 1.0,
            start: End::Flat,
            end: End::Flat,
            dash_end: End::Flat,
            join: Join::Miter,
            // The standard's (ECMA-388 §11.1).
            miter_limit: 10.0,
            dashes: Vec::new(),
            offset: 0.0,
        }
    }
}

impl Nib {
    /// The limit of its miters: 1 at least, for they reach that far whatever is said.
    fn limit(&self) -> f64 {
        if self.miter_limit.is_finite() { self.miter_limit.max(1.0) } else { 1.0 }
    }

    /// How far from its path a stroke can reach, in device pixels.
    pub(crate) fn reach(&self, ctm: &Transform) -> f64 {
        let (stretch, _) = ctm.singular_values();
        // A miter that is cut off has its corners beside the line, and those lie further out. Other corners have none.
        let miters = if self.join == Join::Miter { self.limit().hypot(1.0) } else { 0.0 };
        self.width / 2.0 * stretch * miters.max(REACH) + REACH_PIXELS
    }

    /// Whether its dashes are too fine for the device to be drawn one by one, and which part of the line they cover.
    fn too_fine(&self, ctm: &Transform) -> Option<f64> {
        let (stretch, _) = ctm.singular_values();
        let pattern = Pattern::of(self).filter(|pattern| pattern.period * stretch < FINEST)?;
        // Caps make each dash longer by the width of the line, but for flat ones; triangles, whose tips meet, by half of it.
        let capped = match self.dash_end {
            End::Flat => 0.0,
            End::Triangle => self.width / 2.0,
            End::Round | End::Square => self.width,
        };
        let dashes = pattern.lengths.as_chunks::<2>().0.iter();
        let covered: f64 = dashes
            .map(|[dash, gap]| {
                // One without length is drawn if it has caps, and not else.
                (dash + capped).min(dash + gap)
            })
            .sum();
        Some((covered / pattern.period).clamp(0.0, 1.0))
    }

    /// How opaque a line drawn with it is, 0 to 1: less than all only if its dashes are too fine to be seen, for then the line
    /// is drawn without gaps and must be as much fainter as there is of them.
    #[must_use]
    pub fn opacity(&self, ctm: &Transform) -> f64 {
        self.too_fine(ctm).unwrap_or(1.0)
    }
}

/// A path to stroke, and whether its figures begin and end where the whole figure does. Where parts of a figure are
/// not stroked, what is left ends as dashes do.
#[derive(Debug, Clone, Copy)]
pub struct Stretch<'p> {
    pub path: &'p Path,
    pub starts: bool,
    pub ends: bool,
}

/// Above this cosine of a turn, within a curve cut into lines, the join is a miter: see `SMOOTH_JOIN_COS` in
/// `stroke.rs`, whose number and reason it has.
const SMOOTH: f64 = 0.9;
/// A piece shorter than this many pixels has no direction to speak of: what is left when a figure returns to its start in
/// sums of decimals.
const SHORTEST: f64 = 1e-3;
/// A pattern that repeats in less than this many pixels cannot be seen, and is drawn as a line without gaps that is as much
/// fainter ([`Nib::opacity`]).
const FINEST: f64 = 0.1;
/// How far beyond the visible box a curve is still cut into lines, in half widths: a square's corner reaches √2.
const REACH: f64 = 1.5;
/// And in pixels on top, for soft edges.
const REACH_PIXELS: f64 = 2.0;

/// Units of work for each point of a round cap, besides what an edge that shows costs.
const CIRCLE_WORK: usize = 24;
/// Units of work for a dash and for a gap, whichever ends it, besides what its edges cost.
const PIECE_WORK: u64 = 60;

/// A place on a line, and how the line turns there.
#[derive(Clone, Copy)]
struct Vertex {
    at: Point,
    /// Within a curve.
    is_inner: bool,
    /// A part without length was here: miters are then cut at once (§18.6.7.3).
    is_dull: bool,
}

/// The edges of `stretches` stroked with `nib`, all in the path's own space, which `ctm` takes to device pixels. All pieces
/// wind the same way: together they are what is inside by the non-zero rule.
pub(crate) fn nib_edges(
    stretches: &[Stretch<'_>],
    ctm: &Transform,
    nib: &Nib,
    raster: &mut Rasterizer,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let (stretch, _) = ctm.singular_values();
    let is_positive = |v: f64| v.is_finite() && v > 0.0;
    if !ctm.is_finite() || !is_positive(stretch) || !is_positive(nib.width) {
        return Ok(());
    }
    let half = nib.width / 2.0;
    let raster_box = raster.visible();
    let space = Space {
        to_out: Transform::IDENTITY,
        out_to_device: *ctm,
        tolerance: TOLERANCE / stretch,
        visible: raster.visible(),
        margin: nib.reach(ctm),
        most_points: usize::MAX,
    };
    let pattern = Pattern::of(nib).filter(|pattern| pattern.period * stretch >= FINEST);
    let circle = circle(half * stretch, budget)?;
    let pen = Pen { pieces: raster, ctm: *ctm, half, circle, miter_limit: nib.limit() };
    let window = Window::of(raster_box, space.margin);
    let mut line = Line { pen, nib, shortest: SHORTEST / stretch, window };
    for part in stretches {
        for polyline in &polylines(part.path, &space, budget)? {
            line.draw(polyline, *part, pattern.as_ref(), budget)?;
        }
    }
    Ok(())
}

/// A pattern of dashes, ready to walk.
struct Pattern {
    lengths: Vec<f64>,
    period: f64,
    /// Which length a line begins in, and what is left of it.
    first: usize,
    left: f64,
}

impl Pattern {
    fn of(nib: &Nib) -> Option<Self> {
        let pairs = nib.dashes.as_chunks::<2>().0.as_flattened();
        let period: f64 = pairs.iter().sum();
        let is_right = pairs.iter().all(|v| v.is_finite() && *v >= 0.0);
        if !is_right || !period.is_finite() || period <= 0.0 {
            return None;
        }
        let mut skip = if nib.offset.is_finite() { nib.offset.rem_euclid(period) } else { 0.0 };
        for (first, &length) in pairs.iter().enumerate() {
            if skip < length || (skip <= length && length <= 0.0) {
                return Some(Self { lengths: pairs.to_vec(), period, first, left: length - skip });
            }
            skip -= length;
        }
        // (By rounding alone: the end of a period is its beginning.)
        let left = pairs.first().copied()?;
        Some(Self { lengths: pairs.to_vec(), period, first: 0, left })
    }

    /// The length of all the periods that fit in `length` with one to spare; 0 if none do.
    fn whole(&self, length: f64) -> f64 {
        let count = crate::num::floor(length / self.period) - 1.0;
        if count > 0.0 { count * self.period } else { 0.0 }
    }

    fn after(&self, index: usize) -> (usize, f64) {
        let next = index.saturating_add(1).checked_rem(self.lengths.len()).unwrap_or(0);
        (next, self.lengths.get(next).copied().unwrap_or(0.0))
    }
}

/// Whether the length of this number is a dash, and not a gap.
fn is_dash(index: usize) -> bool {
    index.is_multiple_of(2)
}

/// Draws lines, piece by piece.
struct Line<'r, 'n> {
    pen: Pen<'r, Rasterizer>,
    nib: &'n Nib,
    shortest: f64,
    window: Window,
}

/// What of the device can show something of a line.
#[derive(Clone, Copy)]
struct Window {
    least: Point,
    most: Point,
}

impl Window {
    fn of(visible: PixelBox, margin: f64) -> Self {
        let corner = |x: i32, y: i32, margin: f64| Point::new(f(x) + margin, f(y) + margin);
        Self {
            least: corner(visible.x0, visible.y0, -margin),
            most: corner(visible.x1, visible.y1, margin),
        }
    }

    /// Which part of the way from `a` to `b` lies within, from 0 to 1; `None` if nothing does.
    fn part(&self, a: Point, b: Point) -> Option<(f64, f64)> {
        let (mut from, mut to) = (0.0f64, 1.0f64);
        for (a, b, least, most) in
            [(a.x, b.x, self.least.x, self.most.x), (a.y, b.y, self.least.y, self.most.y)]
        {
            let way = b - a;
            if way == 0.0 {
                if a < least || a > most {
                    return None;
                }
                continue;
            }
            let (p, q) = ((least - a) / way, (most - a) / way);
            (from, to) = (from.max(p.min(q)), to.min(p.max(q)));
        }
        (from <= to).then_some((from, to))
    }
}

impl Line<'_, '_> {
    fn draw(
        &mut self,
        line: &Polyline,
        part: Stretch<'_>,
        pattern: Option<&Pattern>,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let points = self.vertices(line, budget)?;
        // Where the line itself begins and ends; elsewhere it ends as its dashes do, if it has any.
        let inside = if pattern.is_some() { self.nib.dash_end } else { End::Flat };
        let start = if part.starts { self.nib.start } else { inside };
        let end = if part.ends { self.nib.end } else { inside };
        let Some((first, rest)) = points.split_first() else { return Ok(()) };
        if rest.is_empty() {
            // Without length (§18.6.8): a dot, or its two ends, along the axis.
            if line.closed {
                return self.pen.disc(first.at, budget);
            }
            self.cap(first.at, Point::new(-1.0, 0.0), start, budget)?;
            return self.cap(first.at, Point::new(1.0, 0.0), end, budget);
        }
        match pattern {
            None => self.solid(&points, line.closed, (start, end), budget),
            Some(pattern) => self.dashed(&points, line.closed, (start, end), pattern, budget),
        }
    }

    /// The places of a line, without parts that have no length; a closed one's end is its start, given once.
    fn vertices(&self, line: &Polyline, budget: &mut Budget) -> Result<Vec<Vertex>, Exhausted> {
        budget.spend_usize(line.points.len())?;
        let mut out: Vec<Vertex> = Vec::new();
        for (&at, &is_inner) in line.points.iter().zip(&line.inner) {
            match out.last_mut() {
                Some(last) if (at - last.at).length() < self.shortest => {
                    last.is_dull |= last.at == at;
                }
                _ => out.push(Vertex { at, is_inner, is_dull: false }),
            }
        }
        // The way back to the start may have no length, and that is no part of the figure's.
        if line.closed
            && let [first, .., last] = out.as_slice()
            && (last.at - first.at).length() < self.shortest
        {
            out.pop();
        }
        Ok(out)
    }

    fn solid(
        &mut self,
        points: &[Vertex],
        is_ring: bool,
        (start, end): (End, End),
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let mut before: Option<Point> = None;
        for (a, b) in sides(points, is_ring) {
            let along = direction(a, b);
            match before {
                Some(before) => self.corner(a, before, along, budget)?,
                None if !is_ring => self.cap(a.at, along * -1.0, start, budget)?,
                None => {}
            }
            self.pen.segment(a.at, b.at, budget)?;
            before = Some(along);
        }
        let Some(last) = before else { return Ok(()) };
        let (Some(first), Some(second), Some(end_at)) =
            (points.first(), points.get(1), points.last())
        else {
            return Ok(());
        };
        if is_ring {
            self.corner(first, last, direction(first, second), budget)
        } else {
            self.cap(end_at.at, last, end, budget)
        }
    }

    fn dashed(
        &mut self,
        points: &[Vertex],
        is_ring: bool,
        (start, end): (End, End),
        pattern: &Pattern,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let (mut index, mut left) = (pattern.first, pattern.left);
        let begins_in_dash = is_dash(index);
        let mut before: Option<Point> = None;
        let dash_end = self.nib.dash_end;
        for (a, b) in sides(points, is_ring) {
            let along = direction(a, b);
            if is_dash(index) {
                match before {
                    Some(before) => self.corner(a, before, along, budget)?,
                    None if !is_ring => self.cap(a.at, along * -1.0, start, budget)?,
                    None => {}
                }
            }
            before = Some(along);
            let length = (b.at - a.at).length();
            let mut done = 0.0;
            // Whole periods that cannot be seen are passed over: none of the pattern's places changes by that.
            let (seen, seen_to) =
                match self.window.part(self.pen.ctm.apply(a.at), self.pen.ctm.apply(b.at)) {
                    Some((from, to)) => (from * length, to * length),
                    None => (length, length),
                };
            done += pattern.whole(seen - done);
            // Every dash and gap that ends within this side.
            while length - done > left {
                budget.spend(PIECE_WORK)?;
                let from = a.at + along * done;
                done += left;
                let to = a.at + along * done;
                if is_dash(index) {
                    self.pen.segment(from, to, budget)?;
                    self.cap(to, along, dash_end, budget)?;
                } else {
                    self.cap(to, along * -1.0, dash_end, budget)?;
                }
                (index, left) = pattern.after(index);
                if done > seen_to {
                    done += pattern.whole(length - done);
                }
            }
            if is_dash(index) {
                self.pen.segment(a.at + along * done, b.at, budget)?;
            }
            left -= length - done;
        }
        let Some(last) = before else { return Ok(()) };
        let (Some(first), Some(second), Some(end_at)) =
            (points.first(), points.get(1), points.last())
        else {
            return Ok(());
        };
        if !is_ring {
            // Also where a dash would begin just here (§18.6.6).
            let touches = left < self.shortest;
            return if is_dash(index) || touches {
                self.cap(end_at.at, last, end, budget)
            } else {
                Ok(())
            };
        }
        let along = direction(first, second);
        match (is_dash(index), begins_in_dash) {
            (true, true) => self.corner(first, last, along, budget),
            (true, false) => self.cap(first.at, last, dash_end, budget),
            (false, true) => self.cap(first.at, along * -1.0, dash_end, budget),
            (false, false) => Ok(()),
        }
    }

    /// What fills the corner at `v`, from one direction into another.
    fn corner(
        &mut self,
        v: &Vertex,
        from: Point,
        into: Point,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let join = if !v.is_inner {
            self.nib.join
        } else if from.dot(into) > SMOOTH {
            Join::Miter
        } else {
            Join::Round
        };
        if join != Join::Miter {
            return self.pen.join(v.at, from, into, join, budget);
        }
        let limit = if v.is_dull { 1.0 } else { self.pen.miter_limit };
        self.miter(v.at, from, into, limit, budget)
    }

    /// Both sides go on past the corner until they meet, or to `limit` half widths from it, where they are cut off at a
    /// right angle to the line between them (§18.6.7.3).
    fn miter(
        &mut self,
        v: Point,
        from: Point,
        into: Point,
        limit: f64,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let cos = from.dot(into).clamp(-1.0, 1.0);
        let turn = from.cross(into);
        if turn == 0.0 && cos > 0.0 {
            return Ok(());
        }
        let half = self.pen.half;
        // The outer side of the turn.
        let side = if turn > 0.0 { -half } else { half };
        let (a, b) = (v + from.perp() * side, v + into.perp() * side);
        // Of half the turn: the sides meet at half/cos from the corner, and the straight way across lies at half·cos.
        let (cos_half, sin_half) =
            (f64::midpoint(1.0, cos).sqrt(), f64::midpoint(1.0, -cos).sqrt());
        if cos_half * limit >= 1.0 {
            let tip = v + (a - v + (b - v)) * (1.0 / (1.0 + cos));
            return self.pen.polygon(&[v, a, tip, b], budget);
        }
        // (The turn is no small one here: the sine is far from nothing.)
        let on = half * (limit - cos_half) / sin_half;
        self.pen.polygon(&[v, a, a + from * on, b - into * on, b], budget)
    }

    fn cap(
        &mut self,
        at: Point,
        outward: Point,
        end: End,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let (across, out) = (outward.perp() * self.pen.half, outward * self.pen.half);
        match end {
            End::Flat => Ok(()),
            End::Round => {
                // Its points are worked out, and gone through again as edges.
                budget.spend_usize(self.pen.circle.len().saturating_mul(CIRCLE_WORK))?;
                self.pen.disc(at, budget)
            }
            End::Square => self
                .pen
                .polygon(&[at + across, at + across + out, at - across + out, at - across], budget),
            End::Triangle => self.pen.polygon(&[at + across, at + out, at - across], budget),
        }
    }
}

/// The straight parts of a line, one after another; of a ring, the one back to its start too.
fn sides(points: &[Vertex], is_ring: bool) -> impl Iterator<Item = (&Vertex, &Vertex)> {
    let back = points.last().zip(points.first()).filter(|_| is_ring);
    points.iter().zip(points.iter().skip(1)).chain(back)
}

fn direction(a: &Vertex, b: &Vertex) -> Point {
    (b.at - a.at).with_length(1.0).unwrap_or_default()
}
