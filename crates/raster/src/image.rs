//! Painting a sampled image (ISO 32000-2 §8.9.4): the unit square, placed by a transform,
//! filled with the colour of the image pixel under each device pixel's centre.
//!
//! An image whose sides stay parallel to the device's axes is first fitted outward to whole
//! device pixels, as `MuPDF` does (`fz_gridfit_matrix`): its edges are then sharp, and images
//! laid side by side leave no seams. Any other image has anti-aliased edges, by exact area.

use crate::canvas::Texel;
use crate::coverage::{Rasterizer, Spans};
use crate::num::floor_i32;
use crate::{Budget, Clip, Exhausted, FillRule, Ink, Path, Pixmap, Point, Transform, flatten};

/// How far a placed edge may lie past a pixel boundary and still be taken as on it, in device
/// pixels: `MuPDF`'s `MY_EPSILON` in `fz_gridfit_matrix`.
const GRIDFIT_SLACK: f64 = 0.001;

/// Image pixels, four bytes each (red, green, blue, opacity, not premultiplied), rows top to
/// bottom. The colour of a pixel with opacity 0 is never used.
#[derive(Debug, Clone, Copy)]
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// `place` fitted outward to whole device pixels if the unit square's sides stay parallel to
/// the device's axes under it; otherwise `place` unchanged.
#[must_use]
pub fn gridfit(place: &Transform) -> Transform {
    let mut m = *place;
    if !m.is_finite() {
        return m;
    }
    if m.b == 0.0 && m.c == 0.0 {
        (m.a, m.e) = fit(m.a, m.e);
        (m.d, m.f) = fit(m.d, m.f);
    } else if m.a == 0.0 && m.d == 0.0 {
        (m.c, m.e) = fit(m.c, m.e);
        (m.b, m.f) = fit(m.b, m.f);
    }
    m
}

/// One axis of [`gridfit`]: the extent from `origin` to `origin + len` grown outward to whole
/// pixels, as a new length and origin (keeping the sign of `len`, so the image is not
/// mirrored).
fn fit(len: f64, origin: f64) -> (f64, f64) {
    let (lo, hi) = if len >= 0.0 { (origin, origin + len) } else { (origin + len, origin) };
    let lo = (lo + GRIDFIT_SLACK).floor();
    let hi = (hi - GRIDFIT_SLACK).ceil().max(lo + 1.0);
    if len >= 0.0 { (hi - lo, lo) } else { (lo - hi, hi) }
}

/// The part of the unit square that can show on `pixmap` through `clip` when placed by `place`
/// (already gridfitted), as `[u0, v0, u1, v1]` in unit-square coordinates; `None` if none can.
/// It may be a little larger than what shows, never smaller.
#[must_use]
pub fn visible_unit(pixmap: &Pixmap, clip: &Clip, place: &Transform) -> Option<[f64; 4]> {
    let device = pixmap.area();
    let visible = clip.bounds().map_or(device, |c| c.intersect(&device));
    if visible.is_empty() {
        return None;
    }
    let inverse = place.invert()?;
    let corners = [
        (visible.x0, visible.y0),
        (visible.x1, visible.y0),
        (visible.x0, visible.y1),
        (visible.x1, visible.y1),
    ]
    .map(|(x, y)| inverse.apply(Point::new(f64::from(x), f64::from(y))));
    let fold = |f: fn(f64, f64) -> f64, start: f64, pick: fn(&Point) -> f64| {
        corners.iter().map(pick).fold(start, f)
    };
    let u0 = fold(f64::min, f64::INFINITY, |p| p.x).max(0.0);
    let v0 = fold(f64::min, f64::INFINITY, |p| p.y).max(0.0);
    let u1 = fold(f64::max, f64::NEG_INFINITY, |p| p.x).min(1.0);
    let v1 = fold(f64::max, f64::NEG_INFINITY, |p| p.y).min(1.0);
    (u0 < u1 && v0 < v1).then_some([u0, v0, u1, v1])
}

