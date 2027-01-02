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
use crate::num::{f, floor, floor_i32, level_to_u8, narrow, unit_to_u8};
use crate::path::{Path, Segment};
use crate::rows::Rows;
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
        self.between(place).colour(place)
    }

    /// The two stops about a place: the first one past it, and the one before that. At a place with two stops the second
    /// counts.
    fn between(&self, place: f64) -> Step {
        let after = self.stops.partition_point(|stop| stop.0 <= place).max(1);
        let from = self.stops.get(after.saturating_sub(1)).copied().unwrap_or_default();
        let to = self.stops.get(after).copied().unwrap_or((f64::INFINITY, from.1));
        let share = 1.0 / (to.0 - from.0);
        let share = if share.is_finite() { share } else { 0.0 };
        let mut way = to.1;
        for (way, from) in way.iter_mut().zip(from.1) {
            *way = (*way - from) * share;
        }
        Step { start: from.0, end: to.0, from: from.1, way }
    }

    /// The colour and the opacity of all of it together, for where it is pressed flat (§18.1.3).
    #[must_use]
    pub fn average(&self) -> (crate::Rgb, f64) {
        /// Places looked at from its start to its end.
        const PLACES: u8 = 64;
        let mut all = Average::default();
        for i in 0..PLACES {
            let colour = self.colour((f64::from(i) + 0.5) / f64::from(PLACES));
            let [red, green, blue, opacity] = colour;
            let shown = |v: f64| if self.is_linear { from_linear(v) } else { v };
            all.add([shown(red), shown(green), shown(blue)], opacity);
        }
        all.finish()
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

/// The part of a gradient between two stops.
#[derive(Debug, Clone, Copy)]
struct Step {
    /// Where it begins, and where the next one does.
    start: f64,
    end: f64,
    from: Channels,
    /// How far each channel goes for all of the gradient's length.
    way: Channels,
}

impl Step {
    fn holds(&self, place: f64) -> bool {
        self.start <= place && place < self.end
    }

    fn colour(&self, place: f64) -> Channels {
        let part = (place - self.start).max(0.0);
        let [red, green, blue, opacity] = self.from;
        let way = self.way.map(|way| way * part);
        [red + way[0], green + way[1], blue + way[2], opacity + way[3]]
    }
}

/// Linear light to bytes of sRGB.
#[derive(Debug)]
struct Light {
    /// From which light on each byte is the nearest, but for the first.
    from: [f64; 255],
    /// What each channel was last: the next pixel's is mostly the same, or one beside it.
    last: [u8; 3],
}

/// Units of work for making a [`Light`]: a power for each byte.
const LIGHT_COST: u64 = 255 * 20;

impl Light {
    fn new() -> Self {
        let mut from = [0.0; 255];
        for (from, byte) in from.iter_mut().zip(0u8..) {
            *from = to_linear((f64::from(byte) + 0.5) / 255.0);
        }
        Self { from, last: [0; 3] }
    }

    fn bytes(&mut self, light: [f64; 3]) -> [u8; 3] {
        let from = &self.from;
        for (last, light) in self.last.iter_mut().zip(light) {
            let at = usize::from(*last);
            let is_above = at == 0 || from.get(at.saturating_sub(1)).is_some_and(|v| *v <= light);
            let is_below = from.get(at).is_none_or(|v| light < *v);
            if !(is_above && is_below) {
                *last = u8::try_from(from.partition_point(|v| *v <= light)).unwrap_or(u8::MAX);
            }
        }
        self.last
    }
}

/// How far along a gradient the middle of a pixel is.
#[derive(Debug)]
enum Lay {
    /// So much, and so much more for each pixel across and down.
    Line { at: f64, across: f64, down: f64 },
    /// By the ellipses, in the brush's own space, which this takes the device's to.
    Ellipse(Transform),
}

/// A gradient as its pixels are gone through, one after another.
#[derive(Debug)]
struct Going<'g> {
    gradient: &'g Gradient,
    lay: Lay,
    step: Step,
    /// If the colours are in linear light.
    light: Option<Light>,
    /// The colours before its beginning and past its end.
    ends: [Texel; 2],
}

