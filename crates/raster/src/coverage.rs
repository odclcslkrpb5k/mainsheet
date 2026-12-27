//! Anti-aliased coverage by exact area: each edge adds, to every pixel cell it crosses, the
//! signed area to its right and its signed height; sweeping a row left to right then gives
//! every pixel's winding number with fractional edges (the method of `FreeType`'s and AGG's
//! scanline rasterizers, written here in `f64` geometry with `f32` cells).
//!
//! Edges are clipped to the visible box before they become cells: what lies above or below is
//! dropped, what lies to the left becomes a vertical edge on the box's left side (it still
//! counts for the winding of everything to its right), what lies to the right is dropped. No
//! coordinate outside the box ever reaches an integer conversion.

use crate::geom::Point;
use crate::num::{f, floor_i32, narrow, u32_to_i32, unit_to_u8};
use crate::{Budget, Exhausted, FillRule};

/// Coordinates beyond this many device pixels drop the segment: far past any page, and small
/// enough that no difference or product of two of them overflows.
const FAR: f64 = 1e150;

/// Budget per cell: about what making, sorting and sweeping one costs in time.
const CELL_COST: u64 = 4;
/// Budget per polygon added, besides its edges: the allocation and the orientation pass.
const POLYGON_COST: u64 = 8;
/// Cells and spans there is room for from the first: more than nearly every letter has, 4 KB of each.
const FIRST_ROOM: usize = 256;
/// Most cells one path may make: 16 bytes each, held until the path is painted.
const MAX_CELLS: usize = 1 << 23;

/// A rectangle of whole pixels, `x0..x1` × `y0..y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelBox {
    pub(crate) x0: i32,
    pub(crate) y0: i32,
    pub(crate) x1: i32,
    pub(crate) y1: i32,
}

