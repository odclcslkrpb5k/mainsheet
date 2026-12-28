//! Strokes (ISO 32000-2 §8.5.3.2, §8.4.3): the path is flattened and dashed in user space,
//! where the pen is round, and every piece of the outline (one quadrilateral per segment, a
//! polygon per join and per cap) goes to the rasterizer as its own positively wound polygon.
//! The non-zero rule then paints their union, so no outline ever has to be untangled, and a
//! non-uniform transform turns the round pen into an ellipse as it should.

use crate::coverage::{PixelBox, Rasterizer};
use crate::flatten::{Polyline, Space, TOLERANCE, polylines};
use crate::geom::{Point, Transform};
use crate::path::Path;
use crate::{Budget, Exhausted};

/// Line cap style (`J`, §8.4.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Line join style (`j`, §8.4.3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// A dash pattern (`d`, §8.4.3.6): alternating on and off lengths, and where in the pattern
/// each subpath starts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dash {
    pub array: Vec<f64>,
    pub phase: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StrokeStyle {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub dash: Option<Dash>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self { width: 1.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: None }
    }
}

/// Inside a flattened curve, consecutive segments turn by small angles. Above this cosine
/// (a turn under about 26°) the join is a miter: at such angles a miter's tip lies within
/// 1/cos(13°) ≈ 1.03 half-widths of the vertex, indistinguishable from a round join and far
/// cheaper. Sharper turns (a cusp) get a round join, as a pen tracing the curve would make.
const SMOOTH_JOIN_COS: f64 = 0.9;

/// How far beyond the visible box a curve may lie and still be flattened, in pen radii: the
/// stroke reaches one radius from the path everywhere except at a miter, whose tip reaches up
/// to the miter limit (in radii). A square cap reaches √2 radii, hence at least 1.5.
const CULL_RADII_MIN: f64 = 1.5;
/// And in device pixels on top: the anti-aliased edge spills about a pixel; two is a margin.
const CULL_PIXELS: f64 = 2.0;

/// Budget per dash: about what cutting one out and allocating it costs in time.
pub(crate) const DASH_COST: u64 = 16;

/// Most points on one round cap or join.
const MAX_ROUND_POINTS: u32 = 1 << 9;

/// Where the pieces of a stroke go: closed polygons that wind this way or that, and together are its inside.
pub(crate) trait Pieces {
    fn piece(&mut self, points: &[Point], budget: &mut Budget) -> Result<(), Exhausted>;
}

impl Pieces for Rasterizer {
    fn piece(&mut self, points: &[Point], budget: &mut Budget) -> Result<(), Exhausted> {
        self.polygon(points, budget)
    }
}

pub(crate) struct Pen<'r, P> {
    pub(crate) pieces: &'r mut P,
    pub(crate) ctm: Transform,
    pub(crate) half: f64,
    /// Points on a full circle of the pen, as unit vectors.
    pub(crate) circle: Vec<Point>,
    pub(crate) miter_limit: f64,
}