/// Fraction bits of the fixed-point sample positions when smoothing: `MuPDF`'s `PREC`
/// (draw-affine.c), whose truncations are copied exactly so that smoothed pixels match.
const PREC: u32 = 14;
/// One sample in fixed point, and half of one.
const ONE: i64 = 1 << PREC;
const HALF: i64 = 1 << (PREC - 1);
/// How far an image may be enlarged and still be smoothed, unless it asks for interpolation
/// (`/Interpolate`): `MuPDF`'s rule (draw-affine.c, `fz_paint_image_imp`), which `PDFium`
/// agrees with to within a level on 0.03% of pixels (measured 2026-12-20): beyond it, samples
/// are drawn as blocks.
const MAX_SMOOTHED_MAGNIFICATION: f64 = 2.0;

/// Whether an image whose full width and height are `size` tile pixels is smoothed when placed
/// by `place`: when it is enlarged or turned, and not enlarged beyond
/// [`MAX_SMOOTHED_MAGNIFICATION`] (unless `interpolate`).
fn smoothed(place: &Transform, size: (f64, f64), interpolate: bool) -> bool {
    let rectilinear = (place.b == 0.0 && place.c == 0.0) || (place.a == 0.0 && place.d == 0.0);
    let (mx, my) = (place.a.hypot(place.b) / size.0, place.c.hypot(place.d) / size.1);
    let wanted = !rectilinear || mx > 1.0 || my > 1.0;
    let too_large = mx > MAX_SMOOTHED_MAGNIFICATION || my > MAX_SMOOTHED_MAGNIFICATION;
    wanted && (interpolate || !too_large)
}

/// `a` to `b` by `f` (in 1/[`ONE`]), truncated as `MuPDF`'s `lerp`.
fn lerp(a: i64, b: i64, f: i64) -> i64 {
    a.saturating_add(b.saturating_sub(a).saturating_mul(f) >> PREC)
}

/// An image and where it goes: into the unit square placed by `place` (already gridfitted).
///
/// Each device pixel shows the image pixel under its centre, or a bilinear blend of the four
/// nearest when the image is smoothed (see [`smoothed`]).
#[derive(Debug, Clone, Copy)]
pub struct PlacedImage<'a> {
    pub image: Image<'a>,
    pub place: Transform,
    /// Maps the image's pixel coordinates (x right, y down, one unit a pixel) into the unit square.
    pub tile: Transform,
    /// The whole image's size in those pixels: a tile may hold only part of it.
    pub full: (f64, f64),
    /// The image's `/Interpolate`.
    pub interpolate: bool,
    /// Whether its opacity is its shape, as a stencil's or an explicit mask's is; a soft mask's is
    /// not (§11.6.5.2).
    pub shaped: bool,
    /// The page's top left in device pixels (a viewport's are offset from it).
    pub origin: (i32, i32),
}

/// Paints `image` in `ink`, through `clip`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn draw_image(
    pixmap: &mut Pixmap,
    image: &PlacedImage<'_>,
    ink: Ink,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let (width, height) = pixmap.reach();
    let Some(spans) = image.spans(width, height, clip, budget)? else {
        return Ok(());
    };
    let Some(sample) = image.sampler(clip) else { return Ok(()) };
    pixmap.paint_image(&spans, ink, clip, 0, budget, sample)
}

/// `clip` narrowed to where `image` is opaque, on a pixmap the size of `pixmap`: what a stencil
/// lets a pattern paint. An image that cannot be drawn lets nothing through.
///
/// # Errors
/// [`Exhausted`] when the budget runs out.
pub fn clip_to_image(
    pixmap: &Pixmap,
    image: &PlacedImage<'_>,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<Clip, Exhausted> {
    if let Some(outline) = clip.outline() {
        // What the stencil covers, and what of that shows through the soft mask.
        let outline = clip_to_image(pixmap, image, outline, budget)?;
        let seen = narrowed(pixmap, image, clip, budget)?;
        return Ok(seen.outlined_by(&outline));
    }
    narrowed(pixmap, image, clip, budget)
}

