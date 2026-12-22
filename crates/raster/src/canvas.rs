//! The pixmap painted into, and clip masks. Colours blend in device RGB without gamma, as PDF
//! readers do: `out = src·a + dst·(1 − a)` with `a` the coverage times the clip times the
//! constant opacity, each in 0..=255.

use std::rc::Rc;

use crate::coverage::{PixelBox, Span, Spans};
use crate::num::{floor_i32, narrow, round_u32, u32_to_i32, unit_to_u8};
use crate::{Budget, Exhausted, Paint};

/// A colour in device RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const WHITE: Self = Self([255, 255, 255]);
    pub const BLACK: Self = Self([0, 0, 0]);
}

/// Pixels in RGB, three bytes each, rows top to bottom. A transparent one keeps each pixel's
/// opacity beside it, and its colours premultiplied: painting blends both by the same rule.
#[derive(Debug, Clone)]
pub struct Pixmap {
    width: u32,
    height: u32,
    data: Vec<u8>,
    /// Each pixel's opacity; `None` for a pixmap that is opaque everywhere.
    opacity: Option<Vec<u8>>,
}

/// Budget per image pixel painted: placing it in the image, sampling and blending it, about
/// what that costs against a solid pixel's one unit (tests/scaling.rs in mainsheet-pdf-interp
/// measures it).
const IMAGE_PIXEL_COST: u64 = 4;

/// `a·b/255`, rounded.
fn mul(a: u8, b: u8) -> u8 {
    let p = u32::from(a).saturating_mul(u32::from(b)).saturating_add(128);
    let q = p.saturating_add(p >> 8) >> 8;
    u8::try_from(q).unwrap_or(u8::MAX)
}

fn blend(src: u8, dst: u8, a: u8) -> u8 {
    mul(src, a).saturating_add(mul(dst, u8::MAX.saturating_sub(a)))
}

/// Byte offset of pixel `(x, y)` in a buffer `width` pixels wide with `bpp` bytes per pixel.
fn offset(width: u32, x: i32, y: i32, bpp: usize) -> Option<usize> {
    let (x, y, w) =
        (usize::try_from(x).ok()?, usize::try_from(y).ok()?, usize::try_from(width).ok()?);
    y.checked_mul(w)?.checked_add(x)?.checked_mul(bpp)
}

