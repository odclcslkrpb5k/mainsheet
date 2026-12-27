//! Painting a colour that changes from pixel to pixel (shadings, ISO 32000-2 §8.7.4): through a
//! clip, inside a path or along its stroke ([`paint_shaded`]), and the triangles and patches of
//! mesh shadings, drawn into a tile of what can show ([`Mesh`]) and painted from it.
#![expect(
    clippy::many_single_char_names,
    reason = "the geometry's own names: x y, red green blue, a triangle's a b c, a patch's u v"
)]

use crate::canvas::{Clip, Pixmap, Rgb, Texel};
use crate::coverage::{PixelBox, Spans};
use crate::geom::{Point, Transform};
use crate::num::{f, floor_i32, narrow};
use crate::path::{Path, Segment};
use crate::stroke::StrokeStyle;
use crate::{Budget, Exhausted, FillRule, Ink, flatten, stroke};

/// Budget to set up a triangle: its corners' box and edges.
const TRIANGLE_COST: u64 = 8;
/// Budget per pixel row a triangle crosses: three edges intersected.
const ROW_COST: u64 = 8;
/// Budget per pixel of a triangle: its colour interpolated, converted and stored.
const MESH_PIXEL_COST: u64 = 2;
/// Budget per point of a patch's grid: a bicubic surface point and its colour.
const PATCH_POINT_COST: u64 = 16;
/// Device pixels between a patch's grid lines, along its longest control polygon: short enough
/// that a cell's flat triangles stay well within a pixel of the curved surface.
const PATCH_STEP: f64 = 4.0;
/// The most cells a patch is cut into along each side.
const MAX_PATCH_CELLS: u32 = 128;

/// Where a shaded colour is painted.
#[derive(Debug, Clone, Copy)]
pub enum Inside<'p> {
    /// Everywhere the clip shows (the `sh` operator).
    Clip,
    /// Inside a path.
    Fill { path: &'p Path, ctm: &'p Transform, rule: FillRule },
    /// Along a path's stroke.
    Stroke { path: &'p Path, ctm: &'p Transform, style: &'p StrokeStyle },
}

fn visible(pixmap: &Pixmap, clip: &Clip) -> PixelBox {
    let device = pixmap.area();
    clip.bounds().map_or(device, |c| c.intersect(&device))
}

impl Inside<'_> {
    pub(crate) fn spans(
        &self,
        pixmap: &Pixmap,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<Spans, Exhausted> {
        let mut raster = pixmap.rasterizer(clip);
        match self {
            Self::Clip => Ok(Spans::covering(&visible(pixmap, clip))),
            // A pattern or shading is painted through its shape as through a clip.
            Self::Fill { path, ctm, .. } if let Some(area) = crate::device_rect(path, ctm) => {
                Ok(Spans::covering(&visible(pixmap, clip).intersect(&area)))
            }
            Self::Fill { path, ctm, rule } => {
                flatten::fill_edges(path, ctm, &mut raster, budget)?;
                raster.sweep(*rule, budget)
            }
            Self::Stroke { path, ctm, style } => {
                stroke::stroke_edges(
                    path,
                    ctm,
                    style,
                    (raster.visible(), usize::MAX),
                    &mut raster,
                    budget,
                )?;
                raster.sweep(FillRule::NonZero, budget)
            }
        }
    }

    /// The pixels that could be painted: what the clip shows and, for a path, the box of its
    /// points (a curve lies within its control points' box), as far around as a stroke reaches.
    pub(crate) fn bounds(
        &self,
        pixmap: &Pixmap,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<PixelBox, Exhausted> {
        let all = visible(pixmap, clip);
        let (path, ctm, margin) = match self {
            Self::Clip => return Ok(all),
            Self::Fill { path, ctm, .. } => (path, ctm, 0.0),
            Self::Stroke { path, ctm, style } => (path, ctm, stroke::margin(style, ctm)),
        };
        budget.spend_usize(path.len())?;
        if let (Self::Fill { .. }, Some(area)) = (self, crate::device_rect(path, ctm)) {
            return Ok(all.intersect(&area));
        }
        let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
        let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut add = |p: &Point| {
            let p = ctm.apply(*p);
            (x0, y0) = (x0.min(p.x), y0.min(p.y));
            (x1, y1) = (x1.max(p.x), y1.max(p.y));
        };
        for segment in path.segments() {
            match segment {
                Segment::MoveTo(p) | Segment::LineTo(p) => add(p),
                Segment::CurveTo(a, b, c) => [a, b, c].into_iter().for_each(&mut add),
                Segment::Close => {}
            }
        }
        let shape = PixelBox {
            x0: floor_i32(x0 - margin),
            y0: floor_i32(y0 - margin),
            x1: floor_i32(x1 + margin).saturating_add(1),
            y1: floor_i32(y1 + margin).saturating_add(1),
        };
        Ok(all.intersect(&shape))
    }
}

/// Paints `inside`, seen through `clip` in `ink`, with the colour `sample` gives each
/// device pixel (`None` paints nothing there). Each pixel costs `cost` units, for the sample,
/// on top of its painting.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn paint_shaded(
    pixmap: &mut Pixmap,
    inside: &Inside<'_>,
    ink: Ink,
    clip: &Clip,
    cost: u64,
    budget: &mut Budget,
    mut sample: impl FnMut(i32, i32) -> Option<Rgb>,
) -> Result<(), Exhausted> {
    let spans = inside.spans(pixmap, clip, budget)?;
    pixmap.paint_image(&spans, ink, clip, cost, budget, |x, y| match sample(x, y) {
        Some(colour) => Texel::solid(colour.0, u8::MAX),
        None => Texel::default(),
    })
}

