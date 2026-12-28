//! Pictures that stand upright on the page, a row at a time.
//!
//! What a pixel shows is an average of places in the picture ([`Tiles`]). Where the sides of the one are those of the other,
//! these places lie in rows and columns, so a row of the picture has to be gone through once for all pixels that show it,
//! and then rows are averaged. The sums are the same, in another order.

use crate::brush::{Axis, FULL, Samples, Tiles, plain};
use crate::canvas::Texel;
use crate::coverage::{PixelBox, Spans};
use crate::num::f;
use crate::{Budget, Exhausted};

/// Units of work for each pixel of a row, for each place it takes in across, and again for each down.
const PLACE_COST: u64 = 5;
/// Units of work for a pixel that is finished: its opacity taken out, and rounded.
const FINISH_COST: u64 = 8;

/// A pixel of the picture, along one side, and how much of what is shown is its.
type Share = (u32, f32);

/// What a pixel of the device takes in along one side.
#[derive(Debug, Clone, Default)]
struct Shares {
    all: Vec<Share>,
    /// How much of the pixel there is a picture for, 0 to 1.
    sum: f32,
}

impl Shares {
    /// Whether that is one pixel, whole.
    fn is_one(&self) -> bool {
        matches!(self.all.as_slice(), [(_, share)] if *share >= 1.0)
    }

    /// Works out those of the device's pixel `at`.
    fn set(&mut self, tiles: &Tiles<'_>, axis: Axis, (scale, place): (f64, f64), at: i32) {
        self.all.clear();
        self.sum = 0.0;
        let count = match axis {
            Axis::Across => tiles.samples().0,
            Axis::Down => tiles.samples().1,
        };
        let step = 1.0 / f64::from(count);
        let share = crate::num::narrow(step);
        for i in (0..count).map(f64::from) {
            let within = scale * (f(at) + (i + 0.5) * step) + place;
            let Some((first, second, part)) = tiles.between(axis, within) else { continue };
            self.sum += share;
            for (pixel, share) in [(first, share * (1.0 - part)), (second, share * part)] {
                if share <= 0.0 {
                    continue;
                }
                match self.all.iter_mut().find(|known| known.0 == pixel) {
                    Some(known) => known.1 += share,
                    None => self.all.push((pixel, share)),
                }
            }
        }
    }
}

/// The shares of all pixels of a row of the device, in one list.
#[derive(Debug, Default)]
struct Across {
    all: Vec<Share>,
    /// Of each pixel: where its shares end in that list, and [`Shares::sum`].
    pixels: Vec<(usize, f32)>,
    /// Each pixel shows one of the picture and no more, or nothing: then nothing has to be reckoned.
    is_exact: bool,
}

impl Across {
    fn of(tiles: &Tiles<'_>, how: (f64, f64), (from, to): (i32, i32)) -> Self {
        let mut out = Self { is_exact: true, ..Self::default() };
        let mut shares = Shares::default();
        for x in from..to {
            shares.set(tiles, Axis::Across, how, x);
            out.is_exact &= shares.is_one() || shares.all.is_empty();
            out.all.extend_from_slice(&shares.all);
            out.pixels.push((out.all.len(), shares.sum));
        }
        out
    }

    /// The shares of each pixel, and how much of it there is a picture for.
    fn each(&self) -> impl Iterator<Item = (&[Share], f32)> {
        let mut from = 0usize;
        self.pixels.iter().map(move |&(to, sum)| {
            let shares = self.all.get(from..to).unwrap_or_default();
            from = to;
            (shares, sum)
        })
    }
}

/// A row of the picture as wide as what is shown, its samples in order.
#[derive(Debug, Default)]
struct Row {
    /// Which it is; `None` before it is any.
    number: Option<u32>,
    /// When it was last used, counted in rows of the device.
    used: u64,
    samples: Vec<f32>,
}

/// What a brush shows on a page, made a row at a time.
#[derive(Debug)]
pub(crate) struct Rows<'t> {
    tiles: &'t Tiles<'t>,
    /// How rows of the device go to those of the picture.
    down: (f64, f64),
    left: i32,
    across: Across,
    /// Rows of the picture that were gone through: as many as one row of the device can need.
    known: Vec<Row>,
    /// The row of the device that `line` shows, and how many there were.
    at: Option<i32>,
    count: u64,
    shares: Shares,
    sums: Vec<f32>,
    line: Vec<Texel>,
}