impl Pixmap {
    /// A pixmap filled with `background`; `None` if it would not fit in memory.
    #[must_use]
    pub fn new(width: u32, height: u32, background: Rgb) -> Option<Self> {
        let pixels = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        let len = pixels.checked_mul(3)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).ok()?;
        for _ in 0..pixels {
            data.extend_from_slice(&background.0);
        }
        Some(Self { width, height, data, opacity: None })
    }

    /// A pixmap with nothing in it yet; `None` if it would not fit in memory.
    #[must_use]
    pub fn transparent(width: u32, height: u32) -> Option<Self> {
        let empty = Self::new(width, height, Rgb::BLACK)?;
        let mut opacity = Vec::new();
        let pixels = empty.data.len() / 3;
        opacity.try_reserve_exact(pixels).ok()?;
        opacity.resize(pixels, 0);
        Some(Self { opacity: Some(opacity), ..empty })
    }

    /// The colour of pixel `(x, y)`, no longer premultiplied, and its opacity: 0 outside.
    pub(crate) fn sample(&self, x: i32, y: i32) -> ([u8; 3], u8) {
        let nothing = ([0; 3], 0);
        if x >= u32_to_i32(self.width) {
            return nothing;
        }
        let Some(at) = offset(self.width, x, y, 1) else { return nothing };
        let start = at.saturating_mul(3);
        let Some(&[red, green, blue]) = self.data.get(start..start.saturating_add(3)) else {
            return nothing;
        };
        let opacity = match &self.opacity {
            None => u8::MAX,
            Some(all) => all.get(at).copied().unwrap_or(0),
        };
        if matches!(opacity, 0 | u8::MAX) {
            return ([red, green, blue], opacity);
        }
        let a = u32::from(opacity);
        let full = |c: u8| {
            let scaled = u32::from(c).saturating_mul(255).saturating_add(a / 2).checked_div(a);
            u8::try_from(scaled.unwrap_or(0)).unwrap_or(u8::MAX)
        };
        ([full(red), full(green), full(blue)], opacity)
    }

    /// This pixmap shrunk to `width × height` pixels, each the average of the box it covers;
    /// `None` if it would not fit in memory.
    #[must_use]
    pub fn shrunk(&self, width: u32, height: u32) -> Option<Self> {
        let mut out = Self::transparent(width, height)?;
        // The source pixels output pixel `i` of `n` covers along a side: one at least.
        let covered = |i: u32, n: u32, side: u32| {
            let at = |i: u32| i.saturating_mul(side).checked_div(n).unwrap_or(0);
            let from = at(i);
            from..at(i.saturating_add(1)).max(from.saturating_add(1)).min(side)
        };
        let source = |x: u32, y: u32| {
            let at = offset(self.width, u32_to_i32(x), u32_to_i32(y), 1)?;
            let start = at.checked_mul(3)?;
            let &[r, g, b] = self.data.get(start..start.checked_add(3)?)? else { return None };
            let a = self.opacity.as_ref().map_or(Some(u8::MAX), |o| o.get(at).copied())?;
            Some([r, g, b, a])
        };
        let opacity = out.opacity.as_mut()?;
        let places = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let pixels = out.data.as_chunks_mut::<3>().0.iter_mut().zip(opacity);
        for ((x, y), (px, a)) in places.zip(pixels) {
            let (mut sums, mut count) = ([0u32; 4], 0u32);
            for sy in covered(y, height, self.height) {
                for sx in covered(x, width, self.width) {
                    for (sum, v) in sums.iter_mut().zip(source(sx, sy).unwrap_or_default()) {
                        *sum = sum.saturating_add(u32::from(v));
                    }
                    count = count.saturating_add(1);
                }
            }
            let mean = sums.map(|s| {
                let rounded = s.saturating_add(count / 2).checked_div(count).unwrap_or(0);
                u8::try_from(rounded).unwrap_or(u8::MAX)
            });
            let [r, g, b, mean_a] = mean;
            (*px, *a) = ([r, g, b], mean_a);
        }
        Some(out)
    }

    /// The opacities of pixels `x0..x1` of row `y`, if this pixmap keeps them.
    fn opacities(&mut self, y: i32, x0: i32, x1: i32) -> Option<&mut [u8]> {
        let (start, end) = (offset(self.width, x0, y, 1)?, offset(self.width, x1, y, 1)?);
        self.opacity.as_mut()?.get_mut(start..end)
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, RGB, row by row.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<Rgb> {
        let at = offset(self.width, i32::try_from(x).ok()?, i32::try_from(y).ok()?, 3)?;
        let p = self.data.get(at..at.checked_add(3)?)?;
        Some(Rgb(<[u8; 3]>::try_from(p).ok()?))
    }

    /// The pixmap as a binary PPM (P6).
    #[must_use]
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.data);
        out
    }

    pub(crate) fn paint(
        &mut self,
        spans: &Spans,
        paint: &Paint<'_>,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let alpha = if paint.alpha.is_nan() { 1.0 } else { paint.alpha.clamp(0.0, 1.0) };
        let global = u8::try_from(round_u32(alpha * 255.0)).unwrap_or(u8::MAX);
        if global == 0 {
            return Ok(());
        }
        let device =
            PixelBox { x0: 0, y0: 0, x1: u32_to_i32(self.width), y1: u32_to_i32(self.height) };
        let visible = paint.clip.bounds().map_or(device, |c| c.intersect(&device));
        let clip = paint.clip;
        let colour = paint.colour.0;
        for span in &spans.spans {
            if span.y < visible.y0 || span.y >= visible.y1 {
                continue;
            }
            let x0 = span.x.max(visible.x0);
            let x1 = span.x.saturating_add(span.len).min(visible.x1);
            if x0 >= x1 {
                continue;
            }
            let n = usize::try_from(x1.saturating_sub(x0)).unwrap_or(0);
            budget.spend_usize(n)?;
            let a = mul(span.alpha, global);
            let (Some(start), Some(end)) =
                (offset(self.width, x0, span.y, 3), offset(self.width, x1, span.y, 3))
            else {
                continue;
            };
            let full = clip.shows_fully(span.y, x0, x1);
            if let Some(opacities) = self.opacities(span.y, x0, x1) {
                for (x, o) in (x0..x1).zip(opacities) {
                    let a = if full { a } else { mul(a, clip.coverage(x, span.y)) };
                    *o = blend(u8::MAX, *o, a);
                }
            }
            let Some(row) = self.data.get_mut(start..end) else { continue };
            match &clip.shape {
                _ if full && a == u8::MAX => {
                    for px in row.as_chunks_mut::<3>().0 {
                        *px = colour;
                    }
                }
                _ if full => {
                    for px in row.as_chunks_mut::<3>().0 {
                        for (d, s) in px.iter_mut().zip(colour) {
                            *d = blend(s, *d, a);
                        }
                    }
                }
                Some(Shape::Mask(m)) => {
                    let Some(coverage) = m.row(span.y, x0, x1) else { continue };
                    for (px, &c) in row.as_chunks_mut::<3>().0.iter_mut().zip(coverage) {
                        let a = mul(a, c);
                        for (d, s) in px.iter_mut().zip(colour) {
                            *d = blend(s, *d, a);
                        }
                    }
                }
                None | Some(Shape::Rect(_)) => {
                    let mut x = x0;
                    for px in row.as_chunks_mut::<3>().0 {
                        let a = mul(a, clip.coverage(x, span.y));
                        for (d, s) in px.iter_mut().zip(colour) {
                            *d = blend(s, *d, a);
                        }
                        x = x.saturating_add(1);
                    }
                }
            }
        }
        Ok(())
    }

    /// Paints `spans` with a colour and opacity per pixel from `sample(x, y)`, times the
    /// constant opacity `alpha` and the clip's coverage. A pixel costs `cost` units on top of
    /// its painting, for a sample that takes work of its own.
    pub(crate) fn paint_image(
        &mut self,
        spans: &Spans,
        alpha: f64,
        clip: &Clip,
        cost: u64,
        budget: &mut Budget,
        mut sample: impl FnMut(i32, i32) -> ([u8; 3], u8),
    ) -> Result<(), Exhausted> {
        let alpha = if alpha.is_nan() { 1.0 } else { alpha.clamp(0.0, 1.0) };
        let global = u8::try_from(round_u32(alpha * 255.0)).unwrap_or(u8::MAX);
        if global == 0 {
            return Ok(());
        }
        let device =
            PixelBox { x0: 0, y0: 0, x1: u32_to_i32(self.width), y1: u32_to_i32(self.height) };
        let visible = clip.bounds().map_or(device, |c| c.intersect(&device));
        for span in &spans.spans {
            if span.y < visible.y0 || span.y >= visible.y1 {
                continue;
            }
            let x0 = span.x.max(visible.x0);
            let x1 = span.x.saturating_add(span.len).min(visible.x1);
            if x0 >= x1 {
                continue;
            }
            let n = u64::try_from(x1.saturating_sub(x0)).unwrap_or(0);
            budget.spend(n.saturating_mul(IMAGE_PIXEL_COST.saturating_add(cost)))?;
            let a = mul(span.alpha, global);
            let (Some(start), Some(end)) =
                (offset(self.width, x0, span.y, 3), offset(self.width, x1, span.y, 3))
            else {
                continue;
            };
            let opacities =
                match (offset(self.width, x0, span.y, 1), offset(self.width, x1, span.y, 1)) {
                    (Some(from), Some(to)) => {
                        self.opacity.as_mut().and_then(|o| o.get_mut(from..to))
                    }
                    _ => None,
                };
            let mut opacities = opacities.into_iter().flatten();
            let Some(row) = self.data.get_mut(start..end) else { continue };
            let full = clip.shows_fully(span.y, x0, x1);
            let mut x = x0;
            for px in row.as_chunks_mut::<3>().0 {
                let (colour, own) = sample(x, span.y);
                let shown = if full { a } else { mul(a, clip.coverage(x, span.y)) };
                let a = mul(shown, own);
                if let Some(o) = opacities.next() {
                    *o = blend(u8::MAX, *o, a);
                }
                if a == u8::MAX {
                    *px = colour;
                } else if a > 0 {
                    for (d, s) in px.iter_mut().zip(colour) {
                        *d = blend(s, *d, a);
                    }
                }
                x = x.saturating_add(1);
            }
        }
        Ok(())
    }
}

