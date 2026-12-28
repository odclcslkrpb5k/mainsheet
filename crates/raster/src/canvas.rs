//! The pixmap painted into, and clip masks. Colours blend in device RGB without gamma, as PDF
//! readers do: `out = src·a + dst·(1 − a)` with `a` the coverage times the clip times the
//! constant opacity, each in 0..=255.

use std::rc::Rc;

use crate::coverage::{PixelBox, Rasterizer, Span, Spans};
use crate::layer::Area;
use crate::num::u32_to_i32;
use crate::{Blend, Budget, Exhausted, Ink, Paint};

/// A colour in device RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    /// All the light a channel's byte can say, and none.
    pub const WHITE: Self = Self([255, 255, 255]);
    pub const BLACK: Self = Self([0, 0, 0]);
}

/// Pixels in RGB, three bytes each, rows top to bottom. A transparent one keeps each pixel's
/// opacity beside it, and its colours premultiplied: painting blends both by the same rule.
#[derive(Debug, Clone, Default)]
pub struct Pixmap {
    width: u32,
    height: u32,
    data: Vec<u8>,
    /// Each pixel's opacity; `None` for a pixmap that is opaque everywhere.
    opacity: Option<Vec<u8>>,
    /// The device pixel its top left one stands for: (0, 0) but for a group's layer.
    corner: (i32, i32),
    /// What a group's layer lies on.
    beneath: Option<Box<Beneath>>,
    /// How much of each pixel the objects painted here cover, however faint they are; kept only
    /// where a knockout group above needs to know (§11.4.6): see [`Pixmap::minds_shape`].
    shape: Option<Vec<u8>>,
}

/// How a transparency group is composited (§11.4.5 and §11.4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Group {
    /// What it paints does not blend with what lies beneath.
    pub isolated: bool,
    /// Each object in it takes the place of the ones before, and does not go over them.
    pub knockout: bool,
}

/// What an image, a shading or a layer paints on one pixel. Its shape is how much of the pixel it
/// covers, and its opacity how much of what is beneath it hides: never more than its shape.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Texel {
    pub(crate) colour: [u8; 3],
    pub(crate) opacity: u8,
    pub(crate) shape: u8,
}

impl Texel {
    /// As opaque as it covers.
    pub(crate) const fn solid(colour: [u8; 3], shape: u8) -> Self {
        Self { colour, opacity: shape, shape }
    }
}

/// The pixmap a group's layer will be composited onto, held by the layer meanwhile.
#[derive(Debug, Clone)]
struct Beneath {
    pixmap: Pixmap,
    group: Group,
}

/// Budget per image pixel painted: placing it in the image, sampling and blending it, about
/// what that costs against a solid pixel's one unit (tests/scaling.rs in mainsheet-pdf-interp
/// measures it).
const IMAGE_PIXEL_COST: u64 = 4;