/// A corner of a mesh triangle: where it is, in device pixels, and the values interpolated
/// across the mesh (a colour, or a function's input in the first).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub at: Point,
    pub value: [f32; 3],
}

/// A tile of the pixels a mesh shading could paint. Later triangles cover earlier ones.
#[derive(Debug)]
pub struct Mesh {
    area: PixelBox,
    width: usize,
    /// Four bytes a pixel: red, green, blue, and 255 where the mesh painted.
    data: Vec<u8>,
}

impl Mesh {
    /// An empty tile for painting `inside` through `clip`; `None` if nothing could show.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget, or memory, runs out.
    pub fn new(
        pixmap: &Pixmap,
        inside: &Inside<'_>,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<Option<Self>, Exhausted> {
        let area = inside.bounds(pixmap, clip, budget)?;
        if area.is_empty() {
            return Ok(None);
        }
        let side = |lo: i32, hi: i32| usize::try_from(hi.saturating_sub(lo)).unwrap_or(0);
        let (width, height) = (side(area.x0, area.x1), side(area.y0, area.y1));
        let pixels = width.saturating_mul(height);
        budget.spend_usize(pixels)?;
        let len = pixels.checked_mul(4).ok_or(Exhausted)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_e| Exhausted)?;
        data.resize(len, 0);
        Ok(Some(Self { area, width, data }))
    }

    /// The colour the mesh gives device pixel `(x, y)`, if it painted it.
    #[must_use]
    pub fn at(&self, x: i32, y: i32) -> Option<Rgb> {
        if x >= self.area.x1 {
            return None;
        }
        let start = self.offset(x, y)?;
        match self.data.get(start..start.checked_add(4)?)? {
            &[r, g, b, u8::MAX] => Some(Rgb([r, g, b])),
            _ => None,
        }
    }

    fn offset(&self, x: i32, y: i32) -> Option<usize> {
        let column = usize::try_from(x.checked_sub(self.area.x0)?).ok()?;
        let row = usize::try_from(y.checked_sub(self.area.y0)?).ok()?;
        row.checked_mul(self.width)?.checked_add(column)?.checked_mul(4)
    }

    /// Draws a triangle, its corners' values interpolated linearly and turned into a colour by
    /// `colour`: scanline by scanline as `PDFium` does (`DrawGouraud`), whole pixels outward
    /// from the edges, so neighbouring triangles leave no gap. A row through a corner takes
    /// its outermost crossings (`PDFium` skips a row that meets all three edges).
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn triangle(
        &mut self,
        corners: &[Vertex; 3],
        budget: &mut Budget,
        colour: &impl Fn([f32; 3]) -> Rgb,
    ) -> Result<(), Exhausted> {
        budget.spend(TRIANGLE_COST)?;
        let [a, b, c] = corners;
        if !(a.at.is_finite() && b.at.is_finite() && c.at.is_finite()) {
            return Ok(());
        }
        let low = a.at.y.min(b.at.y).min(c.at.y);
        let high = a.at.y.max(b.at.y).max(c.at.y);
        if low >= high {
            return Ok(());
        }
        let from = floor_i32(low).max(self.area.y0);
        let to = floor_i32(high.ceil()).saturating_add(1).min(self.area.y1);
        for y in from..to {
            budget.spend(ROW_COST)?;
            let mut ends: Option<(Crossing, Crossing)> = None;
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let Some(hit) = crossing(p, q, f(y)) else { continue };
                ends = Some(match ends {
                    None => (hit, hit),
                    Some((l, r)) => {
                        (if hit.x < l.x { hit } else { l }, if hit.x > r.x { hit } else { r })
                    }
                });
            }
            if let Some((left, right)) = ends {
                self.row(y, &left, &right, budget, colour)?;
            }
        }
        Ok(())
    }

    /// The pixels of row `y` from `left` to `right`, whole pixels outward.
    fn row(
        &mut self,
        y: i32,
        left: &Crossing,
        right: &Crossing,
        budget: &mut Budget,
        colour: &impl Fn([f32; 3]) -> Rgb,
    ) -> Result<(), Exhausted> {
        let (first, last) = (left.x.floor(), right.x.ceil());
        let x0 = floor_i32(first).max(self.area.x0);
        let x1 = floor_i32(last).min(self.area.x1);
        if x0 >= x1 {
            return Ok(());
        }
        let n = u64::try_from(x1.saturating_sub(x0)).unwrap_or(0);
        budget.spend(n.saturating_mul(MESH_PIXEL_COST))?;
        let (Some(start), Some(end)) = (self.offset(x0, y), self.offset(x1, y)) else {
            return Ok(());
        };
        let Some(pixels) = self.data.get_mut(start..end) else { return Ok(()) };
        // The value at the pixel's centre, measured from the edge itself. PDFium gives a pixel the
        // value one along, spread over the width rounded outward; MuPDF's lies between. The centre
        // is nearest to both (shading-patch.pdf, 2026-12-21), and in a patch's narrow cells the
        // rounding would show.
        let width = (right.x - left.x).max(f64::MIN_POSITIVE);
        let mut x = f(x0);
        for px in pixels.as_chunks_mut::<4>().0 {
            let t = narrow(((x + 0.5 - left.x) / width).clamp(0.0, 1.0));
            let mut value = left.value;
            for (v, r) in value.iter_mut().zip(right.value) {
                *v += (r - *v) * t;
            }
            let [r, g, b] = colour(value).0;
            *px = [r, g, b, u8::MAX];
            x += 1.0;
        }
        Ok(())
    }

    /// Draws a bicubic Bézier patch. `points[i][j]` are its control points, `i` along u and `j`
    /// along v; `corners` the values at (u, v) = (0, 0), (0, 1), (1, 1) and (1, 0), blended
    /// between bilinearly. Where the patch folds over itself the larger v shows, then the
    /// larger u (§8.7.4.5.7).
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn patch(
        &mut self,
        points: &[[Point; 4]; 4],
        corners: &[[f32; 3]; 4],
        budget: &mut Budget,
        colour: &impl Fn([f32; 3]) -> Rgb,
    ) -> Result<(), Exhausted> {
        budget.spend(PATCH_POINT_COST)?;
        let all = points.as_flattened();
        if !all.iter().all(|p| p.is_finite()) {
            return Ok(());
        }
        let extreme = |pick: fn(&Point) -> f64| {
            all.iter()
                .map(pick)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
        };
        let ((x0, x1), (y0, y1)) = (extreme(|p| p.x), extreme(|p| p.y));
        if x1 < f(self.area.x0)
            || x0 > f(self.area.x1)
            || y1 < f(self.area.y0)
            || y0 > f(self.area.y1)
        {
            return Ok(());
        }
        let turned = [0, 1, 2, 3].map(|j| points.map(|column| at4(&column, j)));
        let (nu, nv) = (cells(&turned), cells(points));
        let grid = u64::from(nu.saturating_add(1)).saturating_mul(u64::from(nv.saturating_add(1)));
        budget.spend(grid.saturating_mul(PATCH_POINT_COST))?;
        let [c00, c01, c11, c10] = *corners;
        let line = |j: u32| -> Vec<Vertex> {
            let v = f64::from(j) / f64::from(nv);
            // The curve in u at this v: each column of control points evaluated at v.
            let curve = points.map(|column| bezier(&column, v));
            (0..=nu)
                .map(|i| {
                    let u = f64::from(i) / f64::from(nu);
                    let (s, t) = (narrow(u), narrow(v));
                    let mut value = c00;
                    for (k, out) in value.iter_mut().enumerate() {
                        let c = |c: &[f32; 3]| c.get(k).copied().unwrap_or(0.0);
                        let start = c(&c00) + (c(&c10) - c(&c00)) * s;
                        let end = c(&c01) + (c(&c11) - c(&c01)) * s;
                        *out = start + (end - start) * t;
                    }
                    Vertex { at: bezier(&curve, u), value }
                })
                .collect()
        };
        let mut below = line(0);
        for j in 1..=nv {
            let above = line(j);
            for (b, a) in below.windows(2).zip(above.windows(2)) {
                let (&[b0, b1], &[a0, a1]) = (b, a) else { continue };
                self.triangle(&[b0, b1, a0], budget, colour)?;
                self.triangle(&[b1, a1, a0], budget, colour)?;
            }
            below = above;
        }
        Ok(())
    }
}