/// Coverage per pixel inside `bounds`; outside it nothing shows.
#[derive(Debug)]
struct Mask {
    bounds: PixelBox,
    data: Vec<u8>,
}

impl Mask {
    fn width(&self) -> u32 {
        u32::try_from(self.bounds.x1.saturating_sub(self.bounds.x0)).unwrap_or(0)
    }

    /// The coverage of pixels `x0..x1` on row `y`, all inside the bounds.
    fn row(&self, y: i32, x0: i32, x1: i32) -> Option<&[u8]> {
        let b = self.bounds;
        if y < b.y0 || y >= b.y1 || x0 < b.x0 || x1 > b.x1 || x0 > x1 {
            return None;
        }
        let start = offset(self.width(), x0.saturating_sub(b.x0), y.saturating_sub(b.y0), 1)?;
        let len = usize::try_from(x1.saturating_sub(x0)).ok()?;
        self.data.get(start..start.checked_add(len)?)
    }

    fn at(&self, x: i32, y: i32) -> u8 {
        self.row(y, x, x.saturating_add(1)).and_then(|r| r.first().copied()).unwrap_or(0)
    }
}

/// An axis-aligned rectangle in device pixels, with fractional edges. As a clip, a pixel's
/// coverage is the product of its overlaps along each axis: exactly the area a rasterized
/// rectangle would give, with no mask to allocate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
}