impl<P: Pieces> Pen<'_, P> {
    pub(crate) fn polygon(
        &mut self,
        points: &[Point],
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let device: Vec<Point> = points.iter().map(|p| self.ctm.apply(*p)).collect();
        self.pieces.piece(&device, budget)
    }

    pub(crate) fn disc(&mut self, c: Point, budget: &mut Budget) -> Result<(), Exhausted> {
        let points: Vec<Point> = self.circle.iter().map(|u| c + *u * self.half).collect();
        budget.spend_usize(points.len())?;
        self.polygon(&points, budget)
    }

    pub(crate) fn segment(
        &mut self,
        a: Point,
        b: Point,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let Some(n) = (b - a).perp().with_length(self.half) else { return Ok(()) };
        self.polygon(&[a + n, b + n, b - n, a - n], budget)
    }

    /// The join at `v` from direction `d0` into direction `d1` (both of unit length).
    pub(crate) fn join(
        &mut self,
        v: Point,
        d0: Point,
        d1: Point,
        style: Join,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let cos = d0.dot(d1).clamp(-1.0, 1.0);
        let turn = d0.cross(d1);
        if turn == 0.0 && cos > 0.0 {
            return Ok(());
        }
        // The outer side of the turn: to the right of a left turn, to the left of a right turn.
        let side = if turn > 0.0 { -self.half } else { self.half };
        let (o0, o1) = (d0.perp() * side, d1.perp() * side);
        match style {
            Join::Round => self.disc(v, budget),
            Join::Bevel => self.polygon(&[v, v + o0, v + o1], budget),
            Join::Miter => {
                // Miter length over line width is 1/sin(θ/2), θ the angle between the segments;
                // with cos the cosine between the directions that is sqrt(2/(1+cos)).
                let one_plus = 1.0 + cos;
                if one_plus <= 1e-12 || 2.0 / one_plus > self.miter_limit * self.miter_limit {
                    self.polygon(&[v, v + o0, v + o1], budget)
                } else {
                    let tip = v + (o0 + o1) * (1.0 / one_plus);
                    self.polygon(&[v, v + o0, tip, v + o1], budget)
                }
            }
        }
    }

    fn cap(
        &mut self,
        p: Point,
        outward: Point,
        style: Cap,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        match style {
            Cap::Butt => Ok(()),
            Cap::Round => self.disc(p, budget),
            Cap::Square => {
                let n = outward.perp() * self.half;
                let d = outward * self.half;
                self.polygon(&[p + n, p + n + d, p - n + d, p - n], budget)
            }
        }
    }
}

/// How large the pen of a style is under a transform.
struct Size {
    /// Half its width, in user space.
    half: f64,
    /// The most the transform stretches a length.
    stretch: f64,
    miter_limit: f64,
}

impl Size {
    /// `None` when nothing can be drawn with it.
    fn of(style: &StrokeStyle, ctm: &Transform) -> Option<Self> {
        let (stretch, _) = ctm.singular_values();
        if !ctm.is_finite()
            || stretch.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
            || !style.width.is_finite()
        {
            return None;
        }
        // The thinnest line a device can show is one pixel wide (§8.4.3.2 says so for width 0);
        // thinner lines are drawn that wide. Where the axes differ in scale, by their mean, as `PDFium`.
        let expansion = f64::midpoint(ctm.a.hypot(ctm.b), ctm.c.hypot(ctm.d));
        let half = style.width.abs().max(1.0 / expansion) / 2.0;
        let limit = style.miter_limit;
        let miter_limit = if limit.is_finite() { limit.max(1.0) } else { 10.0 };
        Some(Self { half, stretch, miter_limit })
    }

    /// How far from the path the stroke can reach, in device pixels.
    fn margin(&self) -> f64 {
        self.half * self.stretch * self.miter_limit.max(CULL_RADII_MIN) + CULL_PIXELS
    }
}

/// How far from its path a stroke in `style` can reach, in device pixels.
pub(crate) fn margin(style: &StrokeStyle, ctm: &Transform) -> f64 {
    Size::of(style, ctm).map_or(0.0, |size| size.margin())
}

/// The outline pieces of `path` stroked with `style`, into `pieces`; of curves, only what reaches into the visible
/// box, and of points no more than so many.
pub(crate) fn stroke_edges<P: Pieces>(
    path: &Path,
    ctm: &Transform,
    style: &StrokeStyle,
    (visible, most_points): (PixelBox, usize),
    pieces: &mut P,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let Some(size) = Size::of(style, ctm) else { return Ok(()) };
    let margin = size.margin();
    let Size { half, stretch, miter_limit } = size;
    let device_radius = half * stretch;
    let space = Space {
        to_out: Transform::IDENTITY,
        out_to_device: *ctm,
        tolerance: TOLERANCE / stretch,
        visible,
        margin,
        most_points,
    };
    let lines = polylines(path, &space, budget)?;
    // A pattern repeating in less than a tenth of a pixel cannot be seen: it is drawn solid
    // rather than cut into dashes nobody could tell apart.
    let dash = style.dash.as_ref().and_then(Pattern::new).filter(|d| d.period * stretch >= 0.1);
    let mut pen =
        Pen { pieces, ctm: *ctm, half, circle: circle(device_radius, budget)?, miter_limit };
    for line in &lines {
        match &dash {
            // Each is drawn as it is cut: there can be millions, and nobody needs them all at once.
            Some(dash) => dash_line(line, dash, budget, &mut |piece, budget| {
                stroke_line(&mut pen, piece, style, budget)
            })?,
            None => stroke_line(&mut pen, line, style, budget)?,
        }
    }
    Ok(())
}