impl<'g> Going<'g> {
    /// `back` takes the device's space to the brush's.
    fn new(gradient: &'g Gradient, back: &Transform) -> Self {
        let place = |x: f64, y: f64| gradient.place(back.apply(Point::new(x + 0.5, y + 0.5)));
        let lay = match gradient.along {
            Along::Line { start, end } => {
                let way = end - start;
                let length = way.dot(way);
                let along = |x: f64, y: f64| {
                    if length > 0.0 { Point::new(x, y).dot(way) / length } else { 0.0 }
                };
                let at = place(0.0, 0.0).unwrap_or(1.0);
                Lay::Line { at, across: along(back.a, back.b), down: along(back.c, back.d) }
            }
            Along::Ellipse { .. } => Lay::Ellipse(*back),
        };
        let light = gradient.is_linear.then(Light::new);
        let ends = [Texel::default(); 2];
        let mut going = Self { gradient, lay, step: gradient.between(0.0), light, ends };
        going.ends = [going.shown(gradient.end(false)), going.shown(gradient.end(true))];
        going
    }

    fn shown(&mut self, [red, green, blue, opacity]: Channels) -> Texel {
        let colour = match &mut self.light {
            Some(light) => light.bytes([red, green, blue]),
            None => [red, green, blue].map(|value| unit_to_u8(narrow(value))),
        };
        Texel::solid(colour, unit_to_u8(narrow(opacity)))
    }

    /// The colour of a pixel of the device.
    fn at(&mut self, x: i32, y: i32) -> Texel {
        let [before, past] = self.ends;
        let place = match &self.lay {
            Lay::Line { at, across, down } => Some(at + across * f(x) + down * f(y)),
            Lay::Ellipse(back) => {
                self.gradient.place(back.apply(Point::new(f(x) + 0.5, f(y) + 0.5)))
            }
        };
        let place = match (self.gradient.spread, place) {
            // Before the first of two stops at 0 it is that one's colour, and not the second's.
            (Spread::Pad, Some(place)) if place < 0.0 => return before,
            (Spread::Pad, Some(place)) if place > 1.0 => return past,
            (Spread::Pad, Some(place)) => place,
            (Spread::Repeat, Some(place)) => place - floor(place),
            (Spread::Reflect, Some(place)) => (place - 2.0 * floor(place / 2.0 + 0.5)).abs(),
            (Spread::Reflect, None) => return before,
            (Spread::Pad | Spread::Repeat, None) => return past,
        };
        if !self.step.holds(place) {
            self.step = self.gradient.between(place);
        }
        let colour = self.step.colour(place);
        self.shown(colour)
    }
}

/// The average of colours, each counted as much as it is opaque.
#[derive(Debug, Default)]
struct Average {
    colours: [f64; 3],
    opacity: f64,
    count: f64,
}

impl Average {
    /// Adds one, all from 0 to 1.
    fn add(&mut self, colour: [f64; 3], opacity: f64) {
        for (sum, value) in self.colours.iter_mut().zip(colour) {
            *sum += value * opacity;
        }
        self.opacity += opacity;
        self.count += 1.0;
    }

    fn finish(self) -> (crate::Rgb, f64) {
        if self.opacity <= 0.0 {
            return (crate::Rgb([0; 3]), 0.0);
        }
        let byte = |sum: f64| unit_to_u8(narrow(sum / self.opacity));
        (crate::Rgb(self.colours.map(byte)), self.opacity / self.count)
    }
}