impl Area {
    fn intersect(&self, o: &Self) -> Self {
        let (x0, y0) = (self.x0.max(o.x0), self.y0.max(o.y0));
        Self { x0, y0, x1: self.x1.min(o.x1).max(x0), y1: self.y1.min(o.y1).max(y0) }
    }

    fn bounds(&self) -> PixelBox {
        let r = PixelBox {
            x0: floor_i32(self.x0),
            y0: floor_i32(self.y0),
            x1: floor_i32(self.x1.ceil()),
            y1: floor_i32(self.y1.ceil()),
        };
        if self.x1 <= self.x0 || self.y1 <= self.y0 {
            PixelBox { x0: 0, y0: 0, x1: 0, y1: 0 }
        } else {
            r
        }
    }

    /// The pixels this rectangle covers completely.
    fn inner(&self) -> PixelBox {
        PixelBox {
            x0: floor_i32(self.x0.ceil()),
            y0: floor_i32(self.y0.ceil()),
            x1: floor_i32(self.x1),
            y1: floor_i32(self.y1),
        }
    }

    fn coverage(&self, x: i32, y: i32) -> u8 {
        let overlap = |lo: f64, hi: f64, at: i32| {
            let p = f64::from(at);
            ((p + 1.0).min(hi) - p.max(lo)).clamp(0.0, 1.0)
        };
        unit_to_u8(narrow(overlap(self.x0, self.x1, x) * overlap(self.y0, self.y1, y)))
    }
}

#[derive(Debug, Clone)]
enum Shape {
    Rect(Area),
    Mask(Rc<Mask>),
}

/// What painting is seen through: everything, a rectangle, or a mask. Cheap to clone; a saved
/// graphics state shares its mask with the current one until a new clip replaces it.
#[derive(Debug, Clone, Default)]
pub struct Clip {
    shape: Option<Shape>,
}

impl Clip {
    /// No clip: everything shows.
    #[must_use]
    pub fn none() -> Self {
        Self { shape: None }
    }

    /// The box outside which nothing shows, if there is a clip.
    pub(crate) fn bounds(&self) -> Option<PixelBox> {
        match &self.shape {
            None => None,
            Some(Shape::Rect(a)) => Some(a.bounds()),
            Some(Shape::Mask(m)) => Some(m.bounds),
        }
    }

    /// Where a rectangular clip starts, in whole pixels (the floor of its corner), not cut to
    /// the device: where `MuPDF`'s scissor starts an image's box.
    pub(crate) fn rect_start(&self) -> Option<(i32, i32)> {
        match &self.shape {
            Some(Shape::Rect(a)) => Some((floor_i32(a.x0), floor_i32(a.y0))),
            None | Some(Shape::Mask(_)) => None,
        }
    }

