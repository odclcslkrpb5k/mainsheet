//! Brushes (ECMA-388 §13 and §18.3, §18.7): a colour and an opacity for every place, asked at the middle of each pixel.
//! So nothing drifts and nothing leaves a seam, however a brush is repeated or turned.
//!
//! PDF's shadings and patterns are not these ([`crate::paint_shaded`]): they follow other rules.

use crate::canvas::Texel;
use crate::coverage::{PixelBox, Spans};
use crate::flatten::fill_edges;
use crate::geom::{Point, Transform};
use crate::layer::Area;
use crate::nib::{Nib, Stretch, nib_edges};
use crate::num::{f, floor_i32, narrow, unit_to_u8};
use crate::path::{Path, Segment};
use crate::{Budget, Clip, Exhausted, FillRule, Ink, Pixmap};

/// What is painted.
#[derive(Debug, Clone, Copy)]
pub enum Within<'p> {
    /// The inside of a path.
    Fill { path: &'p Path, ctm: &'p Transform, rule: FillRule },
    /// Along paths.
    Stroke { parts: &'p [Stretch<'p>], ctm: &'p Transform, nib: &'p Nib },
    /// Both as one shape, by the non-zero rule: letters are made bolder so. The path's outer outlines must run clockwise
    /// ([`Path::clockwise`]), as the pieces of strokes do.
    Both { path: &'p Path, ctm: &'p Transform, nib: &'p Nib },
}

impl Within<'_> {
    /// The pixels that painting this through `clip` could touch, by the corners of its paths; `None` if there are none.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn area(
        &self,
        pixmap: &Pixmap,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<Option<Area>, Exhausted> {
        let (mut least, mut most) = (
            Point::new(f64::INFINITY, f64::INFINITY),
            Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        let mut add = |path: &Path, ctm: &Transform| -> Result<(), Exhausted> {
            budget.spend_usize(path.len())?;
            for segment in path.segments() {
                let points: &[Point] = match segment {
                    Segment::MoveTo(p) | Segment::LineTo(p) => &[*p],
                    Segment::CurveTo(a, b, p) => &[*a, *b, *p],
                    Segment::Close => &[],
                };
                for p in points.iter().map(|p| ctm.apply(*p)) {
                    least = Point::new(least.x.min(p.x), least.y.min(p.y));
                    most = Point::new(most.x.max(p.x), most.y.max(p.y));
                }
            }
            Ok(())
        };
        let margin = match self {
            Self::Fill { path, ctm, .. } => {
                add(path, ctm)?;
                0.0
            }
            Self::Stroke { parts, ctm, nib } => {
                parts.iter().try_for_each(|part| add(part.path, ctm))?;
                nib.reach(ctm)
            }
            Self::Both { path, ctm, nib } => {
                add(path, ctm)?;
                nib.reach(ctm)
            }
        };
        let all = clip.bounds().map_or(pixmap.area(), |b| b.intersect(&pixmap.area()));
        let own = PixelBox {
            x0: floor_i32(least.x - margin),
            y0: floor_i32(least.y - margin),
            x1: floor_i32(most.x + margin).saturating_add(1),
            y1: floor_i32(most.y + margin).saturating_add(1),
        };
        let b = own.intersect(&all);
        let side = |from: i32, to: i32| u32::try_from(to.saturating_sub(from)).unwrap_or(0);
        let area = Area { x: b.x0, y: b.y0, width: side(b.x0, b.x1), height: side(b.y0, b.y1) };
        Ok((area.width > 0 && area.height > 0).then_some(area))
    }

    pub(crate) fn spans(
        &self,
        pixmap: &Pixmap,
        clip: &Clip,
        budget: &mut Budget,
    ) -> Result<Spans, Exhausted> {
        let mut raster = pixmap.rasterizer(clip);
        let rule = match self {
            Self::Fill { path, ctm, rule } => {
                fill_edges(path, ctm, &mut raster, budget)?;
                *rule
            }
            Self::Stroke { parts, ctm, nib } => {
                nib_edges(parts, ctm, nib, &mut raster, budget)?;
                FillRule::NonZero
            }
            Self::Both { path, ctm, nib } => {
                fill_edges(path, ctm, &mut raster, budget)?;
                let whole = [Stretch { path, starts: true, ends: true }];
                nib_edges(&whole, ctm, nib, &mut raster, budget)?;
                FillRule::NonZero
            }
        };
        raster.sweep(rule, budget)
    }
}

/// How a gradient goes on past its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spread {
    #[default]
    Pad,
    Reflect,
    Repeat,
}

/// Red, green, blue and opacity, each 0 to 1, the colours not multiplied by the opacity.
pub type Channels = [f64; 4];

