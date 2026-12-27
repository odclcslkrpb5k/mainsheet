//! Paths made from paths, for a language whose programs ask for them back (PostScript's `flattenpath`, `strokepath` and
//! `clippath`). `grain` is how large a pixel would be, in the units of the path, for which the result has to look
//! right.

use std::collections::BTreeMap;

use crate::coverage::PixelBox;
use crate::flatten::{Space, TOLERANCE};
use crate::geom::{Point, Transform};
use crate::path::{Path, Segment};
use crate::stroke::{Pieces, StrokeStyle, stroke_edges};
use crate::{Budget, Exhausted, FillRule};

/// Nothing is left out for lying out of sight: programs ask how large a path is. (Half of what the type holds, so that a
/// margin still fits.)
const EVERYWHERE: PixelBox =
    PixelBox { x0: i32::MIN / 2, y0: i32::MIN / 2, x1: i32::MAX / 2, y1: i32::MAX / 2 };

/// The most points of a result, and of the lines it is made from: 64 bytes each at most. A path that comes to this has
/// failed with work to spare, which tells the caller that it was not the work.
const MOST_POINTS: usize = 1 << 19;

/// Budget for a point put into a path.
const POINT_COST: u64 = 4;

/// Whether one more than `length` is still allowed.
fn room(length: usize) -> Result<(), Exhausted> {
    if length < MOST_POINTS { Ok(()) } else { Err(Exhausted) }
}

fn scaled(by: f64) -> Transform {
    Transform::new(by, 0.0, 0.0, by, 0.0, 0.0)
}

/// `path` with every curve as lines.
///
/// # Errors
/// [`Exhausted`] when the budget runs out, or the result is too long: then some of the budget is left.
pub fn flattened(path: &Path, grain: f64, budget: &mut Budget) -> Result<Path, Exhausted> {
    let space = Space {
        to_out: Transform::IDENTITY,
        out_to_device: scaled(1.0 / grain),
        tolerance: TOLERANCE * grain,
        visible: EVERYWHERE,
        margin: 0.0,
        most_points: MOST_POINTS,
    };
    let mut out = Path::new();
    for segment in path.segments() {
        budget.spend(POINT_COST)?;
        match segment {
            Segment::MoveTo(p) => out.move_to(*p),
            Segment::LineTo(p) => out.line_to(*p),
            Segment::CurveTo(..) => {
                let last = out.current();
                space.points(segment, last, budget, &mut |p, _, budget| {
                    budget.spend(POINT_COST)?;
                    room(out.len())?;
                    out.line_to(p);
                    Ok(())
                })?;
            }
            Segment::Close => out.close(),
        }
    }
    Ok(out)
}

/// The pieces of a stroke, as outlines of a path.
struct Outlines {
    path: Path,
    grain: f64,
}

impl Pieces for Outlines {
    fn piece(&mut self, points: &[Point], budget: &mut Budget) -> Result<(), Exhausted> {
        budget.spend(POINT_COST)?;
        budget.spend_usize(points.len().saturating_mul(8))?;
        room(self.path.len().saturating_add(points.len()))?;
        let Some(&last) = points.last() else { return Ok(()) };
        let mut twice_area = 0.0;
        let mut before = last;
        for p in points {
            twice_area += before.cross(*p);
            before = *p;
        }
        // One without an area shows nothing, and one that reaches nowhere is not drawn either.
        if !twice_area.is_normal() {
            return Ok(());
        }
        let (path, grain) = (&mut self.path, self.grain);
        let mut add = |n: usize, p: &Point| {
            if n == 0 { path.move_to(*p * grain) } else { path.line_to(*p * grain) }
        };
        // All wind the same way, so that together they are their union.
        if twice_area > 0.0 {
            points.iter().enumerate().for_each(|(n, p)| add(n, p));
        } else {
            points.iter().rev().enumerate().for_each(|(n, p)| add(n, p));
        }
        self.path.close();
        Ok(())
    }
}