/// Where an edge meets a pixel row, and the value there.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    x: f64,
    value: [f32; 3],
}

/// Where the edge `p`–`q` meets the line at `y`, both ends included; `None` if it does not or
/// runs along it.
fn crossing(p: &Vertex, q: &Vertex, y: f64) -> Option<Crossing> {
    let (lo, hi) = (p.at.y.min(q.at.y), p.at.y.max(q.at.y));
    if lo >= hi || y < lo || y > hi {
        return None;
    }
    let t = (y - p.at.y) / (q.at.y - p.at.y);
    let mut value = p.value;
    for (v, end) in value.iter_mut().zip(q.value) {
        *v += (end - *v) * narrow(t);
    }
    Some(Crossing { x: p.at.x + (q.at.x - p.at.x) * t, value })
}

fn at4(points: &[Point; 4], i: usize) -> Point {
    points.get(i).copied().unwrap_or(Point::new(0.0, 0.0))
}

/// The point of a cubic Bézier curve at `t`.
fn bezier(points: &[Point; 4], t: f64) -> Point {
    let s = 1.0 - t;
    let weights = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    let (mut x, mut y) = (0.0, 0.0);
    for (p, w) in points.iter().zip(weights) {
        x += p.x * w;
        y += p.y * w;
    }
    Point::new(x, y)
}

/// The cells a patch is cut into along the direction its four control polygons run.
fn cells(polygons: &[[Point; 4]; 4]) -> u32 {
    let longest = polygons
        .iter()
        .map(|polygon| {
            polygon
                .iter()
                .zip(polygon.iter().skip(1))
                .map(|(a, b)| (b.x - a.x).hypot(b.y - a.y))
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    let wanted = (longest / PATCH_STEP).ceil().clamp(1.0, f64::from(MAX_PATCH_CELLS));
    u32::try_from(floor_i32(wanted)).unwrap_or(1).max(1)
}