/// [`clip_to_image`] for one clip, whatever it was before a soft mask.
fn narrowed(
    pixmap: &Pixmap,
    image: &PlacedImage<'_>,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<Clip, Exhausted> {
    let (width, height) = pixmap.reach();
    let nothing = Spans { spans: Vec::new() };
    let spans = image.spans(width, height, clip, budget)?;
    match (spans, image.sampler(clip)) {
        (Some(spans), Some(sample)) => {
            clip.intersect_samples(width, height, &spans, budget, sample)
        }
        _ => clip.intersect_spans(width, height, &nothing, budget),
    }
}

impl<'a> PlacedImage<'a> {
    /// The pixels the image covers and how much of each, on a pixmap `width × height`; `None` if
    /// it does not have the pixels it says.
    fn spans(
        &self,
        width: u32,
        height: u32,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<Option<Spans>, Exhausted> {
        if self.sides().is_none() {
            return Ok(None);
        }
        let mut square = Path::new();
        square.rect(0.0, 0.0, 1.0, 1.0);
        let mut raster = Rasterizer::new(width, height, clip.bounds());
        flatten::fill_edges(&square, &self.place, &mut raster, budget)?;
        raster.sweep(FillRule::NonZero, budget).map(Some)
    }

    /// The image's width and height, if it has any pixels and all of them.
    fn sides(&self) -> Option<(usize, usize)> {
        let width = usize::try_from(self.image.width).ok()?;
        let height = usize::try_from(self.image.height).ok()?;
        let rows = (self.image.rgba.len() >> 2).checked_div(width)?;
        (height > 0 && rows >= height).then_some((width, height))
    }

    /// The colour and opacity of the image at a device pixel; `None` if it cannot be placed.
    fn sampler(&self, clip: &Clip) -> Option<impl FnMut(i32, i32) -> Texel + use<'a>> {
        let Self { image, place, tile, full, interpolate, shaped, origin } = *self;
        let texel = move |colour: [u8; 3], opacity: u8| Texel {
            colour,
            opacity,
            shape: if shaped { opacity } else { u8::MAX },
        };
        let to_image = tile.then(&place).invert()?;
        let (width, height) = self.sides()?;
        let pixel = move |x: usize, y: usize| {
            let at = y.min(height.saturating_sub(1)).saturating_mul(width);
            let at = at.saturating_add(x.min(width.saturating_sub(1))).saturating_mul(4);
            match image.rgba.get(at..at.saturating_add(4)) {
                Some(&[red, green, blue, opacity]) => [red, green, blue, opacity],
                _ => [0; 4],
            }
        };
        let smooth = smoothed(&place, full, interpolate);
        // MuPDF's sample positions (draw-affine.c, fz_paint_image_imp): the device-to-image
        // transform in 14-bit fixed point, truncated; the position of the first pixel of the
        // image's box (cut to the clip) at its centre, truncated; every other pixel a whole number
        // of truncated steps from it. Its truncations decide which sample a pixel takes, so they
        // are copied exactly.
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .map(|(x, y)| place.apply(Point::new(x, y)));
        let low = |pick: fn(&Point) -> f64| corners.iter().map(pick).fold(f64::INFINITY, f64::min);
        // The box starts where the image does, cut to the page (`origin`, its top left in these
        // device pixels: not the pixmap's, which a viewport moves) and to a rectangular clip, as
        // MuPDF's scissor cuts it; never to what happens to be visible, so a viewport of a page
        // samples exactly as the whole page does.
        let (sx, sy) = clip.rect_start().unwrap_or(origin);
        let x0 = floor_i32(low(|p| p.x)).max(origin.0).max(sx);
        let y0 = floor_i32(low(|p| p.y)).max(origin.1).max(sy);
        let m = &to_image;
        let (fa, fb, fc, fd) = (fixed(m.a), fixed(m.b), fixed(m.c), fixed(m.d));
        let start = |a: f64, c: f64, e: f64| {
            let (x, y) = (f64::from(x0), f64::from(y0));
            fixed(a * x + c * y + e + f64::midpoint(a, c))
        };
        let (u0, v0) = (start(m.a, m.c, m.e), start(m.b, m.d, m.f));
        let (w, h) =
            (i64::try_from(width).unwrap_or(i64::MAX), i64::try_from(height).unwrap_or(i64::MAX));
        Some(move |x: i32, y: i32| {
            let (dx, dy) = (i64::from(x.saturating_sub(x0)), i64::from(y.saturating_sub(y0)));
            let along =
                u0.saturating_add(dx.saturating_mul(fa)).saturating_add(dy.saturating_mul(fc));
            let down =
                v0.saturating_add(dx.saturating_mul(fb)).saturating_add(dy.saturating_mul(fd));
            if !smooth {
                let (ui, vi) = (along >> PREC, down >> PREC);
                if ui < 0 || ui >= w || vi < 0 || vi >= h {
                    return Texel::default();
                }
                let index = |i: i64| usize::try_from(i).unwrap_or(0);
                let [red, green, blue, opacity] = pixel(index(ui), index(vi));
                return texel([red, green, blue], opacity);
            }
            // Bilinear: half a sample back, painted only where the blend lies on the image, the
            // four neighbours clamped to it, colours blended premultiplied by their opacity.
            let (along, down) = (along.saturating_sub(HALF), down.saturating_sub(HALF));
            let (sw, sh) = ((w << PREC).saturating_add(HALF), (h << PREC).saturating_add(HALF));
            if along.saturating_add(HALF) < 0
                || along.saturating_add(ONE) >= sw
                || down.saturating_add(HALF) < 0
                || down.saturating_add(ONE) >= sh
            {
                return Texel::default();
            }
            let (uf, vf) = (along & (ONE - 1), down & (ONE - 1));
            let (ui, vi) = (along >> PREC, down >> PREC);
            let at = |du: i64, dv: i64| {
                let clamp = |i: i64| usize::try_from(i.max(0)).unwrap_or(usize::MAX);
                let [red, green, blue, opacity] =
                    pixel(clamp(ui.saturating_add(du)), clamp(vi.saturating_add(dv)));
                let pre = |c: u8| i64::from(premultiply(c, opacity));
                [pre(red), pre(green), pre(blue), i64::from(opacity)]
            };
            let corners = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
            let mut out = [0i64; 4];
            for (k, o) in out.iter_mut().enumerate() {
                let [tl, tr, bl, br] = corners.map(|s| s.get(k).copied().unwrap_or(0));
                *o = lerp(lerp(tl, tr, uf), lerp(bl, br, uf), vf);
            }
            let [red, green, blue, opacity] = out;
            let opacity = u8::try_from(opacity.clamp(0, 255)).unwrap_or(0);
            let colour = |c: i64| unpremultiply(c, opacity);
            texel([colour(red), colour(green), colour(blue)], opacity)
        })
    }
}

/// `v` in fixed point, truncated toward zero as `MuPDF`'s `(int)` cast does; saturating.
fn fixed(v: f64) -> i64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "float-to-int `as` truncates toward zero and saturates, as MuPDF's cast does"
    )]
    let f = (v * f64::from(1u32 << PREC)) as i64;
    f
}

/// `c` scaled by `a`/255, rounded as `MuPDF`'s `fz_mul255`.
fn premultiply(c: u8, a: u8) -> u8 {
    let x = u32::from(c).saturating_mul(u32::from(a)).saturating_add(128);
    u8::try_from(x.saturating_add(x >> 8) >> 8).unwrap_or(u8::MAX)
}

/// A premultiplied channel back to a colour at opacity `a`.
fn unpremultiply(c: i64, a: u8) -> u8 {
    if a == 0 {
        return 0;
    }
    let c = c.clamp(0, i64::from(a)).saturating_mul(255);
    let rounded = c.saturating_add(i64::from(a >> 1)).checked_div(i64::from(a)).unwrap_or(0);
    u8::try_from(rounded).unwrap_or(u8::MAX)
}
