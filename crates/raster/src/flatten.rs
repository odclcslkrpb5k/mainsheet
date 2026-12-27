//! Curves to polylines. A cubic is cut into n equal steps of its parameter, with n from Wang's
//! formula for the tolerance; a curve whose control points lie wholly outside the visible box
//! becomes its chord, which changes nothing visible (for a fill, the region between curve and
//! chord lies outside the box; for a stroke, the margin covers the pen), so off-page curves
//! cost nothing however large they are.

use crate::coverage::{PixelBox, Rasterizer};
use crate::geom::{Point, Transform};
use crate::num::f;
use crate::path::{Path, Segment};
use crate::{Budget, Exhausted};

/// Largest distance, in device pixels, between a curve and its polyline.
pub(crate) const TOLERANCE: f64 = 0.05;

/// Most steps for one curve: beyond this the curve is huge on the page and coarser steps are
/// still far below a pixel's worth of error for any curve a person drew.
const MAX_STEPS: u32 = 1 << 12;

/// One subpath as a polyline.
#[derive(Debug, Default)]
pub(crate) struct Polyline {
    pub(crate) points: Vec<Point>,
    /// For each point, whether it lies inside a curve (a stroke joins there smoothly).
    pub(crate) inner: Vec<bool>,
    pub(crate) closed: bool,
    /// For a dash, the direction of the segment it lies on: a dash of zero length still has
    /// one, for its caps.
    pub(crate) direction: Option<Point>,
}

impl Polyline {
    pub(crate) fn push(&mut self, p: Point, inner: bool) {
        self.points.push(p);
        self.inner.push(inner);
    }
}

/// Where flattening happens and what it can skip.
pub(crate) struct Space {
    /// From the path's space to the space the polyline is made in.
    pub(crate) to_out: Transform,
    /// From the polyline's space to device pixels (for culling).
    pub(crate) out_to_device: Transform,
    /// Tolerance in the polyline's space.
    pub(crate) tolerance: f64,
    /// The visible box in device pixels, grown by a margin.
    pub(crate) visible: PixelBox,
    pub(crate) margin: f64,
    /// The most points that are kept of a path, for where its length is the document's to choose and its memory is not.
    pub(crate) most_points: usize,
}

impl Space {
    /// The points `segment` ends in, one after another, each with whether it lies inside a curve; `last` is where
    /// the subpath is so far, without which a curve is nothing.
    pub(crate) fn points(
        &self,
        segment: &Segment,
        last: Option<Point>,
        budget: &mut Budget,
        push: &mut impl FnMut(Point, bool, &mut Budget) -> Result<(), Exhausted>,
    ) -> Result<(), Exhausted> {
        match *segment {
            Segment::MoveTo(p) | Segment::LineTo(p) => push(self.to_out.apply(p), false, budget),
            Segment::CurveTo(c1, c2, p) => {
                let Some(p0) = last else { return Ok(()) };
                let [q1, q2, q3] = [c1, c2, p].map(|v| self.to_out.apply(v));
                cubic([p0, q1, q2, q3], self, budget, push)
            }
            Segment::Close => Ok(()),
        }
    }
}

/// The subpaths of `path` as polylines in `space`.
pub(crate) fn polylines(
    path: &Path,
    space: &Space,
    budget: &mut Budget,
) -> Result<Vec<Polyline>, Exhausted> {
    let mut out: Vec<Polyline> = Vec::new();
    if !path.is_finite() {
        return Ok(out);
    }
    let mut current = Polyline::default();
    let mut left = space.most_points;
    for segment in path.segments() {
        budget.spend(1)?;
        if matches!(segment, Segment::MoveTo(_)) && !current.points.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        let last = current.points.last().copied();
        space.points(segment, last, budget, &mut |p, inner, _| {
            left = left.checked_sub(1).ok_or(Exhausted)?;
            current.push(p, inner);
            Ok(())
        })?;
        if matches!(segment, Segment::Close) {
            current.closed = true;
            out.push(std::mem::take(&mut current));
        }
    }
    out.push(current);
    // A lone move draws nothing; a closed point (`m h`) or a zero-length line is a degenerate
    // subpath, which a round or square cap still marks (§8.5.3.2).
    out.retain(|line| line.points.len() > 1 || (line.closed && !line.points.is_empty()));
    Ok(out)
}

fn cubic(
    [p0, p1, p2, p3]: [Point; 4],
    space: &Space,
    budget: &mut Budget,
    push: &mut impl FnMut(Point, bool, &mut Budget) -> Result<(), Exhausted>,
) -> Result<(), Exhausted> {
    let device = [p0, p1, p2, p3].map(|p| space.out_to_device.apply(p));
    let (mut x0, mut y0, mut x1, mut y1) =
        (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in device {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let (vis, margin) = (space.visible, space.margin);
    let outside = x1 < f(vis.x0) - margin
        || x0 > f(vis.x1) + margin
        || y1 < f(vis.y0) - margin
        || y0 > f(vis.y1) + margin;
    if outside || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return push(p3, false, budget);
    }
    // Wang's formula: n = ceil(sqrt(3/4 · max second difference / tolerance)).
    let d1 = p0 - p1 * 2.0 + p2;
    let d2 = p1 - p2 * 2.0 + p3;
    let dd = d1.dot(d1).max(d2.dot(d2)).sqrt();
    let n = crate::num::ceil_u32((0.75 * dd / space.tolerance).sqrt()).clamp(1, MAX_STEPS);
    budget.spend(u64::from(n))?;
    let step = 1.0 / f64::from(n);
    for i in 1..n {
        let t = f64::from(i) * step;
        let mt = 1.0 - t;
        let p = p0 * (mt * mt * mt)
            + p1 * (3.0 * mt * mt * t)
            + p2 * (3.0 * mt * t * t)
            + p3 * (t * t * t);
        push(p, true, budget)?;
    }
    push(p3, false, budget)
}

/// The edges of `path`'s inside, every subpath closed, in device pixels.
pub(crate) fn fill_edges(
    path: &Path,
    ctm: &Transform,
    raster: &mut Rasterizer,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let space = Space {
        to_out: *ctm,
        out_to_device: Transform::IDENTITY,
        tolerance: TOLERANCE,
        visible: raster.visible(),
        margin: 1.0,
        most_points: usize::MAX,
    };
    if !path.is_finite() {
        return Ok(());
    }
    // Straight into the rasterizer: a letter has some forty edges, and a page thousands of letters. Where the
    // subpath begins, and where it is.
    let mut ends: Option<(Point, Point)> = None;
    let close =
        |ends: &mut Option<(Point, Point)>, raster: &mut Rasterizer, budget: &mut Budget| {
            ends.take().map_or(Ok(()), |(first, last)| raster.line(last, first, budget))
        };
    for segment in path.segments() {
        budget.spend(1)?;
        if matches!(segment, Segment::MoveTo(_) | Segment::Close) {
            close(&mut ends, raster, budget)?;
        }
        let last = ends.map(|(_, last)| last);
        space.points(segment, last, budget, &mut |p, _, budget| {
            let first = if let Some((first, last)) = ends {
                raster.line(last, p, budget)?;
                first
            } else {
                p
            };
            ends = Some((first, p));
            Ok(())
        })?;
    }
    close(&mut ends, raster, budget)
}