/// The line, or the ellipses, along which a gradient changes, in the brush's own space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Along {
    Line { start: Point, end: Point },
    Ellipse { centre: Point, origin: Point, radii: Point },
}

/// A gradient.
#[derive(Debug, Clone)]
pub struct Gradient {
    along: Along,
    spread: Spread,
    /// From 0 to 1, in order. At least two.
    stops: Vec<(f64, Channels)>,
    /// Whether the stops' colours are in linear light.
    is_linear: bool,
}

/// Units of work for a pixel of a gradient, and more for each time its stops are halved to find the two about it, and
/// for a colour that has to be brought back from linear light.
const GRADIENT_COST: u64 = 12;
const HALVING_COST: u64 = 2;
const LINEAR_COST: u64 = 60;

/// `value` of sRGB in linear light (IEC 61966-2-1), both 0 to 1.
fn to_linear(value: f64) -> f64 {
    if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(value: f64) -> f64 {
    if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

/// The colour a part of the way from one to another.
fn mixed(from: Channels, to: Channels, part: f64) -> Channels {
    let mut out = from;
    for (value, to) in out.iter_mut().zip(to) {
        *value += (to - *value) * part;
    }
    out
}

/// The stops as they count (§18.3.1.1): in order, of several at one place the first and the last, and one at 0 and at 1.
fn prepared(mut stops: Vec<(f64, Channels)>) -> Vec<(f64, Channels)> {
    // (Stable: those at one place stay as they were written.)
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kept: Vec<(f64, Channels)> = Vec::new();
    for stop in stops {
        if let [.., before, last] = kept.as_mut_slice()
            && before.0.total_cmp(&stop.0).is_eq()
            && last.0.total_cmp(&stop.0).is_eq()
        {
            *last = stop;
        } else {
            kept.push(stop);
        }
    }
    let at = |place: f64| {
        let below = kept.iter().rev().find(|stop| stop.0 < place);
        let above = kept.iter().find(|stop| stop.0 > place);
        match (below, above) {
            (Some(a), Some(b)) => mixed(a.1, b.1, (place - a.0) / (b.0 - a.0)),
            (Some(one), None) | (None, Some(one)) => one.1,
            (None, None) => [0.0; 4],
        }
    };
    let has = |place: f64| kept.iter().any(|stop| stop.0.total_cmp(&place).is_eq());
    let first = (!has(0.0)).then(|| (0.0, at(0.0)));
    let last = (!has(1.0)).then(|| (1.0, at(1.0)));
    let within = kept.iter().copied().filter(|stop| (0.0..=1.0).contains(&stop.0));
    first.into_iter().chain(within).chain(last).collect()
}

impl Gradient {
    /// A gradient with these stops, their places from 0 to 1 or beyond, and their colours in sRGB; between them they
    /// are mixed there or, if `is_linear`, in linear light.
    #[must_use]
    pub fn new(along: Along, spread: Spread, stops: &[(f64, Channels)], is_linear: bool) -> Self {
        let light = |[red, green, blue, opacity]: Channels| {
            if is_linear {
                [to_linear(red), to_linear(green), to_linear(blue), opacity]
            } else {
                [red, green, blue, opacity]
            }
        };
        let finite = stops.iter().filter(|stop| stop.0.is_finite());
        // (Zero has two signs, and an order.)
        let stops = finite.map(|&(place, colour)| (place + 0.0, light(colour))).collect();
        Self { along, spread, stops: prepared(stops), is_linear }
    }

    /// How far along the gradient a place is; `None` for one that no ellipse reaches (§18.3.3).
    fn place(&self, p: Point) -> Option<f64> {
        match self.along {
            Along::Line { start, end } => {
                let way = end - start;
                let length = way.dot(way);
                // One without length is past its end everywhere.
                Some(if length > 0.0 { (p - start).dot(way) / length } else { 1.0 })
            }
            Along::Ellipse { centre, origin, radii } => {
                if radii.x <= 0.0 || radii.y <= 0.0 {
                    return None;
                }
                // Where every ellipse is a circle: that of size s has its middle at s·d and a radius of s. The smallest that
                // holds p is the least s that is not negative with |p − s·d| = s.
                let scaled = |v: Point| Point::new(v.x / radii.x, v.y / radii.y);
                let (p, d) = (scaled(p - origin), scaled(centre - origin));
                let (across, far) = (p.dot(d), p.dot(p));
                if far <= 0.0 {
                    return Some(0.0);
                }
                let inside = across * across + (1.0 - d.dot(d)) * far;
                let below = across + inside.max(0.0).sqrt();
                (inside >= 0.0 && below > 0.0).then(|| far / below)
            }
        }
    }

    /// The colour at a place along the gradient, which is 0 to 1.
    fn colour(&self, place: f64) -> Channels {
        // The first stop past it, and the one before that: at a place with two stops the second counts.
        let after = self.stops.partition_point(|stop| stop.0 <= place).max(1);
        let before = self.stops.get(after.saturating_sub(1)).copied().unwrap_or_default();
        let Some(next) = self.stops.get(after).copied() else { return before.1 };
        let part = (place - before.0) / (next.0 - before.0);
        mixed(before.1, next.1, if part.is_finite() { part.clamp(0.0, 1.0) } else { 0.0 })
    }

    fn at(&self, p: Point) -> Texel {
        let place = self.place(p);
        let colour = match (self.spread, place) {
            // Before the first of two stops at 0 it is that one's colour, and not the second's.
            (Spread::Pad, Some(place)) if place < 0.0 => self.end(false),
            (Spread::Pad, Some(place)) if place > 1.0 => self.end(true),
            (Spread::Pad, Some(place)) => self.colour(place),
            (Spread::Repeat, Some(place)) => self.colour(place - place.floor()),
            (Spread::Reflect, Some(place)) => {
                self.colour((place - 2.0 * (place / 2.0 + 0.5).floor()).abs())
            }
            (Spread::Reflect, None) => self.end(false),
            (Spread::Pad | Spread::Repeat, None) => self.end(true),
        };
        let [red, green, blue, opacity] = colour;
        let shown = |value: f64| {
            unit_to_u8(narrow(if self.is_linear { from_linear(value) } else { value }))
        };
        Texel::solid([shown(red), shown(green), shown(blue)], unit_to_u8(narrow(opacity)))
    }

    /// The colour of the first stop, or of the last.
    fn end(&self, is_last: bool) -> Channels {
        let stop = if is_last { self.stops.last() } else { self.stops.first() };
        stop.map_or([0.0; 4], |stop| stop.1)
    }

    fn cost(&self) -> u64 {
        let halvings = u64::from(usize::BITS.saturating_sub(self.stops.len().leading_zeros()));
        let linear = if self.is_linear { LINEAR_COST } else { 0 };
        GRADIENT_COST.saturating_add(halvings.saturating_mul(HALVING_COST)).saturating_add(linear)
    }
}

/// How a tile is repeated (§13.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    /// Not at all.
    #[default]
    None,
    /// As it is.
    Tile,
    /// Every other one mirrored: across, down, or both.
    Flip { across: bool, down: bool },
}

/// A picture to paint with: red, green, blue and opacity, the colours multiplied by it.
#[derive(Debug, Clone)]
pub struct Picture {
    width: u32,
    height: u32,
    data: Vec<[u8; 4]>,
}

impl Picture {
    /// A picture of these rows; `None` if they are not as many as it has pixels, or it has none.
    #[must_use]
    pub fn new(width: u32, height: u32, data: Vec<[u8; 4]>) -> Option<Self> {
        let count = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        (count > 0 && count == data.len()).then_some(Self { width, height, data })
    }

    /// What was painted on a pixmap; `None` if there is no memory for it.
    #[must_use]
    pub fn of(pixmap: &Pixmap) -> Option<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(pixmap.data().len() / 3).ok()?;
        let opacity = pixmap.opacity();
        for (i, &[red, green, blue]) in pixmap.data().as_chunks::<3>().0.iter().enumerate() {
            let opacity = opacity.map_or(u8::MAX, |all| all.get(i).copied().unwrap_or(0));
            data.push([red, green, blue, opacity]);
        }
        Self::new(pixmap.width(), pixmap.height(), data)
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The picture at half its size, each pixel the average of four. Of an odd side the last pixel goes past the edge by
    /// half, so that half a place is half that place exactly.
    fn halved(&self) -> Option<Self> {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut data = Vec::new();
        let across = usize::try_from(self.width).ok()?;
        data.try_reserve_exact(self.data.len().div_ceil(4).saturating_add(across)).ok()?;
        for rows in self.data.chunks(across.saturating_mul(2)) {
            let (upper, lower) = rows.split_at_checked(across)?;
            let lower = if lower.is_empty() { upper } else { lower };
            for (above, below) in upper.chunks(2).zip(lower.chunks(2)) {
                let mut sums = [0u32; 4];
                let mut count = 0u32;
                for pixel in above.iter().chain(below) {
                    for (sum, value) in sums.iter_mut().zip(pixel) {
                        *sum = sum.saturating_add(u32::from(*value));
                    }
                    count = count.saturating_add(1);
                }
                let half = count / 2;
                data.push(sums.map(|sum| {
                    let mean = sum.saturating_add(half).checked_div(count).unwrap_or(0);
                    u8::try_from(mean).unwrap_or(u8::MAX)
                }));
            }
        }
        Self::new(width, height, data)
    }

    fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        let at = || {
            let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
            self.data
                .get(y.checked_mul(usize::try_from(self.width).ok()?)?.checked_add(x)?)
                .copied()
        };
        at().unwrap_or_default()
    }
}