impl Pixmap {
    /// The colour and the opacity of all of it together.
    #[must_use]
    pub fn average(&self) -> (crate::Rgb, f64) {
        let mut all = Average::default();
        let opacity = self.opacity();
        for (i, pixel) in self.data().as_chunks::<3>().0.iter().enumerate() {
            let opacity = opacity.map_or(u8::MAX, |all| all.get(i).copied().unwrap_or(0));
            all.add(pixel.map(|v| f64::from(v) / 255.0), f64::from(opacity) / 255.0);
        }
        all.finish()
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

/// What the bytes of a pixel of a [`Picture`] are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Samples {
    Grey,
    GreyAlpha,
    Rgb,
    Rgba,
}

impl Samples {
    /// Bytes a pixel.
    #[must_use]
    pub fn count(self) -> usize {
        match self {
            Self::Grey => 1,
            Self::GreyAlpha => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

/// A picture to paint with. Where it has an opacity, the colours are multiplied by it.
#[derive(Debug, Clone)]
pub struct Picture {
    width: u32,
    height: u32,
    samples: Samples,
    data: Vec<u8>,
    /// Itself at half its size, once that was needed.
    smaller: Option<Box<Self>>,
    /// That one was made for another page, and is paid for again when this one needs it.
    owes: bool,
}

/// `value` of 255 parts of `opacity`, rounded.
fn multiplied(value: u8, opacity: u8) -> u8 {
    let product = u32::from(value).saturating_mul(opacity.into()).saturating_add(127);
    u8::try_from(product / 255).unwrap_or(u8::MAX)
}

/// Two rows of pixels of `N` bytes as one of half the length, each pixel the average of four, added to `to`.
fn halve_rows<const N: usize>(upper: &[u8], lower: &[u8], to: &mut Vec<u8>) {
    let (upper, lower) = (upper.as_chunks::<N>().0, lower.as_chunks::<N>().0);
    let ((above, last_above), (below, last_below)) =
        (upper.as_chunks::<2>(), lower.as_chunks::<2>());
    to.extend(above.iter().zip(below).flat_map(|([a, b], [c, d])| {
        let mut four = [0u8; N];
        for ((((to, a), b), c), d) in four.iter_mut().zip(a).zip(b).zip(c).zip(d) {
            // Four bytes and a half fit in 16 bits, and a quarter of them in a byte.
            let sum = [a, b, c, d].into_iter().fold(2u16, |sum, v| sum.wrapping_add(u16::from(*v)));
            *to = u8::try_from(sum / 4).unwrap_or(u8::MAX);
        }
        four
    }));
    for (above, below) in last_above.chunks(2).zip(last_below.chunks(2)) {
        let mut sums = [0u32; N];
        let mut count = 0u32;
        for pixel in above.iter().chain(below) {
            for (sum, value) in sums.iter_mut().zip(pixel) {
                *sum = sum.saturating_add(u32::from(*value));
            }
            count = count.saturating_add(1);
        }
        let half = count / 2;
        to.extend(sums.map(|sum| {
            let mean = sum.saturating_add(half).checked_div(count).unwrap_or(0);
            u8::try_from(mean).unwrap_or(u8::MAX)
        }));
    }
}

impl Picture {
    /// A picture of these rows, whose colours are not yet multiplied by their opacity; `None` if they are not as many bytes
    /// as it should have, or it has no pixels.
    #[must_use]
    pub fn new(width: u32, height: u32, samples: Samples, mut data: Vec<u8>) -> Option<Self> {
        match samples {
            Samples::Grey | Samples::Rgb => {}
            Samples::GreyAlpha => {
                for [grey, opacity] in data.as_chunks_mut::<2>().0 {
                    *grey = multiplied(*grey, *opacity);
                }
            }
            Samples::Rgba => {
                for [red, green, blue, opacity] in data.as_chunks_mut::<4>().0 {
                    if *opacity == u8::MAX {
                        continue;
                    }
                    for colour in [red, green, blue] {
                        *colour = multiplied(*colour, *opacity);
                    }
                }
            }
        }
        Self::ready(width, height, samples, data)
    }

    fn ready(width: u32, height: u32, samples: Samples, data: Vec<u8>) -> Option<Self> {
        let count = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        let is_all = count > 0 && count.checked_mul(samples.count())? == data.len();
        is_all.then_some(Self { width, height, samples, data, smaller: None, owes: false })
    }

    /// What was painted on a pixmap; `None` if there is no memory for it.
    #[must_use]
    pub fn of(pixmap: &Pixmap) -> Option<Self> {
        let mut data = Vec::new();
        let samples = Samples::Rgba;
        data.try_reserve_exact((pixmap.data().len() / 3).checked_mul(samples.count())?).ok()?;
        let opacity = pixmap.opacity();
        for (i, &[red, green, blue]) in pixmap.data().as_chunks::<3>().0.iter().enumerate() {
            let opacity = opacity.map_or(u8::MAX, |all| all.get(i).copied().unwrap_or(0));
            data.extend([red, green, blue, opacity]);
        }
        Self::ready(pixmap.width(), pixmap.height(), samples, data)
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Whether anything may be seen through it.
    #[must_use]
    pub fn has_opacity(&self) -> bool {
        matches!(self.samples, Samples::GreyAlpha | Samples::Rgba)
    }

    /// Has its smaller copies paid for again when they are needed next: so that what a page costs does not hang on the pages before it.
    pub fn owe(&mut self) {
        let mut level = Some(self);
        while let Some(picture) = level {
            picture.owes = picture.smaller.is_some();
            level = picture.smaller.as_deref_mut();
        }
    }

    /// The bytes it takes, with its smaller copies.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let each = std::iter::successors(Some(self), |picture| picture.smaller.as_deref());
        each.fold(0, |sum, picture| sum.saturating_add(picture.data.len()))
    }

    /// The picture at half its size. Of an odd side the last pixel goes past the edge by half, so that half a place is half
    /// that place exactly.
    fn halved(&self) -> Option<Self> {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let count = self.samples.count();
        let side = |side: u32| usize::try_from(side).ok();
        let mut data = Vec::new();
        data.try_reserve_exact(side(width)?.checked_mul(side(height)?)?.checked_mul(count)?)
            .ok()?;
        let across = side(self.width)?.checked_mul(count)?;
        for rows in self.data.chunks(across.saturating_mul(2).max(1)) {
            let (upper, lower) = rows.split_at_checked(across)?;
            let lower = if lower.is_empty() { upper } else { lower };
            match self.samples {
                Samples::Grey => halve_rows::<1>(upper, lower, &mut data),
                Samples::GreyAlpha => halve_rows::<2>(upper, lower, &mut data),
                Samples::Rgb => halve_rows::<3>(upper, lower, &mut data),
                Samples::Rgba => halve_rows::<4>(upper, lower, &mut data),
            }
        }
        Self::ready(width, height, self.samples, data)
    }

    pub(crate) fn samples(&self) -> Samples {
        self.samples
    }

    /// A row of pixels of `N` bytes, as they are said to be; without any if there is no such row.
    pub(crate) fn row<const N: usize>(&self, row: u32) -> &[[u8; N]] {
        let place = || {
            let width = usize::try_from(self.width).ok()?;
            let start = usize::try_from(row).ok()?.checked_mul(width)?;
            self.data.as_chunks::<N>().0.get(start..start.checked_add(width)?)
        };
        place().unwrap_or_default()
    }

    /// Makes the copies that are missing, down to one halved `times` times or a single pixel.
    fn prepare(&mut self, times: u32, budget: &mut Budget) -> Result<(), Exhausted> {
        let mut level = self;
        for _ in 0..times {
            if level.size() == (1, 1) {
                break;
            }
            if level.smaller.is_none() {
                budget.spend_usize(level.data.len().saturating_mul(HALVE_COST))?;
                level.smaller = Some(Box::new(level.halved().ok_or(Exhausted)?));
            } else if std::mem::take(&mut level.owes) {
                budget.spend_usize(level.data.len().saturating_mul(HALVE_COST))?;
            }
            let Some(next) = level.smaller.as_deref_mut() else { break };
            level = next;
        }
        Ok(())
    }
}

/// A picture as a brush: a part of it, the viewbox, fills a place, the viewport, and that is repeated (§13.4).
#[derive(Debug, Clone)]
pub struct Tiles<'p> {
    /// Already made smaller, where that is needed.
    picture: &'p Picture,
    /// Left, top, width and height, in pixels of the picture as it is used.
    viewbox: [f64; 4],
    /// Takes the device's space to the picture's, as if the first tile were all; places are of the pixels' middles.
    to_picture: Transform,
    repeat: Repeat,
    /// The picture is one whole tile, and what is past its edge is its other side; else it ends at its edge.
    is_whole: bool,
    /// Samples of a pixel, across and down.
    samples: (u32, u32),
}

/// Units of work for each sample of a picture: four pixels read and mixed.
const SAMPLE_COST: u64 = 35;
/// Units of work for each byte of a picture that is halved.
const HALVE_COST: usize = 3;
/// How many times as fine as the page a drawing may be made, along each side: then each of its pixels counts, and none is
/// averaged with others first.
const FINE: f64 = 2.0;
/// The most that a pixel of the page may take in along each side of what a picture was made smaller to. (More only where
/// one side is made far smaller than the other.)
const MAX_SAMPLES: u32 = 8;

/// The pixels that a part of a picture has at least along each side, for it to be halved once more.
const FEWEST: f64 = 8.0;

impl<'p> Tiles<'p> {
    /// A brush of `picture`, whose `viewbox` is in its own pixels. `to_device` takes the brush's space to the device's: by
    /// it is known how much smaller the picture is needed. `is_whole` says that the picture is a tile by itself, as a
    /// drawing is that was made for this brush.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub fn new(
        picture: &'p mut Picture,
        viewbox: [f64; 4],
        viewport: [f64; 4],
        (repeat, is_whole): (Repeat, bool),
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let [_, _, width, height] = viewbox;
        let [left, top, wide, high] = viewport;
        // What is pressed flat is not painted: any matrix does.
        let back = to_device.invert().unwrap_or(Transform::IDENTITY);
        // How far one pixel of the device goes in the picture, along either side of the pixel.
        let (across, down) = (width / wide, height / high);
        let (step_x, step_y) =
            ((back.a * across).hypot(back.b * down), (back.c * across).hypot(back.d * down));
        let step = step_x.max(step_y);
        // And along the side of the picture that is made smaller the least: that is how often it may be halved, or it would be
        // blurred there. What is left of the other is averaged, as long as that is no more than can be.
        let least = (back.a.hypot(back.c) * across).min(back.b.hypot(back.d) * down);
        let too_much = |left: f64| left > f64::from(MAX_SAMPLES);
        // A drawing that was made twice as fine for its edges' sake is looked at as it is.
        let enough = if is_whole { FINE + 1.0 } else { 2.0 };
        // Of a part of a picture some pixels stay, or what lies beside it would be mixed in: the rest is averaged as it is.
        let (all_x, all_y) = (f64::from(picture.width), f64::from(picture.height));
        let [box_left, box_top, ..] = viewbox;
        let is_all = box_left <= 0.0
            && box_top <= 0.0
            && box_left + width >= all_x
            && box_top + height >= all_y;
        let smallest = if is_all { f64::INFINITY } else { width.min(height) };
        // (No picture can be halved more often than this: its sides have 32 bits.)
        let halvings = (0..u32::BITS)
            .zip(std::iter::successors(Some((least, step)), |(least, step)| {
                Some((least / 2.0, step / 2.0))
            }));
        let sides = std::iter::successors(Some(smallest), |side| Some(side / 2.0));
        let may = |((_, (least, step)), side): &((u32, (f64, f64)), f64)| {
            (*least >= enough || too_much(*step)) && *side >= FEWEST
        };
        let count = halvings.zip(sides).take_while(may).count();
        picture.prepare(u32::try_from(count).unwrap_or(u32::BITS), budget)?;
        let to_picture = Transform::IDENTITY;
        let mut tiles = Self { picture, viewbox, to_picture, repeat, is_whole, samples: (1, 1) };
        let mut part = 1.0;
        for _ in 0..count {
            let Some(half) = tiles.picture.smaller.as_deref() else { break };
            tiles.picture = half;
            tiles.viewbox = tiles.viewbox.map(|side| side / 2.0);
            part /= 2.0;
        }
        // Pixels of the picture are counted from the middle of the first.
        let [box_left, box_top, width, height] = tiles.viewbox;
        let (across, down) = (width / wide, height / high);
        let (x, y) = (box_left - left * across - 0.5, box_top - top * down - 0.5);
        tiles.to_picture = back.then(&Transform::new(across, 0.0, 0.0, down, x, y));
        let samples = |step: f64| crate::num::ceil_u32(step * part - 0.01).clamp(1, MAX_SAMPLES);
        tiles.samples = (samples(step_x), samples(step_y));
        Ok(tiles)
    }

    /// The two pixels, counted along the side of the picture that `axis` is, that a place on it lies between, and what part
    /// of the way it is from the first to the second; `None` where there is no picture.
    pub(crate) fn between(&self, axis: Axis, at: f64) -> Option<(u32, u32, f32)> {
        let (begin, side, pixels, flips) = match (axis, self.repeat) {
            (Axis::Across, repeat) => {
                let flips = matches!(repeat, Repeat::Flip { across: true, .. });
                (self.viewbox[0], self.viewbox[2], self.picture.width, flips)
            }
            (Axis::Down, repeat) => {
                let flips = matches!(repeat, Repeat::Flip { down: true, .. });
                (self.viewbox[1], self.viewbox[3], self.picture.height, flips)
            }
        };
        let along = at + 0.5 - begin;
        // In the first tile it is where it is; in another, where that is in the first.
        let at = if along >= 0.0 && along < side {
            at
        } else if self.repeat == Repeat::None {
            return None;
        } else {
            let tile = floor(along / side);
            let along = along - tile * side;
            let is_odd = floor(tile / 2.0) * 2.0 < tile;
            begin - 0.5 + if flips && is_odd { side - along } else { along }
        };
        let last = int(pixels).saturating_sub(1);
        // Past its edge by more than a part of a pixel there is no picture.
        if !(self.is_whole || (-0.501..f(last) + 0.501).contains(&at)) {
            return None;
        }
        let first = floor_i32(at);
        let part = narrow(at - f(first));
        let kept = |at: i32| {
            let inside = if at >= 0 && at <= last {
                at
            } else if self.is_whole && self.repeat == Repeat::Tile {
                at.rem_euclid(last.saturating_add(1).max(1))
            } else {
                at.clamp(0, last)
            };
            u32::try_from(inside).unwrap_or(0)
        };
        Some((kept(first), kept(first.saturating_add(1)), part))
    }

    /// The picture's colour at a place of its own, multiplied by its opacity, 0 to 255: `N` samples, and those are bytes
    /// of a pixel.
    fn at<const N: usize>(&self, x: f64, y: f64) -> Option<[f32; N]> {
        let (left, right, part_x) = self.between(Axis::Across, x)?;
        let (above, below, part_y) = self.between(Axis::Down, y)?;
        let along = |row: u32| {
            let row = self.picture.row::<N>(row);
            let [from, to] = [left, right].map(|column| {
                let column = usize::try_from(column).unwrap_or(usize::MAX);
                row.get(column).copied().unwrap_or([0; N]).map(f32::from)
            });
            mix(from, to, part_x)
        };
        Some(mix(along(above), along(below), part_y))
    }

    /// The colour of a pixel of the device, whose middle is `x`, `y`, from a picture of `N` bytes a pixel, and how much of
    /// that pixel there was a picture for, 0 to 255.
    fn averaged<const N: usize>(&self, x: f64, y: f64) -> ([f32; N], f32) {
        let m = &self.to_picture;
        if self.samples == (1, 1) {
            let p = m.apply(Point::new(x, y));
            return self.at(p.x, p.y).map_or(([0.0; N], 0.0), |found| (found, FULL));
        }
        let (wide, high) = self.samples;
        let (step_x, step_y) = (1.0 / f64::from(wide), 1.0 / f64::from(high));
        let first = m.apply(Point::new(x - 0.5 + step_x / 2.0, y - 0.5 + step_y / 2.0));
        let (mut sums, mut count) = ([0.0f32; N], 0.0f32);
        for j in (0..high).map(f64::from) {
            for i in (0..wide).map(f64::from) {
                let (right, below) = (i * step_x, j * step_y);
                let x = first.x + m.a * right + m.c * below;
                let y = first.y + m.b * right + m.d * below;
                if let Some(found) = self.at::<N>(x, y) {
                    count += 1.0;
                    for (sum, value) in sums.iter_mut().zip(found) {
                        *sum += value;
                    }
                }
            }
        }
        let part = narrow(step_x * step_y);
        (sums.map(|sum| sum * part), count * part * FULL)
    }

    /// How places of the device go to those of the picture, if either side of the one is a side of the other: scale and
    /// place, across and down.
    pub(crate) fn upright(&self) -> Option<[(f64, f64); 2]> {
        let m = &self.to_picture;
        (m.b.abs() + m.c.abs() <= f64::EPSILON).then_some([(m.a, m.e), (m.d, m.f)])
    }

    pub(crate) fn picture(&self) -> &Picture {
        self.picture
    }

    pub(crate) fn samples(&self) -> (u32, u32) {
        self.samples
    }

    /// The colour of a pixel of the device, whose middle is `x`, `y`.
    fn texel(&self, x: f64, y: f64) -> Texel {
        let [red, green, blue, opacity] = match self.picture.samples {
            Samples::Grey => {
                let ([grey], opacity) = self.averaged::<1>(x, y);
                [grey, grey, grey, opacity]
            }
            Samples::GreyAlpha => {
                let ([grey, opacity], _) = self.averaged::<2>(x, y);
                [grey, grey, grey, opacity]
            }
            Samples::Rgb => {
                let ([red, green, blue], opacity) = self.averaged::<3>(x, y);
                [red, green, blue, opacity]
            }
            Samples::Rgba => self.averaged::<4>(x, y).0,
        };
        plain([red, green, blue, opacity])
    }
}

/// A colour multiplied by its opacity, all of 255, as it is painted: without that.
pub(crate) fn plain([red, green, blue, opacity]: [f32; 4]) -> Texel {
    if opacity <= 0.0 {
        return Texel::default();
    }
    if opacity >= FULL {
        return Texel::solid([red, green, blue].map(level_to_u8), u8::MAX);
    }
    let whole = |value: f32| unit_to_u8(value / opacity);
    Texel::solid([whole(red), whole(green), whole(blue)], unit_to_u8(opacity / FULL))
}

/// A side of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Across,
    Down,
}

/// The value a part of the way from each of one to each of another.
fn mix<const N: usize>(from: [f32; N], to: [f32; N], part: f32) -> [f32; N] {
    let mut out = from;
    for (value, to) in out.iter_mut().zip(to) {
        *value += (to - *value) * part;
    }
    out
}

/// The largest value of a sample.
pub(crate) const FULL: f32 = 255.0;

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
            if gradient.is_linear {
                budget.spend(LIGHT_COST)?;
            }
            let mut going = Going::new(gradient, &back);
            pixmap.paint_image(&spans, ink, clip, gradient.cost(), budget, |x, y| going.at(x, y))
        }
        Brush::Tiles(tiles) => {
            let (wide, high) = tiles.samples;
            let cost = u64::from(wide).saturating_mul(high.into()).saturating_mul(SAMPLE_COST);
            let visible = clip.bounds().map_or(pixmap.area(), |b| b.intersect(&pixmap.area()));
            if let Some(mut rows) = Rows::new(tiles, &spans, visible, cost, budget)? {
                return pixmap.paint_image(&spans, ink, clip, 0, budget, |x, y| rows.texel(x, y));
            }
            pixmap.paint_image(&spans, ink, clip, cost, budget, |x, y| {
                let (x, y) = middle(x, y);
                tiles.texel(x, y)
            })
        }
    }
}
