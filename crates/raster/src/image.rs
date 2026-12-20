//! Painting a sampled image (ISO 32000-2 §8.9.4): the unit square, placed by a transform,
//! filled with the colour of the image pixel under each device pixel's centre.
//!
//! An image whose sides stay parallel to the device's axes is first fitted outward to whole
//! device pixels, as `MuPDF` does (`fz_gridfit_matrix`): its edges are then sharp, and images
//! laid side by side leave no seams. Any other image has anti-aliased edges, by exact area.

use crate::coverage::{PixelBox, Rasterizer};
use crate::num::u32_to_i32;
use crate::{Budget, Clip, Exhausted, FillRule, Path, Pixmap, Point, Transform, flatten};

/// How far a placed edge may lie past a pixel boundary and still be taken as on it, in device
/// pixels: `MuPDF`'s `MY_EPSILON` in `fz_gridfit_matrix`.
const GRIDFIT_SLACK: f64 = 0.001;
/// A device pixel centre this close to a boundary between two image pixels takes the one
/// before it, as both oracles do: far below any position that is not exactly on the boundary,
/// far above the rounding of the inverse transform.
const TIE: f64 = 1e-9;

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
    let device =
        PixelBox { x0: 0, y0: 0, x1: u32_to_i32(pixmap.width()), y1: u32_to_i32(pixmap.height()) };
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

/// Paints `image` into the unit square placed by `place` (already gridfitted): `tile` maps the
/// image's pixel coordinates (x right, y down, one unit a pixel) into the unit square. Each
/// device pixel shows the image pixel under its centre, at the image's opacity times `alpha`,
/// through `clip`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn draw_image(
    pixmap: &mut Pixmap,
    image: &Image<'_>,
    place: &Transform,
    tile: &Transform,
    alpha: f64,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let Some(to_image) = tile.then(place).invert() else { return Ok(()) };
    let (Ok(width), Ok(height)) = (usize::try_from(image.width), usize::try_from(image.height))
    else {
        return Ok(());
    };
    let pixels = (image.rgba.len() >> 2).checked_div(width).unwrap_or(0);
    if width == 0 || height == 0 || pixels < height {
        return Ok(());
    }
    let mut square = Path::new();
    square.rect(0.0, 0.0, 1.0, 1.0);
    let mut raster = Rasterizer::new(pixmap.width(), pixmap.height(), clip.bounds());
    flatten::fill_edges(&square, place, &mut raster, budget)?;
    let spans = raster.sweep(FillRule::NonZero, budget)?;
    let last = |v: f64, n: usize| index(v).min(n.saturating_sub(1));
    pixmap.paint_image(&spans, alpha, clip, budget, |x, y| {
        let centre = to_image.apply(Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
        let at = last(centre.y, height).saturating_mul(width).saturating_add(last(centre.x, width));
        let at = at.saturating_mul(4);
        match image.rgba.get(at..at.saturating_add(4)) {
            Some(&[red, green, blue, opacity]) => ([red, green, blue], opacity),
            _ => ([0, 0, 0], 0),
        }
    })
}

/// `v` floored to an index, exact ties going down ([`TIE`]): negative and NaN to 0, beyond
/// `usize` to its largest.
fn index(v: f64) -> usize {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates (negative to 0) and maps NaN to 0, which is the intent"
    )]
    let i = (v - TIE).floor() as usize;
    i
}