/// A picture as a brush: a part of it, the viewbox, fills a place, the viewport, and that is repeated (§13.4).
#[derive(Debug, Clone)]
pub struct Tiles<'p> {
    picture: &'p Picture,
    /// Made smaller, where that is needed.
    smaller: Option<Picture>,
    /// Left, top, width and height; the first in pixels of the picture as it is used.
    viewbox: [f64; 4],
    viewport: [f64; 4],
    repeat: Repeat,
    /// The picture is one whole tile, and what is past its edge is its other side; else it ends at its edge.
    is_whole: bool,
    /// Samples along each side of a pixel.
    samples: u32,
}

/// Units of work for each sample of a picture: four pixels read and mixed.
const SAMPLE_COST: u64 = 12;
/// Units of work for each pixel of a picture that is made smaller, all halvings together.
const HALVE_COST: u64 = 4;
/// How many times as fine as the page a drawing may be made, along each side: then each of its pixels counts, and none is
/// averaged with others first.
const FINE: f64 = 2.0;
/// The most that a pixel of the page may take in along each side of what a picture was made smaller to. (More only where
/// one side is made far smaller than the other.)
const MAX_SAMPLES: u32 = 8;

impl<'p> Tiles<'p> {
    /// A brush of `picture`, whose `viewbox` is in its own pixels. `to_device` takes the brush's space to the device's: by
    /// it is known how much smaller the picture is needed. `is_whole` says that the picture is a tile by itself, as a
    /// drawing is that was made for this brush.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn new(
        picture: &'p Picture,
        viewbox: [f64; 4],
        viewport: [f64; 4],
        (repeat, is_whole): (Repeat, bool),
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let mut tiles =
            Self { picture, smaller: None, viewbox, viewport, repeat, is_whole, samples: 1 };
        let Some(back) = to_device.invert() else { return Ok(tiles) };
        let [_, _, width, height] = viewbox;
        let [_, _, wide, high] = viewport;
        // How far one pixel of the device goes in the picture, along either side of the pixel.
        let (across, down) = (width / wide, height / high);
        let step =
            (back.a * across).hypot(back.b * down).max((back.c * across).hypot(back.d * down));
        let mut left = step;
        // A drawing that was made twice as fine for its edges' sake is looked at as it is.
        let enough = if is_whole { FINE + 1.0 } else { 2.0 };
        if left >= enough {
            budget.spend_usize(picture.data.len())?;
            budget.spend(
                u64::try_from(picture.data.len()).unwrap_or(u64::MAX).saturating_mul(HALVE_COST),
            )?;
        }
        while left >= enough {
            let now = tiles.smaller.as_ref().unwrap_or(picture);
            if now.size() == (1, 1) {
                break;
            }
            let Some(half) = now.halved() else { return Err(Exhausted) };
            tiles.smaller = Some(half);
            tiles.viewbox = tiles.viewbox.map(|side| side / 2.0);
            left /= 2.0;
        }
        tiles.samples = crate::num::ceil_u32(left - 0.01).clamp(1, MAX_SAMPLES);
        Ok(tiles)
    }

    /// The picture's colour at a place of the brush, multiplied by its opacity, 0 to 255.
    #[expect(
        clippy::many_single_char_names,
        reason = "x and y in the picture, u and v in the tile"
    )]
    fn at(&self, p: Point) -> [f32; 4] {
        let [left, top, wide, high] = self.viewport;
        let (u, v) = ((p.x - left) / wide, (p.y - top) / high);
        let (tile_u, tile_v) = (u.floor(), v.floor());
        let (mut u, mut v) = (u - tile_u, v - tile_v);
        let is_odd = |tile: f64| (tile / 2.0).fract().abs() > 0.25;
        match self.repeat {
            Repeat::None if tile_u != 0.0 || tile_v != 0.0 => return [0.0; 4],
            Repeat::None | Repeat::Tile => {}
            Repeat::Flip { across, down } => {
                if across && is_odd(tile_u) {
                    u = 1.0 - u;
                }
                if down && is_odd(tile_v) {
                    v = 1.0 - v;
                }
            }
        }
        let picture = self.smaller.as_ref().unwrap_or(self.picture);
        let [x, y, width, height] = self.viewbox;
        let (x, y) = (x + u * width - 0.5, y + v * height - 0.5);
        let (sides_x, sides_y) = (f(int(picture.width)), f(int(picture.height)));
        // Past its edge by more than a part of a pixel there is no picture.
        let is_on =
            (-0.501..sides_x - 0.499).contains(&x) && (-0.501..sides_y - 0.499).contains(&y);
        if !(self.is_whole || is_on) {
            return [0.0; 4];
        }
        let (column, row) = (floor_i32(x), floor_i32(y));
        let (part_x, part_y) = (narrow(x - f(column)), narrow(y - f(row)));
        let wraps = self.is_whole && self.repeat == Repeat::Tile;
        let kept = |at: i32, side: u32| {
            if wraps {
                at.rem_euclid(int(side).max(1))
            } else {
                at.clamp(0, int(side).saturating_sub(1))
            }
        };
        let pixel = |right: i32, below: i32| {
            let x = kept(column.saturating_add(right), picture.width);
            let y = kept(row.saturating_add(below), picture.height);
            picture.pixel(x, y).map(f32::from)
        };
        let mix = |a: [f32; 4], b: [f32; 4], part: f32| {
            let mut out = a;
            for (value, to) in out.iter_mut().zip(b) {
                *value += (to - *value) * part;
            }
            out
        };
        mix(mix(pixel(0, 0), pixel(1, 0), part_x), mix(pixel(0, 1), pixel(1, 1), part_x), part_y)
    }

    /// The colour of a pixel of the device, whose middle is `x`, `y`.
    fn texel(&self, x: f64, y: f64, back: &Transform) -> Texel {
        let count = f64::from(self.samples);
        let mut sums = [0.0f32; 4];
        for j in 0..self.samples {
            for i in 0..self.samples {
                let part = |i: u32| (f64::from(i) + 0.5) / count - 0.5;
                let found = self.at(back.apply(Point::new(x + part(i), y + part(j))));
                for (sum, value) in sums.iter_mut().zip(found) {
                    *sum += value;
                }
            }
        }
        let all = narrow(count * count);
        let [red, green, blue, opacity] = sums.map(|sum| sum / all);
        if opacity <= 0.0 {
            return Texel::default();
        }
        let whole = |value: f32| unit_to_u8(value / opacity);
        Texel::solid([whole(red), whole(green), whole(blue)], unit_to_u8(opacity / 255.0))
    }
}

