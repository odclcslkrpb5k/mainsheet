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
    for segment in path.segments() {
        budget.spend(1)?;
        match *segment {
            Segment::MoveTo(p) => {
                if !current.points.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
                current.push(space.to_out.apply(p), false);
            }
            Segment::LineTo(p) => current.push(space.to_out.apply(p), false),
            Segment::CurveTo(c1, c2, p) => {
                let Some(&p0) = current.points.last() else { continue };
                let [q1, q2, q3] = [c1, c2, p].map(|v| space.to_out.apply(v));
                cubic(&mut current, [p0, q1, q2, q3], space, budget)?;
            }
            Segment::Close => {
                current.closed = true;
                out.push(std::mem::take(&mut current));
            }
        }
    }
    out.push(current);
    // A lone move draws nothing; a closed point (`m h`) or a zero-length line is a degenerate
    // subpath, which a round or square cap still marks (§8.5.3.2).
    out.retain(|line| line.points.len() > 1 || (line.closed && !line.points.is_empty()));
    Ok(out)
}

fn cubic(
    line: &mut Polyline,
    [p0, p1, p2, p3]: [Point; 4],
    space: &Space,
    budget: &mut Budget,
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
        line.push(p3, false);
        return Ok(());
    }
    // Wang's formula: n = ceil(sqrt(3/4 · max second difference / tolerance)).
    let d1 = p0 - p1 * 2.0 + p2;
    let d2 = p1 - p2 * 2.0 + p3;
    let dd = d1.length().max(d2.length());
    let n = crate::num::round_u32((0.75 * dd / space.tolerance).sqrt().ceil()).clamp(1, MAX_STEPS);
    budget.spend(u64::from(n))?;
    let step = 1.0 / f64::from(n);
    for i in 1..n {
        let t = f64::from(i) * step;
        let mt = 1.0 - t;
        let p = p0 * (mt * mt * mt)
            + p1 * (3.0 * mt * mt * t)
            + p2 * (3.0 * mt * t * t)
            + p3 * (t * t * t);
        line.push(p, true);
    }
    line.push(p3, false);
    Ok(())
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
    };
    for line in polylines(path, &space, budget)? {
        for pair in line.points.windows(2) {
            if let [a, b] = pair {
                raster.line(*a, *b, budget)?;
            }
        }
        if let (Some(&first), Some(&last)) = (line.points.first(), line.points.last()) {
            raster.line(last, first, budget)?;
        }
    }
    Ok(())
}
