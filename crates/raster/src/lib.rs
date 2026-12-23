#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! The raster core (docs/plan.md §4, M2): paths in user space, anti-aliased coverage by exact
//! area, strokes with caps, joins, miter limits and dashes, clip masks, and painting device
//! colour into a pixmap.
//!
//! It sees geometry, not document bytes, but every number it gets came from a document: any
//! coordinate may be huge, tiny, or not finite, and any count may be absurd. So:
//!
//! - every operation draws on a [`Budget`]: flattened segments, coverage cells, painted and
//!   masked pixels. An empty budget stops the operation with [`Exhausted`], leaving what was
//!   already painted;
//! - geometry is clipped to the device in `f64` before it becomes cells, so no coordinate,
//!   however large, reaches an integer conversion that could overflow;
//! - a point that is not finite drops the path it belongs to.

mod canvas;
mod coverage;
mod flatten;
mod geom;
mod image;
mod layer;
mod num;
mod path;
mod shade;
mod stroke;

pub use canvas::{Clip, Pixmap, Rgb};
pub use geom::{Point, Transform};
pub use image::{Image, draw_image, gridfit, visible_unit};
pub use layer::{Area, paint_layer, place_layer, visible_area};
pub use path::{Path, Segment};
pub use shade::{Inside, Mesh, Vertex, paint_shaded};
pub use stroke::{Cap, Dash, Join, StrokeStyle};

use coverage::{PixelBox, Rasterizer};
use num::floor_i32;

/// The work an operation may still do, in units of roughly one pixel or one segment.
#[derive(Debug, Clone)]
pub struct Budget {
    left: u64,
    codecs: u64,
}

/// The budget ran out: the operation stopped where it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exhausted;

impl Budget {
    #[must_use]
    pub fn new(units: u64) -> Self {
        Self { left: units, codecs: 0 }
    }

    /// The same with `units` more for image codecs alone, whose work goes with the bytes of an
    /// image and not with the size of a page.
    #[must_use]
    pub fn with_codecs(self, units: u64) -> Self {
        Self { codecs: units, ..self }
    }

    /// What is left for image codecs.
    #[must_use]
    pub fn remaining_for_codecs(&self) -> u64 {
        self.codecs
    }

    /// Draws `units` from what is left for image codecs, or all of it.
    pub fn spend_on_codecs(&mut self, units: u64) {
        self.codecs = self.codecs.saturating_sub(units);
    }

    /// Draws `units`; an overdraft empties the budget, so a path that overspent once stops.
    ///
    /// # Errors
    /// [`Exhausted`] if fewer than `units` were left.
    pub fn spend(&mut self, units: u64) -> Result<(), Exhausted> {
        if let Some(left) = self.left.checked_sub(units) {
            self.left = left;
            Ok(())
        } else {
            self.left = 0;
            Err(Exhausted)
        }
    }

    /// Draws `units` counted as a `usize`.
    ///
    /// # Errors
    /// [`Exhausted`] if fewer than `units` were left.
    pub fn spend_usize(&mut self, units: usize) -> Result<(), Exhausted> {
        self.spend(u64::try_from(units).unwrap_or(u64::MAX))
    }

    #[must_use]
    pub fn remaining(&self) -> u64 {
        self.left
    }
}

/// How the inside of a path is decided (ISO 32000-2 §8.5.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// How a shape is painted: its colour, constant opacity and the clip it is seen through.
#[derive(Debug, Clone, Copy)]
pub struct Paint<'c> {
    pub colour: Rgb,
    /// Constant opacity, 0 to 1 (`/ca` or `/CA`); anything else is clamped, NaN is opaque.
    pub alpha: f64,
    pub clip: &'c Clip,
}

/// Fills `path`, transformed by `ctm` into device pixels.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn fill(
    pixmap: &mut Pixmap,
    path: &Path,
    ctm: &Transform,
    rule: FillRule,
    paint: &Paint<'_>,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let mut raster = Rasterizer::new(pixmap.width(), pixmap.height(), paint.clip.bounds());
    flatten::fill_edges(path, ctm, &mut raster, budget)?;
    pixmap.paint(&raster.sweep(rule, budget)?, paint, budget)
}

/// Strokes `path` with `style`, both in user space, transformed by `ctm` into device pixels.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn stroke(
    pixmap: &mut Pixmap,
    path: &Path,
    ctm: &Transform,
    style: &StrokeStyle,
    paint: &Paint<'_>,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let mut raster = Rasterizer::new(pixmap.width(), pixmap.height(), paint.clip.bounds());
    stroke::stroke_edges(path, ctm, style, &mut raster, budget)?;
    // Stroke pieces overlap with the same orientation: their union is the non-zero inside.
    pixmap.paint(&raster.sweep(FillRule::NonZero, budget)?, paint, budget)
}

impl Clip {
    /// This clip narrowed by the inside of `path` (the `W` and `W*` operators).
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn intersect_path(
        &self,
        width: u32,
        height: u32,
        path: &Path,
        ctm: &Transform,
        rule: FillRule,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        budget.spend(1)?;
        if let Some(area) = device_rect(path, ctm) {
            return self.intersect_box(width, height, area, budget);
        }
        let mut raster = Rasterizer::new(width, height, self.bounds());
        flatten::fill_edges(path, ctm, &mut raster, budget)?;
        let spans = raster.sweep(rule, budget)?;
        self.intersect_spans(width, height, &spans, budget)
    }
}

/// The whole pixels `path` touches, if it is one rectangle whose sides stay parallel to the
/// device's axes under `ctm` (as `re` gives under any page rotation). Its edges are taken in
/// single precision, as `PDFium` has them, so that a rounding error does not touch a pixel more.
pub(crate) fn device_rect(path: &Path, ctm: &Transform) -> Option<PixelBox> {
    if !path.is_finite() {
        return None;
    }
    let corners = match path.segments() {
        [
            Segment::MoveTo(a),
            Segment::LineTo(b),
            Segment::LineTo(c),
            Segment::LineTo(d),
            rest @ ..,
        ] if matches!(
            rest,
            [] | [Segment::Close | Segment::LineTo(_)] | [Segment::LineTo(_), Segment::Close]
        ) =>
        {
            if let [Segment::LineTo(e), ..] = rest
                && e != a
            {
                return None;
            }
            [*a, *b, *c, *d].map(|p| ctm.apply(p))
        }
        _ => return None,
    };
    let [a, b, c, d] = corners;
    let alternating = (a.x.total_cmp(&b.x).is_eq()
        && b.y.total_cmp(&c.y).is_eq()
        && c.x.total_cmp(&d.x).is_eq()
        && d.y.total_cmp(&a.y).is_eq())
        || (a.y.total_cmp(&b.y).is_eq()
            && b.x.total_cmp(&c.x).is_eq()
            && c.y.total_cmp(&d.y).is_eq()
            && d.x.total_cmp(&a.x).is_eq());
    // Huge corners are fine: the pixels saturate. Corners that are not finite take the mask path.
    if !alternating || !corners.iter().all(|p| p.is_finite()) {
        return None;
    }
    let side = |[a, b, c, d]: [f64; 4]| {
        let (lo, hi) = (a.min(b).min(c).min(d), a.max(b).max(c).max(d));
        let single = |v: f64| f64::from(num::narrow(v));
        // A rectangle of no width touches nothing.
        if lo < hi { (floor_i32(single(lo)), floor_i32(single(hi).ceil())) } else { (0, 0) }
    };
    let ((x0, x1), (y0, y1)) = (side(corners.map(|p| p.x)), side(corners.map(|p| p.y)));
    Some(PixelBox { x0, y0, x1, y1 })
}