/// Vectors around a circle of radius about 1, enough of them that a circle of `radius` pixels
/// stays within the flattening tolerance. The vertices sit midway between the inscribed and
/// the circumscribed polygon, so the polygon's error falls on both sides of the true circle
/// instead of always inside it.
pub(crate) fn circle(radius: f64, budget: &mut Budget) -> Result<Vec<Point>, Exhausted> {
    let n = if radius > TOLERANCE {
        let step = (1.0 - TOLERANCE / radius).clamp(-1.0, 1.0).acos();
        crate::num::ceil_u32(std::f64::consts::PI / step).clamp(4, MAX_ROUND_POINTS)
    } else {
        4
    };
    budget.spend(u64::from(n))?;
    let k = std::f64::consts::TAU / f64::from(n);
    let scale = f64::midpoint(1.0, 1.0 / (k / 2.0).cos());
    Ok((0..n)
        .map(|i| {
            let a = f64::from(i) * k;
            Point::new(a.cos() * scale, a.sin() * scale)
        })
        .collect())
}

fn stroke_line<P: Pieces>(
    pen: &mut Pen<'_, P>,
    line: &Polyline,
    style: &StrokeStyle,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    // Repeated points carry no direction.
    let mut points: Vec<(Point, bool)> = Vec::with_capacity(line.points.len());
    for (p, inner) in line.points.iter().zip(line.inner.iter()) {
        budget.spend(1)?;
        if points.last().is_none_or(|(q, _)| q != p) {
            points.push((*p, *inner));
        }
    }
    if line.closed && points.len() > 1 && points.first().map(|f| f.0) == points.last().map(|l| l.0)
    {
        points.pop();
    }
    let Some(&(first, _)) = points.first() else { return Ok(()) };
    if points.len() == 1 {
        // A degenerate subpath: a round cap is a dot, a square cap a square along the user
        // space axes (or along the dash's segment); a butt cap is nothing.
        let along = line.direction.unwrap_or(Point::new(1.0, 0.0));
        let d = along.with_length(1.0).unwrap_or(Point::new(1.0, 0.0));
        return match style.cap {
            Cap::Butt => Ok(()),
            Cap::Round => pen.disc(first, budget),
            Cap::Square => {
                let n = d.perp() * pen.half;
                let h = d * pen.half;
                pen.polygon(&[first - h + n, first + h + n, first + h - n, first - h - n], budget)
            }
        };
    }
    let count = points.len();
    if let (true, [(a, _), (b, _)]) = (line.closed, points.as_slice()) {
        // There and back: the way back covers what the way there did, and drawn again it would only
        // darken the edges. Of the joins, which turn right round, round ones reach further.
        pen.segment(*a, *b, budget)?;
        if style.join == Join::Round {
            pen.disc(*a, budget)?;
            pen.disc(*b, budget)?;
        }
        return Ok(());
    }
    let segments = if line.closed { count } else { count.saturating_sub(1) };
    let at =
        |i: usize| points.get(i.checked_rem(count).unwrap_or(0)).copied().unwrap_or((first, false));
    let dir = |i: usize| (at(i.saturating_add(1)).0 - at(i).0).with_length(1.0).unwrap_or_default();
    for i in 0..segments {
        let (a, b) = (at(i).0, at(i.saturating_add(1)).0);
        pen.segment(a, b, budget)?;
        // The join at the end of this segment, if another follows.
        let joined = line.closed || i.saturating_add(1) < segments;
        if joined {
            let (v, inner) = at(i.saturating_add(1));
            let (d0, d1) = (dir(i), dir(i.saturating_add(1)));
            let join = if inner {
                if d0.dot(d1) > SMOOTH_JOIN_COS { Join::Miter } else { Join::Round }
            } else {
                style.join
            };
            pen.join(v, d0, d1, join, budget)?;
        }
    }
    if !line.closed {
        let last = at(count.saturating_sub(1)).0;
        let start_dir = dir(0);
        let end_dir = dir(count.saturating_sub(2));
        pen.cap(first, start_dir * -1.0, style.cap, budget)?;
        pen.cap(last, end_dir, style.cap, budget)?;
    }
    Ok(())
}