    /// Whether nothing at all can show through this clip.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bounds().is_some_and(|b| b.is_empty())
    }

    /// How much of pixel `(x, y)` shows, 0 to 255.
    fn coverage(&self, x: i32, y: i32) -> u8 {
        match &self.shape {
            None => u8::MAX,
            Some(Shape::Rect(a)) => a.coverage(x, y),
            Some(Shape::Mask(m)) => m.at(x, y),
        }
    }

    /// Whether every pixel `x0..x1` of row `y` shows completely.
    fn shows_fully(&self, y: i32, x0: i32, x1: i32) -> bool {
        match &self.shape {
            None => true,
            Some(Shape::Rect(a)) => {
                let i = a.inner();
                y >= i.y0 && y < i.y1 && x0 >= i.x0 && x1 <= i.x1
            }
            Some(Shape::Mask(_)) => false,
        }
    }

    /// This clip narrowed by a rectangle, when that needs no mask: when this clip is none or
    /// a rectangle itself.
    pub(crate) fn intersect_area(&self, area: Area) -> Option<Self> {
        match &self.shape {
            None => Some(Self { shape: Some(Shape::Rect(area)) }),
            Some(Shape::Rect(a)) => Some(Self { shape: Some(Shape::Rect(a.intersect(&area))) }),
            Some(Shape::Mask(_)) => None,
        }
    }

    pub(crate) fn intersect_spans(
        &self,
        width: u32,
        height: u32,
        spans: &Spans,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let mut found: Option<PixelBox> = None;
        for s in &spans.spans {
            let b = PixelBox {
                x0: s.x,
                y0: s.y,
                x1: s.x.saturating_add(s.len),
                y1: s.y.saturating_add(1),
            };
            found = Some(found.map_or(b, |f| PixelBox {
                x0: f.x0.min(b.x0),
                y0: f.y0.min(b.y0),
                x1: f.x1.max(b.x1),
                y1: f.y1.max(b.y1),
            }));
        }
        let device = PixelBox { x0: 0, y0: 0, x1: u32_to_i32(width), y1: u32_to_i32(height) };
        let empty = PixelBox { x0: 0, y0: 0, x1: 0, y1: 0 };
        let mut bounds = found.map_or(empty, |f| f.intersect(&device));
        if let Some(old) = self.bounds() {
            bounds = bounds.intersect(&old);
        }
        if bounds.is_empty() {
            let mask = Mask { bounds: empty, data: Vec::new() };
            return Ok(Self { shape: Some(Shape::Mask(Rc::new(mask))) });
        }
        let w = usize::try_from(bounds.x1.saturating_sub(bounds.x0)).unwrap_or(0);
        let h = usize::try_from(bounds.y1.saturating_sub(bounds.y0)).unwrap_or(0);
        let area = w.saturating_mul(h);
        budget.spend_usize(area)?;
        let mut data = Vec::new();
        if data.try_reserve_exact(area).is_err() {
            return Err(Exhausted);
        }
        data.resize(area, 0);
        let mut mask = Mask { bounds, data };
        for s in &spans.spans {
            write_span(&mut mask, s, self);
        }
        Ok(Self { shape: Some(Shape::Mask(Rc::new(mask))) })
    }
}

fn write_span(mask: &mut Mask, s: &Span, old: &Clip) {
    let b = mask.bounds;
    if s.y < b.y0 || s.y >= b.y1 {
        return;
    }
    let x0 = s.x.max(b.x0);
    let x1 = s.x.saturating_add(s.len).min(b.x1);
    if x0 >= x1 {
        return;
    }
    let width = mask.width();
    let (Some(start), Ok(len)) = (
        offset(width, x0.saturating_sub(b.x0), s.y.saturating_sub(b.y0), 1),
        usize::try_from(x1.saturating_sub(x0)),
    ) else {
        return;
    };
    let Some(row) = start.checked_add(len).and_then(|end| mask.data.get_mut(start..end)) else {
        return;
    };
    let mut x = x0;
    for v in row {
        *v = mul(s.alpha, old.coverage(x, s.y));
        x = x.saturating_add(1);
    }
}