/// A side of a picture; none is longer.
fn int(side: u32) -> i32 {
    i32::try_from(side).unwrap_or(i32::MAX)
}

/// A brush.
#[derive(Debug, Clone, Copy)]
pub enum Brush<'b> {
    Plain(crate::Rgb),
    Gradient(&'b Gradient),
    Tiles(&'b Tiles<'b>),
}

impl Clip {
    /// This clip narrowed by a shape on `pixmap`.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn intersect_within(
        &self,
        pixmap: &Pixmap,
        within: &Within<'_>,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let spans = within.spans(pixmap, self, budget)?;
        let (width, height) = pixmap.reach();
        self.intersect_spans(width, height, &spans, budget)
    }
}

/// Paints `within`, seen through `clip` in `ink`, with a brush whose own space `to_device` takes to the device's.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn paint_with(
    pixmap: &mut Pixmap,
    within: &Within<'_>,
    (brush, to_device): (Brush<'_>, &Transform),
    ink: Ink,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let spans = within.spans(pixmap, clip, budget)?;
    if let Brush::Plain(colour) = brush {
        return pixmap.paint(&spans, &crate::Paint { colour, ink, clip }, budget);
    }
    // A brush that is pressed flat paints nothing.
    let Some(back) = to_device.invert() else { return Ok(()) };
    let middle = |x: i32, y: i32| (f(x) + 0.5, f(y) + 0.5);
    match brush {
        Brush::Plain(_) => Ok(()),
        Brush::Gradient(gradient) => {
            pixmap.paint_image(&spans, ink, clip, gradient.cost(), budget, |x, y| {
                let (x, y) = middle(x, y);
                gradient.at(back.apply(Point::new(x, y)))
            })
        }
        Brush::Tiles(tiles) => {
            let samples = u64::from(tiles.samples);
            let cost = samples.saturating_mul(samples).saturating_mul(SAMPLE_COST);
            pixmap.paint_image(&spans, ink, clip, cost, budget, |x, y| {
                let (x, y) = middle(x, y);
                tiles.texel(x, y, &back)
            })
        }
    }
}