/// A dash pattern ready to walk: even length, every entry finite and non-negative, some entry
/// positive.
struct Pattern {
    lengths: Vec<f64>,
    phase: f64,
    /// The length of one repetition.
    period: f64,
}

impl Pattern {
    /// The pattern, or `None` for a solid line: an empty array, all zeros, or an entry that is
    /// negative or not finite (an error, which other readers also draw solid).
    fn new(dash: &Dash) -> Option<Self> {
        let ok = dash.array.iter().all(|v| v.is_finite() && *v >= 0.0);
        let total: f64 = dash.array.iter().sum();
        if !ok || total.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !total.is_finite()
        {
            return None;
        }
        let mut lengths = dash.array.clone();
        if lengths.len() % 2 == 1 {
            lengths.extend_from_slice(&dash.array);
        }
        let total = total * if dash.array.len() % 2 == 1 { 2.0 } else { 1.0 };
        let phase = if dash.phase.is_finite() { dash.phase.rem_euclid(total) } else { 0.0 };
        Some(Self { lengths, phase, period: total })
    }
}

/// Cuts a subpath into its dashes, each an open polyline, for `draw` (§8.4.3.6: the pattern restarts at each
/// subpath).
fn dash_line(
    line: &Polyline,
    pattern: &Pattern,
    budget: &mut Budget,
    draw: &mut impl FnMut(&Polyline, &mut Budget) -> Result<(), Exhausted>,
) -> Result<(), Exhausted> {
    let entries = pattern.lengths.len();
    // Where the phase puts the start: which entry, and how much of it is left.
    let mut index = 0usize;
    let mut left = pattern.lengths.first().copied().unwrap_or(0.0);
    let mut skip = pattern.phase;
    while skip > 0.0 {
        budget.spend(1)?;
        if skip < left {
            left -= skip;
            break;
        }
        skip -= left;
        index = index.saturating_add(1).checked_rem(entries).unwrap_or(0);
        left = pattern.lengths.get(index).copied().unwrap_or(0.0);
    }
    let mut points: Vec<(Point, bool)> =
        line.points.iter().copied().zip(line.inner.iter().copied()).collect();
    if line.closed
        && let Some(&(first, _)) = points.first()
    {
        points.push((first, false));
    }
    let mut piece = Polyline::default();
    let on = |i: usize| i.is_multiple_of(2);
    if on(index)
        && let Some(&(p, _)) = points.first()
    {
        piece.push(p, false);
    }
    for pair in points.windows(2) {
        let [(a, _), (b, b_inner)] = pair else { continue };
        let (a, b) = (*a, *b);
        let seg = b - a;
        let len = seg.length();
        let mut done = 0.0;
        loop {
            budget.spend(1)?;
            let rest = len - done;
            if left > rest {
                left -= rest;
                if on(index) {
                    piece.push(b, *b_inner);
                }
                break;
            }
            done += left;
            let t = if len > 0.0 { done / len } else { 0.0 };
            let p = a + seg * t;
            if on(index) {
                budget.spend(DASH_COST)?;
                piece.push(p, false);
                piece.direction = Some(seg);
                draw(&std::mem::take(&mut piece), budget)?;
            } else {
                piece.push(p, false);
            }
            index = index.saturating_add(1).checked_rem(entries).unwrap_or(0);
            left = pattern.lengths.get(index).copied().unwrap_or(0.0);
        }
    }
    // A dash that would start where the line ends is none.
    let ends = points.last().map(|p| p.0);
    let moved = points.iter().any(|p| Some(p.0) != ends);
    if on(index) && piece.points.iter().any(|p| !moved || Some(*p) != ends) {
        draw(&piece, budget)?;
    }
    Ok(())
}
