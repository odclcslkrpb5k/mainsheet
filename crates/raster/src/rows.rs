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
    /// Works out those of the device's pixel `at`.
    fn set(&mut self, tiles: &Tiles<'_>, axis: Axis, (scale, place): (f64, f64), at: i32) {
        self.all.clear();
        self.sum = 0.0;
        let count = tiles.samples();
        let step = 1.0 / f64::from(count);
        let share = crate::num::narrow(step);
        for i in (0..count).map(f64::from) {
            let within = scale * (f(at) + (i + 0.5) * step) + place;
            let Some((first, second, part)) = tiles.between(axis, within) else { continue };
            self.sum += share;
            for (pixel, share) in [(first, share * (1.0 - part)), (second, share * part)] {
                match self.all.iter_mut().find(|known| known.0 == pixel) {
                    Some(known) => known.1 += share,
                    None => self.all.push((pixel, share)),
                }
            }
        }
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
    across: Vec<Shares>,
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
        let samples = u64::from(tiles.samples());
        // Two pixels to a place, across and down.
        let each = samples.saturating_mul(4).saturating_mul(PLACE_COST).saturating_add(FINISH_COST);
        // (And once more for the places across.)
        let all = width.saturating_mul(lines.saturating_add(4)).saturating_mul(each);
        if pixels == 0 || all > pixels.saturating_mul(cost) {
            return Ok(None);
        }
        budget.spend(all)?;
        let across = (from..to)
            .map(|x| {
                let mut shares = Shares::default();
                shares.set(tiles, Axis::Across, across, x);
                shares
            })
            .collect();
        let rows = tiles.samples().saturating_mul(2);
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
        self.sums.clear();
        self.sums.resize(self.across.len().saturating_mul(N), 0.0);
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
        self.line.clear();
        let down = self.shares.sum;
        let pixels = self.sums.as_chunks::<N>().0.iter().zip(&self.across);
        self.line.extend(pixels.map(|(pixel, across)| {
            // One without an opacity is opaque where it is.
            let there = FULL * across.sum * down;
            plain(match *pixel.as_slice() {
                [grey] => [grey, grey, grey, there],
                [grey, opacity] => [grey, grey, grey, opacity],
                [red, green, blue] => [red, green, blue, there],
                [red, green, blue, opacity] => [red, green, blue, opacity],
                _ => [0.0; 4],
            })
        }));
    }
}

/// Averages a row of the picture for each pixel across.
fn go_through<const N: usize>(row: &[[u8; N]], across: &[Shares], samples: &mut Vec<f32>) {
    samples.clear();
    for shares in across {
        let mut sums = [0.0f32; N];
        for &(pixel, share) in &shares.all {
            let pixel = usize::try_from(pixel).unwrap_or(usize::MAX);
            for (sum, value) in sums.iter_mut().zip(row.get(pixel).copied().unwrap_or([0; N])) {
                *sum += share * f32::from(value);
            }
        }
        samples.extend(sums);
    }
}