/// What a stroke of `path` covers, in device units: the inside of the path returned, by the non-zero rule. `path` and
/// `style` are in user space, which `ctm` turns into device units. A line thinner than `grain` is that wide.
///
/// # Errors
/// [`Exhausted`] when the budget runs out, or the result is too long: then some of the budget is left.
pub fn stroked(
    path: &Path,
    ctm: &Transform,
    style: &StrokeStyle,
    grain: f64,
    budget: &mut Budget,
) -> Result<Path, Exhausted> {
    let mut outlines = Outlines { path: Path::new(), grain };
    let ctm = ctm.then(&scaled(1.0 / grain));
    stroke_edges(path, &ctm, style, (EVERYWHERE, MOST_POINTS), &mut outlines, budget)?;
    Ok(outlines.path)
}

/// A line that goes up from `low` to `high`, in the path of its number.
#[derive(Debug, Clone, Copy)]
struct Edge {
    low: Point,
    high: Point,
    winding: i32,
    of: usize,
}

impl Edge {
    fn at(&self, y: f64) -> f64 {
        let part = (y - self.low.y) / (self.high.y - self.low.y);
        self.low.x + (self.high.x - self.low.x) * part
    }

    /// Where it crosses `other`, strictly within both.
    fn crosses(&self, other: &Self) -> Option<f64> {
        let (from, to) = (self.low.y.max(other.low.y), self.high.y.min(other.high.y));
        if from >= to {
            return None;
        }
        let (before, after) = (self.at(from) - other.at(from), self.at(to) - other.at(to));
        let is_crossed = (before < 0.0 && after > 0.0) || (before > 0.0 && after < 0.0);
        is_crossed.then(|| from + (to - from) * (before / (before - after)))
    }
}

/// The edges of the inside of `path`, every subpath closed; level ones say nothing.
fn edges(
    path: &Path,
    of: usize,
    grain: f64,
    budget: &mut Budget,
    out: &mut Vec<Edge>,
) -> Result<(), Exhausted> {
    if !path.is_finite() {
        return Ok(());
    }
    let mut ends: Option<(Point, Point)> = None;
    let mut add = |a: Point, b: Point| match a.y.partial_cmp(&b.y) {
        Some(std::cmp::Ordering::Less) => out.push(Edge { low: a, high: b, winding: 1, of }),
        Some(std::cmp::Ordering::Greater) => out.push(Edge { low: b, high: a, winding: -1, of }),
        _ => {}
    };
    for segment in flattened(path, grain, budget)?.segments() {
        match *segment {
            Segment::MoveTo(p) => {
                if let Some((first, last)) = ends.replace((p, p)) {
                    add(last, first);
                }
            }
            // The curves are lines by now.
            Segment::LineTo(p) | Segment::CurveTo(_, _, p) => {
                let (first, last) = ends.unwrap_or((p, p));
                add(last, p);
                ends = Some((first, p));
            }
            Segment::Close => {
                if let Some((first, last)) = ends.take() {
                    add(last, first);
                }
            }
        }
    }
    if let Some((first, last)) = ends {
        add(last, first);
    }
    Ok(())
}