impl PixelBox {
    pub(crate) fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub(crate) fn intersect(&self, o: &Self) -> Self {
        Self {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cell {
    y: i32,
    x: i32,
    /// Signed area of this cell to the right of the edges through it.
    area: f32,
    /// Signed height of the edges through it: added to the winding of every cell to its right.
    cover: f32,
}

/// A run of pixels on one row with the same coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) y: i32,
    pub(crate) x: i32,
    pub(crate) len: i32,
    pub(crate) alpha: u8,
}

/// Spans in row order, left to right within a row, with the box they lie in.
#[derive(Debug, Default)]
pub(crate) struct Spans {
    pub(crate) spans: Vec<Span>,
}

#[derive(Debug)]
pub(crate) struct Rasterizer {
    visible: PixelBox,
    cells: Vec<Cell>,
}

impl Spans {
    /// Every pixel of `area`, completely covered.
    pub(crate) fn covering(area: &PixelBox) -> Self {
        let (x, len) = (area.x0, area.x1.saturating_sub(area.x0));
        if area.is_empty() {
            return Self::default();
        }
        Self { spans: (area.y0..area.y1).map(|y| Span { y, x, len, alpha: u8::MAX }).collect() }
    }
}

impl Rasterizer {
    /// A rasterizer for a `width` × `height` device, seen through `clip` (if any).
    pub(crate) fn new(width: u32, height: u32, clip: Option<PixelBox>) -> Self {
        let device = PixelBox { x0: 0, y0: 0, x1: u32_to_i32(width), y1: u32_to_i32(height) };
        let visible = clip.map_or(device, |c| c.intersect(&device));
        Self { visible, cells: Vec::new() }
    }

    pub(crate) fn visible(&self) -> PixelBox {
        self.visible
    }

    /// Adds the edge from `p0` to `p1`.
    pub(crate) fn line(
        &mut self,
        p0: Point,
        p1: Point,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.edge(p0, p1, 1.0, budget)
    }

    /// Adds a closed polygon oriented so that its inside winds positively, whatever the order
    /// of its points: pieces added this way overlap as a union under the non-zero rule.
    pub(crate) fn polygon(
        &mut self,
        points: &[Point],
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return Ok(()) };
        budget.spend(POLYGON_COST)?;
        let mut twice_area = last.cross(first);
        for pair in points.windows(2) {
            if let [a, b] = pair {
                twice_area += a.cross(*b);
            }
        }
        let sign = if twice_area < 0.0 { -1.0 } else { 1.0 };
        for pair in points.windows(2) {
            if let [a, b] = pair {
                self.edge(*a, *b, sign, budget)?;
            }
        }
        self.edge(last, first, sign, budget)
    }

    fn edge(
        &mut self,
        p0: Point,
        p1: Point,
        sign: f64,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let near = |p: Point| p.is_finite() && p.x.abs() <= FAR && p.y.abs() <= FAR;
        if !near(p0) || !near(p1) || p0.y.total_cmp(&p1.y).is_eq() || self.visible.is_empty() {
            return Ok(());
        }
        // Top to bottom, with the direction kept in the sign.
        let (top, bottom, dir) = if p0.y < p1.y { (p0, p1, sign) } else { (p1, p0, -sign) };
        let (vy0, vy1) = (f(self.visible.y0), f(self.visible.y1));
        if bottom.y <= vy0 || top.y >= vy1 {
            return Ok(());
        }
        let (vx0, vx1) = (f(self.visible.x0), f(self.visible.x1));
        // Wholly inside, as nearly every edge is: what follows would come to the same points.
        let inside = |x: f64| x >= vx0 && x < vx1;
        if top.y >= vy0 && bottom.y <= vy1 && inside(top.x) && inside(bottom.x) {
            return self.walk(top, bottom, dir, budget);
        }
        let x_at = |y: f64| lerp(top.x, bottom.x, (y - top.y) / (bottom.y - top.y));
        let a = if top.y < vy0 { Point::new(x_at(vy0), vy0) } else { top };
        let b = if bottom.y > vy1 { Point::new(x_at(vy1), vy1) } else { bottom };
        // Split where the edge crosses the box's sides, and place each piece.
        let mut cuts = [0.0, 1.0, 1.0, 1.0];
        let mut n = 1;
        for side in [vx0, vx1] {
            let t = (side - a.x) / (b.x - a.x);
            if t > 0.0
                && t < 1.0
                && let Some(slot) = cuts.get_mut(n)
            {
                *slot = t;
                n = n.saturating_add(1);
            }
        }
        // At most two cuts: one swap puts them in order.
        if let [_, a, b, ..] = &mut cuts
            && n == 3
            && *a > *b
        {
            std::mem::swap(a, b);
        }
        if let Some(end) = cuts.get_mut(n) {
            *end = 1.0;
        }
        let at = |t: f64| Point::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t));
        for pair in cuts.get(..=n).unwrap_or_default().windows(2) {
            let [t0, t1] = pair else { continue };
            let (q0, q1) = (at(*t0), at(*t1));
            let mid = f64::midpoint(q0.x, q1.x);
            if mid >= vx1 {
                continue;
            }
            if mid <= vx0 {
                self.walk(Point::new(vx0, q0.y), Point::new(vx0, q1.y), dir, budget)?;
            } else {
                // max then min, not clamp: clamp panics if its bounds cross.
                let clamp = |p: Point| Point::new(p.x.max(vx0).min(vx1), p.y);
                self.walk(clamp(q0), clamp(q1), dir, budget)?;
            }
        }
        Ok(())
    }

    /// Cells for a piece inside the box, from `a` down to `b`.
    fn walk(&mut self, a: Point, b: Point, dir: f64, budget: &mut Budget) -> Result<(), Exhausted> {
        if b.y <= a.y {
            return Ok(());
        }
        let x_at = |y: f64| lerp(a.x, b.x, (y - a.y) / (b.y - a.y));
        let (mut x, mut y) = (a.x, a.y);
        let mut row = floor_i32(a.y);
        while y < b.y {
            budget.spend(1)?;
            let next = b.y.min(f(row) + 1.0);
            // The end itself needs no reckoning, and most edges of a letter end in the row they begin in.
            let x_next = if next < b.y { x_at(next) } else { b.x };
            self.row_piece(row, x, x_next, (next - y) * dir, budget)?;
            (x, y) = (x_next, next);
            row = row.saturating_add(1);
        }
        Ok(())
    }

    /// The cells one row's piece of an edge crosses, from `xa` to `xb`, of signed height `dy`.
    fn row_piece(
        &mut self,
        row: i32,
        xa: f64,
        xb: f64,
        dy: f64,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        if dy == 0.0 {
            return Ok(());
        }
        let (lo, hi) = if xa <= xb { (xa, xb) } else { (xb, xa) };
        let first = floor_i32(lo);
        let last = floor_i32(hi);
        if first == last || hi.total_cmp(&lo).is_eq() {
            budget.spend(CELL_COST)?;
            return self.add(row, first, dy, f64::midpoint(lo, hi) - f(first));
        }
        let width = hi - lo;
        let mut column = first;
        while column <= last {
            budget.spend(CELL_COST)?;
            let c = f(column);
            let (s0, s1) = (lo.max(c), hi.min(c + 1.0));
            if s1 > s0 {
                self.add(row, column, dy * (s1 - s0) / width, f64::midpoint(s0, s1) - c)?;
            }
            column = column.saturating_add(1);
        }
        Ok(())
    }

    fn add(&mut self, y: i32, x: i32, dy: f64, mid: f64) -> Result<(), Exhausted> {
        if x >= self.visible.x1 {
            return Ok(());
        }
        // An edge left of the box covers its first pixel whole, wherever it lay: one on the border
        // can come out a rounding error short of it, in the pixel before.
        let (x, mid) = if x < self.visible.x0 { (self.visible.x0, 0.0) } else { (x, mid) };
        let area = narrow(dy * (1.0 - mid.clamp(0.0, 1.0)));
        let cover = narrow(dy);
        if let Some(last) = self.cells.last_mut()
            && last.x == x
            && last.y == y
        {
            last.area += area;
            last.cover += cover;
            return Ok(());
        }
        if self.cells.len() >= MAX_CELLS {
            return Err(Exhausted);
        }
        if self.cells.capacity() == 0 {
            self.cells.reserve(FIRST_ROOM);
        }
        self.cells.push(Cell { y, x, area, cover });
        Ok(())
    }

    /// The coverage of every pixel under `rule`, as spans.
    pub(crate) fn sweep(mut self, rule: FillRule, budget: &mut Budget) -> Result<Spans, Exhausted> {
        budget.spend_usize(self.cells.len())?;
        // By row, then column: as one number, which compares faster than two.
        self.cells.sort_unstable_by_key(|c| (i64::from(c.y) << 32) | i64::from(c.x));
        let coverage = |w: f32| -> u8 {
            let w = w.abs();
            let c = match rule {
                FillRule::NonZero => w.min(1.0),
                FillRule::EvenOdd => {
                    let t = w % 2.0;
                    if t > 1.0 { 2.0 - t } else { t }
                }
            };
            unit_to_u8(c)
        };
        let mut out = Spans::default();
        let x_end = self.visible.x1;
        let mut i = 0usize;
        while let Some(first) = self.cells.get(i) {
            let y = first.y;
            let mut acc = 0.0f32;
            while let Some(cell) = self.cells.get(i)
                && cell.y == y
            {
                // Merge every cell at this position (the sort put them together).
                let x = cell.x;
                let (mut area, mut cover) = (0.0f32, 0.0f32);
                while let Some(c) = self.cells.get(i)
                    && c.y == y
                    && c.x == x
                {
                    area += c.area;
                    cover += c.cover;
                    i = i.saturating_add(1);
                }
                let alpha = coverage(acc + area);
                if alpha > 0 {
                    out.push(Span { y, x, len: 1, alpha });
                }
                acc += cover;
                let next = self.cells.get(i).filter(|c| c.y == y).map_or(x_end, |c| c.x);
                let gap = next.saturating_sub(x).saturating_sub(1);
                let alpha = coverage(acc);
                if gap > 0 && alpha > 0 {
                    out.push(Span { y, x: x.saturating_add(1), len: gap, alpha });
                }
            }
            budget.spend(1)?;
        }
        Ok(out)
    }
}

impl Spans {
    /// Adds a span, merged into the previous one when it continues it with the same coverage.
    fn push(&mut self, s: Span) {
        if let Some(last) = self.spans.last_mut()
            && last.y == s.y
            && last.alpha == s.alpha
            && last.x.saturating_add(last.len) == s.x
        {
            last.len = last.len.saturating_add(s.len);
            return;
        }
        if self.spans.capacity() == 0 {
            self.spans.reserve(FIRST_ROOM);
        }
        self.spans.push(s);
    }
}

/// `a` + t·(b − a), written so that no intermediate overflows for finite inputs.
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a * (1.0 - t) + b * t
}