/// Budget per pixel painted in a mode other than Normal and per layer its backdrop was read from,
/// on top of [`IMAGE_PIXEL_COST`]: reading the layer and mixing (tests/scaling.rs measures it).
const BLEND_COST: u64 = 4;
/// Budget per pixel where shapes matter, on top of [`IMAGE_PIXEL_COST`]: one more plane, and the
/// clip's outline read as well as the clip (tests/scaling.rs measures it).
const SHAPE_COST: u64 = 4;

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
        let Rgb([r, g, b]) = background;
        if r == g && g == b {
            // Paper is white: one call fills it.
            data.resize(len, r);
        } else {
            for _ in 0..pixels {
                data.extend_from_slice(&background.0);
            }
        }
        Some(Self {
            width,
            height,
            data,
            opacity: None,
            corner: (0, 0),
            beneath: None,
            shape: None,
        })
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

    /// An empty layer over the device pixels `area` of this pixmap, which it holds until
    /// [`Pixmap::lift`]: what a transparency group is painted into. If memory runs out, this pixmap
    /// comes back.
    ///
    /// # Errors
    /// This pixmap, unchanged, when there is no room for the layer.
    pub fn cover(self, area: Area, group: Group) -> Result<Self, Box<Self>> {
        let layer = Self::transparent(area.width, area.height).and_then(|layer| {
            if !self.minds_shape() {
                return Some(layer);
            }
            let mut shape = Vec::new();
            let pixels = layer.data.len() / 3;
            shape.try_reserve_exact(pixels).ok()?;
            shape.resize(pixels, 0);
            Some(Self { shape: Some(shape), ..layer })
        });
        match layer {
            None => Err(Box::new(self)),
            Some(layer) => Ok(Self {
                corner: (area.x, area.y),
                beneath: Some(Box::new(Beneath { pixmap: self, group })),
                ..layer
            }),
        }
    }

    /// Whether what is painted here takes the place of what was: a knockout group's layer.
    #[must_use]
    pub fn knocks_out(&self) -> bool {
        self.beneath.as_ref().is_some_and(|under| under.group.knockout)
    }

    /// Whether it matters here how much an object covers, and not only how opaque it is: in a
    /// knockout group, and in the groups within one.
    #[must_use]
    pub fn minds_shape(&self) -> bool {
        self.knocks_out() || self.shape.is_some()
    }

    /// The pixmap this layer covers, and the layer itself; a pixmap that covers nothing comes back
    /// alone.
    #[must_use]
    pub fn lift(mut self) -> (Self, Option<Self>) {
        match self.beneath.take() {
            None => (self, None),
            Some(under) => (under.pixmap, Some(self)),
        }
    }

    /// The colour device pixel `(x, y)` shows when this pixmap lies on `paper`.
    pub(crate) fn sample_on(&self, x: i32, y: i32, paper: Rgb) -> [u8; 3] {
        let (colour, opacity) = self.sample(x, y);
        pairs(colour, paper.0, |c, p| blend(c, p, opacity))
    }

    /// Whether blending here would reach a pixmap that is opaque everywhere, such as white paper.
    #[must_use]
    pub fn shows_paper(&self) -> bool {
        match &self.beneath {
            Some(under) => !under.group.isolated && under.pixmap.shows_paper(),
            None => self.opacity.is_none(),
        }
    }

    /// This pixmap laid on `paper`: opaque everywhere.
    #[must_use]
    pub fn on_paper(mut self, paper: Rgb) -> Self {
        self.lay_on(paper);
        self
    }

    /// Lays what is drawn on `paper`; there it stays, and what is drawn next is drawn on both.
    pub fn lay_on(&mut self, paper: Rgb) {
        if let Some(opacity) = self.opacity.take() {
            for (px, a) in self.data.as_chunks_mut::<3>().0.iter_mut().zip(opacity) {
                for (d, p) in px.iter_mut().zip(paper.0) {
                    *d = d.saturating_add(mul(p, u8::MAX.saturating_sub(a)));
                }
            }
        }
    }

    /// The device pixels this pixmap holds.
    pub(crate) fn area(&self) -> PixelBox {
        let (x0, y0) = self.corner;
        let (right, bottom) = self.reach();
        PixelBox { x0, y0, x1: u32_to_i32(right), y1: u32_to_i32(bottom) }
    }

    /// A rasterizer for what `clip` shows of this pixmap.
    pub(crate) fn rasterizer(&self, clip: &Clip) -> Rasterizer {
        let area = self.area();
        let (width, height) = self.reach();
        Rasterizer::new(width, height, Some(clip.bounds().map_or(area, |b| b.intersect(&area))))
    }

    /// The device's sides as far as this pixmap goes: its own width and height, and its corner's
    /// distance from the device's.
    #[must_use]
    pub fn reach(&self) -> (u32, u32) {
        let far = |corner: i32, side: u32| u32::try_from(corner).unwrap_or(0).saturating_add(side);
        (far(self.corner.0, self.width), far(self.corner.1, self.height))
    }

    /// Byte offset of device pixel `(x, y)` at `bpp` bytes a pixel.
    fn at(&self, x: i32, y: i32, bpp: usize) -> Option<usize> {
        let (left, top) = self.corner;
        offset(self.width, x.saturating_sub(left), y.saturating_sub(top), bpp)
    }

    /// The backdrop of device pixel `(x, y)`: this pixmap over what its group may blend with. In a
    /// knockout group nothing of the group itself is behind an object, only what lies beneath it.
    /// Counts in `read` the pixmaps it looked at.
    fn backdrop(&self, x: i32, y: i32, read: &mut u64) -> ([u8; 3], u8) {
        *read = read.saturating_add(1);
        let (colour, opacity) = if self.knocks_out() { ([0; 3], 0) } else { self.sample(x, y) };
        match &self.beneath {
            Some(under) if !under.group.isolated && opacity < u8::MAX => {
                let (below, behind) = under.pixmap.backdrop(x, y, read);
                // `colour` at `opacity` over `below` at `behind`.
                let rest = mul(behind, u8::MAX.saturating_sub(opacity));
                let all = opacity.saturating_add(rest);
                let join = |c, d| full(mul(c, opacity).saturating_add(mul(d, rest)), all);
                (pairs(colour, below, join), all)
            }
            _ => (colour, opacity),
        }
    }

    /// The colour of device pixel `(x, y)`, no longer premultiplied, and its opacity: 0 outside.
    pub(crate) fn sample(&self, x: i32, y: i32) -> ([u8; 3], u8) {
        let nothing = ([0; 3], 0);
        if x >= self.area().x1 {
            return nothing;
        }
        let Some(at) = self.at(x, y, 1) else { return nothing };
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
        ([full(red, opacity), full(green, opacity), full(blue, opacity)], opacity)
    }

    /// What device pixel `(x, y)` of a layer paints: nothing outside it.
    pub(crate) fn texel(&self, x: i32, y: i32) -> Texel {
        let (colour, opacity) = self.sample(x, y);
        let shape = match &self.shape {
            Some(all) if x < self.area().x1 => {
                self.at(x, y, 1).and_then(|at| all.get(at).copied()).unwrap_or(0)
            }
            Some(_) => 0,
            None => opacity,
        };
        Texel { colour, opacity, shape }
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
        let (start, end) = (self.at(x0, y, 1)?, self.at(x1, y, 1)?);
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

    /// Each pixel's opacity, if this pixmap keeps it.
    pub(crate) fn opacity(&self) -> Option<&[u8]> {
        self.opacity.as_deref()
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
        if paint.ink.blend != Blend::Normal || self.minds_shape() {
            let texel = Texel::solid(paint.colour.0, u8::MAX);
            return self.paint_image(spans, paint.ink, paint.clip, 0, budget, |_, _| texel);
        }
        let global = paint.ink.level();
        if global == 0 {
            return Ok(());
        }
        let device = self.area();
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
            let (Some(start), Some(end)) = (self.at(x0, span.y, 3), self.at(x1, span.y, 3)) else {
                continue;
            };
            let full = clip.shows_fully();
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
                // Shown fully: the arms above.
                None | Some(Shape::Rect(_)) => {}
            }
        }
        Ok(())
    }

    /// Paints `spans` with a colour and opacity per pixel from `sample(x, y)`, in `ink` and through
    /// the clip's coverage. A pixel costs `cost` units on top of
    /// its painting, for a sample that takes work of its own.
    pub(crate) fn paint_image(
        &mut self,
        spans: &Spans,
        ink: Ink,
        clip: &Clip,
        cost: u64,
        budget: &mut Budget,
        mut sample: impl FnMut(i32, i32) -> Texel,
    ) -> Result<(), Exhausted> {
        let global = ink.level();
        // Pixel by pixel where the backdrop is read, or shapes matter.
        let singly = ink.blend != Blend::Normal || self.minds_shape();
        let cost = cost.saturating_add(if self.minds_shape() { SHAPE_COST } else { 0 });
        // What cannot be seen still knocks out what was there.
        if global == 0 && !self.minds_shape() {
            return Ok(());
        }
        let device = self.area();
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
            let (Some(start), Some(end)) = (self.at(x0, span.y, 3), self.at(x1, span.y, 3)) else {
                continue;
            };
            if singly {
                let mut read = 0;
                for x in x0..x1 {
                    let Texel { colour, opacity, shape } = sample(x, span.y);
                    let clipped = clip.coverage(x, span.y);
                    let texel = Texel {
                        colour,
                        opacity: mul(mul(a, clipped), opacity),
                        shape: if ink.alpha_is_shape {
                            mul(mul(a, clipped), shape)
                        } else {
                            mul(mul(span.alpha, clip.outlined(x, span.y)), shape)
                        },
                    };
                    self.place(x, span.y, texel, ink.blend, &mut read);
                }
                // Known only now: how deep the backdrop goes differs from pixel to pixel.
                budget.spend(read.saturating_mul(BLEND_COST))?;
                continue;
            }
            let opacities = match (self.at(x0, span.y, 1), self.at(x1, span.y, 1)) {
                (Some(from), Some(to)) => self.opacity.as_mut().and_then(|o| o.get_mut(from..to)),
                _ => None,
            };
            let mut opacities = opacities.into_iter().flatten();
            let Some(row) = self.data.get_mut(start..end) else { continue };
            let full = clip.shows_fully();
            let mut x = x0;
            for px in row.as_chunks_mut::<3>().0 {
                let Texel { colour, opacity: own, .. } = sample(x, span.y);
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

impl Pixmap {
    /// Paints `texel` on one pixel in `mode` (§11.3.6): the colour is what it makes with the
    /// backdrop as far as there is one, and then goes over the pixel, or in a knockout group takes
    /// its place as far as its shape goes. In a group that is not isolated the backdrop is all that
    /// shows through from beneath, but only the layer is painted: nothing of the backdrop needs
    /// taking out after. Counts in `read` the pixmaps the backdrop was read from.
    fn place(&mut self, x: i32, y: i32, texel: Texel, mode: Blend, read: &mut u64) {
        let Texel { colour, opacity: a, shape } = texel;
        if a == 0 && shape == 0 {
            return;
        }
        let mixed = if mode == Blend::Normal {
            colour
        } else {
            let (below, opaque) = self.backdrop(x, y, read);
            pairs(mode.mix(below, colour), colour, |m, c| blend(m, c, opaque))
        };
        let gone = if self.knocks_out() { shape.max(a) } else { a };
        let over = |s: u8, d: u8| mul(s, a).saturating_add(mul(d, u8::MAX.saturating_sub(gone)));
        let (one, start) = (self.at(x, y, 1), self.at(x, y, 3));
        if let Some(o) = one.and_then(|at| self.opacity.as_mut()?.get_mut(at)) {
            *o = over(u8::MAX, *o);
        }
        if let Some(s) = one.and_then(|at| self.shape.as_mut()?.get_mut(at)) {
            *s = blend(u8::MAX, *s, shape);
        }
        let Some(start) = start else { return };
        let Some(px) = self.data.get_mut(start..start.saturating_add(3)) else { return };
        for (d, s) in px.iter_mut().zip(mixed) {
            *d = over(s, *d);
        }
    }
}

/// The channels of two colours, joined one by one.
fn pairs(a: [u8; 3], b: [u8; 3], join: impl Fn(u8, u8) -> u8) -> [u8; 3] {
    let ([a0, a1, a2], [b0, b1, b2]) = (a, b);
    [join(a0, b0), join(a1, b1), join(a2, b2)]
}

/// `c`, premultiplied by `opacity`, as it was before: 0 where nothing is.
fn full(c: u8, opacity: u8) -> u8 {
    let a = u32::from(opacity);
    let scaled = u32::from(c).saturating_mul(255).saturating_add(a / 2).checked_div(a);
    u8::try_from(scaled.unwrap_or(0)).unwrap_or(u8::MAX)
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

#[derive(Debug, Clone)]
enum Shape {
    /// Whole pixels, all of which show: see [`Clip::intersect_box`].
    Rect(PixelBox),
    Mask(Rc<Mask>),
}

/// What painting is seen through: everything, a rectangle, or a mask. Cheap to clone; a saved
/// graphics state shares its mask with the current one until a new clip replaces it.
#[derive(Debug, Clone, Default)]
pub struct Clip {
    shape: Option<Shape>,
    /// What the clip was before a soft mask narrowed it, where the difference matters: an object
    /// covers all of that, however little of it the mask shows (§11.6.5.1).
    outline: Option<Rc<Self>>,
}

impl Clip {
    /// No clip: everything shows.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// The box outside which nothing shows, if there is a clip.
    pub(crate) fn bounds(&self) -> Option<PixelBox> {
        match &self.shape {
            None => None,
            Some(Shape::Rect(b)) => Some(*b),
            Some(Shape::Mask(m)) => Some(m.bounds),
        }
    }

    /// Where a rectangular clip starts, not cut to the device: where `MuPDF`'s scissor starts an image's box.
    pub(crate) fn rect_start(&self) -> Option<(i32, i32)> {
        match &self.shape {
            Some(Shape::Rect(b)) => Some((b.x0, b.y0)),
            None | Some(Shape::Mask(_)) => None,
        }
    }

    /// How many pixels it knows one by one, a byte each; 0 for a rectangle.
    #[must_use]
    pub fn mask_pixels(&self) -> u64 {
        match &self.shape {
            None | Some(Shape::Rect(_)) => 0,
            Some(Shape::Mask(mask)) => {
                let side = |from: i32, to: i32| u64::from(from.abs_diff(to));
                let b = mask.bounds;
                side(b.x0, b.x1).saturating_mul(side(b.y0, b.y1))
            }
        }
    }

    /// Whether nothing at all can show through this clip.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bounds().is_some_and(|b| b.is_empty())
    }

    /// How much of pixel `(x, y)`, within the clip's bounds, shows: 0 to 255.
    fn coverage(&self, x: i32, y: i32) -> u8 {
        match &self.shape {
            None | Some(Shape::Rect(_)) => u8::MAX,
            Some(Shape::Mask(m)) => m.at(x, y),
        }
    }

    /// How much of pixel `(x, y)`, within the clip's bounds, would show without the soft mask.
    fn outlined(&self, x: i32, y: i32) -> u8 {
        self.outline.as_deref().unwrap_or(self).coverage(x, y)
    }

    /// What this clip was before a soft mask narrowed it, if that is known.
    pub(crate) fn outline(&self) -> Option<&Self> {
        self.outline.as_deref()
    }

    /// This clip, which a soft mask narrowed from `outline`.
    pub(crate) fn outlined_by(self, outline: &Self) -> Self {
        Self { outline: Some(Rc::new(outline.clone())), ..self }
    }

    /// Whether every pixel within the clip's bounds shows completely.
    fn shows_fully(&self) -> bool {
        !matches!(self.shape, Some(Shape::Mask(_)))
    }

    /// This clip narrowed by a rectangle of whole pixels, each of which shows completely: both
    /// oracles clip so (`PDFium`'s `SetClip_PathFill`, measured in `MuPDF` too, 2026-12-21), and
    /// blending the edge pixels instead would leave a seam wherever two clipped pieces meet.
    /// No mask is needed unless this clip has one.
    pub(crate) fn intersect_box(
        &self,
        width: u32,
        height: u32,
        area: PixelBox,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let bounds = self.bounds().map_or(area, |b| b.intersect(&area));
        if self.shows_fully() {
            return Ok(Self { shape: Some(Shape::Rect(bounds)), outline: None });
        }
        self.intersect_spans(width, height, &Spans::covering(&bounds), budget)
    }

    pub(crate) fn intersect_spans(
        &self,
        width: u32,
        height: u32,
        spans: &Spans,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        self.intersect_with(width, height, spans, 1, budget, |_, _, alpha| alpha)
    }

    /// This clip narrowed by the opacities of an image: `sample` as [`Pixmap::paint_image`] takes
    /// it.
    pub(crate) fn intersect_samples(
        &self,
        width: u32,
        height: u32,
        spans: &Spans,
        budget: &mut Budget,
        mut sample: impl FnMut(i32, i32) -> Texel,
    ) -> Result<Self, Exhausted> {
        self.intersect_with(width, height, spans, IMAGE_PIXEL_COST, budget, |x, y, alpha| {
            mul(alpha, sample(x, y).opacity)
        })
    }

    /// This clip narrowed by `spans`, how much of each pixel shows given by `shown` from its place
    /// and its span's coverage; `cost` units a pixel.
    fn intersect_with(
        &self,
        width: u32,
        height: u32,
        spans: &Spans,
        cost: u64,
        budget: &mut Budget,
        mut shown: impl FnMut(i32, i32, u8) -> u8,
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
            return Ok(Self { shape: Some(Shape::Mask(Rc::new(mask))), outline: None });
        }
        let w = usize::try_from(bounds.x1.saturating_sub(bounds.x0)).unwrap_or(0);
        let h = usize::try_from(bounds.y1.saturating_sub(bounds.y0)).unwrap_or(0);
        let area = w.saturating_mul(h);
        budget.spend(u64::try_from(area).unwrap_or(u64::MAX).saturating_mul(cost))?;
        let mut data = Vec::new();
        if data.try_reserve_exact(area).is_err() {
            return Err(Exhausted);
        }
        data.resize(area, 0);
        let mut mask = Mask { bounds, data };
        for s in &spans.spans {
            write_span(&mut mask, s, self, &mut shown);
        }
        Ok(Self { shape: Some(Shape::Mask(Rc::new(mask))), outline: None })
    }
}

fn write_span(mask: &mut Mask, s: &Span, old: &Clip, shown: &mut impl FnMut(i32, i32, u8) -> u8) {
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
        *v = mul(shown(x, s.y, s.alpha), old.coverage(x, s.y));
        x = x.saturating_add(1);
    }
}