fn is_inside(winding: i32, rule: FillRule) -> bool {
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// Whether `point` lies inside of `path`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out, or the result is too long: then some of the budget is left.
pub fn contains(
    path: &Path,
    rule: FillRule,
    point: Point,
    grain: f64,
    budget: &mut Budget,
) -> Result<bool, Exhausted> {
    let mut all = Vec::new();
    edges(path, 0, grain, budget, &mut all)?;
    let winding = all
        .iter()
        .filter(|e| e.low.y <= point.y && point.y < e.high.y && e.at(point.y) <= point.x)
        .fold(0i32, |sum, e| sum.saturating_add(e.winding));
    Ok(is_inside(winding, rule))
}

/// The most crossings that are looked for. Where there are more, the slabs between them are too thin for it to be seen
/// that two lines change places in one: half a million on a page of 13,200 dots. It bounds the memory, 8 bytes each.
const MOST_CROSSINGS: usize = 1 << 19;

/// What lies inside of all the paths: the inside of the path returned, by either rule. It is cut into slabs from one
/// corner or crossing to the next, in which no two lines change places.
///
/// # Errors
/// [`Exhausted`] when the budget runs out, or the result is too long: then some of the budget is left.
pub fn intersection(
    paths: &[(&Path, FillRule)],
    grain: f64,
    budget: &mut Budget,
) -> Result<Path, Exhausted> {
    let mut all = Vec::new();
    for (of, (path, _)) in paths.iter().enumerate() {
        edges(path, of, grain, budget, &mut all)?;
        room(all.len())?;
    }
    all.sort_by(|a, b| a.low.y.total_cmp(&b.low.y));
    let mut levels: Vec<f64> = all.iter().flat_map(|e| [e.low.y, e.high.y]).collect();
    let most = levels.len().saturating_add(MOST_CROSSINGS);
    for (n, edge) in all.iter().enumerate() {
        // Those that begin below its end: they are in the order of their beginnings.
        let later = all.iter().skip(n.saturating_add(1)).take_while(|e| e.low.y < edge.high.y);
        for other in later {
            budget.spend(POINT_COST)?;
            levels.extend(edge.crosses(other));
        }
        if levels.len() >= most {
            break;
        }
    }
    levels.sort_by(f64::total_cmp);
    levels.dedup();
    let mut sweep = Sweep { all: &all, paths, open: BTreeMap::new(), out: Path::new() };
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0usize;
    for pair in levels.windows(2) {
        let [low, high] = *pair else { continue };
        while all.get(next).is_some_and(|e| e.low.y <= low) {
            active.push(next);
            next = next.saturating_add(1);
        }
        active.retain(|n| all.get(*n).is_some_and(|e| e.high.y >= high));
        budget.spend_usize(active.len().saturating_mul(8).saturating_add(paths.len()))?;
        room(sweep.out.len())?;
        sweep.slab(&active, low, high);
    }
    let end = levels.last().copied().unwrap_or(0.0);
    sweep.finish(&BTreeMap::new(), end);
    Ok(sweep.out)
}

/// Goes up through the slabs.
struct Sweep<'a> {
    all: &'a [Edge],
    paths: &'a [(&'a Path, FillRule)],
    /// What lies inside between two edges, and since when: it goes on as long as the same two bound it.
    open: BTreeMap<(usize, usize), f64>,
    out: Path,
}

impl Sweep<'_> {
    fn slab(&mut self, active: &[usize], low: f64, high: f64) {
        let middle = f64::midpoint(low, high);
        let mut row: Vec<(f64, usize)> =
            active.iter().filter_map(|n| Some((self.all.get(*n)?.at(middle), *n))).collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut windings = vec![0i32; self.paths.len()];
        let mut left: Option<usize> = None;
        let mut now = BTreeMap::new();
        for (_, n) in row {
            let Some(edge) = self.all.get(n) else { continue };
            if let Some(winding) = windings.get_mut(edge.of) {
                *winding = winding.saturating_add(edge.winding);
            }
            let inside = windings.iter().zip(self.paths).all(|(w, (_, rule))| is_inside(*w, *rule));
            match (left, inside) {
                (None, true) => left = Some(n),
                (Some(from), false) => {
                    now.insert((from, n), self.open.get(&(from, n)).copied().unwrap_or(low));
                    left = None;
                }
                _ => {}
            }
        }
        self.finish(&now, low);
        self.open = now;
    }

    /// Writes what does not go on in `now`, and ends at `level`.
    fn finish(&mut self, now: &BTreeMap<(usize, usize), f64>, level: f64) {
        for ((left, right), since) in &self.open {
            if now.contains_key(&(*left, *right)) {
                continue;
            }
            if let (Some(left), Some(right)) = (self.all.get(*left), self.all.get(*right)) {
                self.out.move_to(Point::new(left.at(*since), *since));
                self.out.line_to(Point::new(right.at(*since), *since));
                self.out.line_to(Point::new(right.at(level), level));
                self.out.line_to(Point::new(left.at(level), level));
                self.out.close();
            }
        }
    }
}