impl<'t> Rows<'t> {
    /// `None` if the picture is turned, or if so little is painted that it is better done pixel by pixel, at `cost` units each.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out.
    pub(crate) fn new(
        tiles: &'t Tiles<'t>,
        spans: &Spans,
        visible: PixelBox,
        cost: u64,
        budget: &mut Budget,
    ) -> Result<Option<Self>, Exhausted> {
        let Some([across, down]) = tiles.upright() else { return Ok(None) };
        let (mut from, mut to, mut pixels, mut lines) = (i32::MAX, i32::MIN, 0u64, 0u64);
        let mut last = None;
        for span in &spans.spans {
            let (x0, x1) =
                (span.x.max(visible.x0), span.x.saturating_add(span.len).min(visible.x1));
            if span.y < visible.y0 || span.y >= visible.y1 || x0 >= x1 {
                continue;
            }
            (from, to) = (from.min(x0), to.max(x1));
            pixels = pixels.saturating_add(u64::try_from(x1.saturating_sub(x0)).unwrap_or(0));
            if last.replace(span.y) != Some(span.y) {
                lines = lines.saturating_add(1);
            }
        }
        let width = u64::try_from(to.saturating_sub(from)).unwrap_or(0);
        let (wide, high) = tiles.samples();
        // Two pixels to a place, across and down.
        let places = u64::from(wide).saturating_add(high.into()).saturating_mul(2);
        let each = places.saturating_mul(PLACE_COST).saturating_add(FINISH_COST);
        // (And once more for the places across.)
        let all = width.saturating_mul(lines.saturating_add(4)).saturating_mul(each);
        if pixels == 0 || all > pixels.saturating_mul(cost) {
            return Ok(None);
        }
        budget.spend(all)?;
        let across = Across::of(tiles, across, (from, to));
        let rows = high.saturating_mul(2);
        Ok(Some(Self {
            tiles,
            down,
            left: from,
            across,
            known: (0..rows).map(|_| Row::default()).collect(),
            at: None,
            count: 0,
            shares: Shares::default(),
            sums: Vec::new(),
            line: Vec::new(),
        }))
    }

    /// What the device's pixel shows.
    pub(crate) fn texel(&mut self, x: i32, y: i32) -> Texel {
        if self.at != Some(y) {
            self.at = Some(y);
            match self.tiles.picture().samples() {
                Samples::Grey => self.make::<1>(y),
                Samples::GreyAlpha => self.make::<2>(y),
                Samples::Rgb => self.make::<3>(y),
                Samples::Rgba => self.make::<4>(y),
            }
        }
        let at = usize::try_from(x.saturating_sub(self.left)).unwrap_or(usize::MAX);
        self.line.get(at).copied().unwrap_or_default()
    }

    fn make<const N: usize>(&mut self, y: i32) {
        self.count = self.count.saturating_add(1);
        self.shares.set(self.tiles, Axis::Down, self.down, y);
        self.line.clear();
        if self.across.is_exact
            && self.shares.is_one()
            && let Some(&(row, _)) = self.shares.all.first()
        {
            let row = self.tiles.picture().row::<N>(row);
            self.line.extend(self.across.each().map(|(shares, _)| {
                let pixel = shares.first().and_then(|&(at, _)| row.get(usize::try_from(at).ok()?));
                pixel.map_or_else(Texel::default, |pixel| colour(pixel.map(f32::from), FULL))
            }));
            return;
        }
        self.sums.clear();
        self.sums.resize(self.across.pixels.len().saturating_mul(N), 0.0);
        for &(number, share) in &self.shares.all {
            let place = match self.known.iter().position(|row| row.number == Some(number)) {
                Some(place) => Some(place),
                // The one that was not used for the longest time.
                None => {
                    (0..self.known.len()).min_by_key(|at| self.known.get(*at).map(|row| row.used))
                }
            };
            let Some(row) = place.and_then(|place| self.known.get_mut(place)) else { continue };
            if row.number != Some(number) {
                row.number = Some(number);
                go_through::<N>(self.tiles.picture().row(number), &self.across, &mut row.samples);
            }
            row.used = self.count;
            for (sum, sample) in self.sums.iter_mut().zip(&row.samples) {
                *sum += share * sample;
            }
        }
        let down = self.shares.sum;
        let pixels = self.sums.as_chunks::<N>().0.iter().zip(&self.across.pixels);
        self.line.extend(pixels.map(|(pixel, (_, across))| colour(*pixel, FULL * across * down)));
    }
}

/// What a pixel of these samples shows; `there` is how opaque it is, if none of them says so.
fn colour<const N: usize>(pixel: [f32; N], there: f32) -> Texel {
    plain(match *pixel.as_slice() {
        [grey] => [grey, grey, grey, there],
        [grey, opacity] => [grey, grey, grey, opacity],
        [red, green, blue] => [red, green, blue, there],
        [red, green, blue, opacity] => [red, green, blue, opacity],
        _ => [0.0; 4],
    })
}

/// Averages a row of the picture for each pixel across.
fn go_through<const N: usize>(row: &[[u8; N]], across: &Across, samples: &mut Vec<f32>) {
    samples.clear();
    for (shares, _) in across.each() {
        let mut sums = [0.0f32; N];
        for &(pixel, share) in shares {
            let pixel = usize::try_from(pixel).unwrap_or(usize::MAX);
            for (sum, value) in sums.iter_mut().zip(row.get(pixel).copied().unwrap_or([0; N])) {
                *sum += share * f32::from(value);
            }
        }
        samples.extend(sums);
    }
}
