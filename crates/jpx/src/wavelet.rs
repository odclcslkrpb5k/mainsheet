//! The inverse wavelet transforms (T.800 Annex F): the 5-3 of whole numbers and the 9-7 of real
//! ones, by lifting. `OpenJPEG`'s constants and order of operations, so that its rounding is ours.

use crate::codestream::Area;
use crate::{Error, Meter, size};

/// Rows, or columns, transformed side by side.
const LANES: usize = 8;
/// As many samples, one of each.
type Lane<T> = [T; LANES];

/// Work to transform a sample both ways.
const SAMPLE_WORK: u64 = 3;

/// A kind of number with its transform.
pub(crate) trait Lift: Copy + Default {
    /// Undoes one line's transform: low and high frequencies by turns, high first if `odd`.
    fn line(line: &mut [Lane<Self>], odd: bool);
}

/// Changes every second item of `line`, from the first or, if `second`, the second, by what is on
/// either side of it: at the ends, the one side there is, twice (F.3.7). There are two or more.
#[inline]
fn step<T: Copy>(line: &mut [Lane<T>], second: bool, change: impl Fn(T, T, T) -> T) {
    let apply = |to: &mut Lane<T>, before: &Lane<T>, after: &Lane<T>| {
        for ((t, b), a) in to.iter_mut().zip(before).zip(after) {
            *t = change(*t, *b, *a);
        }
    };
    let mut rest = line;
    if !second && let [first, next, ..] = rest {
        apply(first, next, next);
    }
    // Then by threes, a neighbour, the item, a neighbour, which is the next three's first.
    if !second {
        rest = rest.get_mut(1..).unwrap_or_default();
    }
    while let [before, to, after, ..] = rest {
        apply(to, before, after);
        rest = rest.get_mut(2..).unwrap_or_default();
    }
    if let [before, to] = rest {
        apply(to, before, before);
    }
}

impl Lift for i32 {
    fn line(line: &mut [Lane<Self>], odd: bool) {
        if let [only] = line {
            if odd {
                *only = only.map(|v| v / 2);
            }
            return;
        }
        step(line, odd, |v, b, a| v.wrapping_sub(b.wrapping_add(a).wrapping_add(2) >> 2));
        step(line, !odd, |v, b, a| v.wrapping_add(b.wrapping_add(a) >> 1));
    }
}

/// The 9-7's lifting steps (Table F.4), and how much each kind of frequency is scaled: the high
/// ones by twice the standard's, their steps being taken as half (tile.rs).
const ALPHA: f32 = -1.586_134_3;
const BETA: f32 = -0.052_980_117;
const GAMMA: f32 = 0.882_911_1;
const DELTA: f32 = 0.443_506_87;
const LOW: f32 = 1.230_174_1;
const HIGH: f32 = 1.625_732_4;

impl Lift for f32 {
    fn line(line: &mut [Lane<Self>], odd: bool) {
        if line.len() < 2 {
            return;
        }
        let (low, high) = if odd { (HIGH, LOW) } else { (LOW, HIGH) };
        for (n, lane) in line.iter_mut().enumerate() {
            let by = if n % 2 == 0 { low } else { high };
            *lane = lane.map(|v| v * by);
        }
        step(line, odd, |v, b, a| v + (b + a) * -DELTA);
        step(line, !odd, |v, b, a| v + (b + a) * -GAMMA);
        step(line, odd, |v, b, a| v + (b + a) * -BETA);
        step(line, !odd, |v, b, a| v + (b + a) * -ALPHA);
    }
}

/// Builds each resolution from the one below it and its three bands, which lie in `plane` as
/// Annex F has them: the lower resolution at the top left, the bands around it. `areas` are the
/// resolutions' own, the lowest first.
pub(crate) fn inverse<T: Lift>(
    plane: &mut [T],
    stride: usize,
    areas: &[Area],
    meter: &mut Meter,
) -> Result<(), Error> {
    let longest = areas.last().map_or(0, |a| a.width().max(a.height()));
    let mut line: Vec<Lane<T>> = meter.zeros(size(longest))?;
    for pair in areas.windows(2) {
        let [below, area] = pair else { continue };
        let (width, height) = (size(area.width()), size(area.height()));
        meter.spend_each(width.saturating_add(LANES).saturating_mul(height), SAMPLE_WORK)?;
        meter.spend_each(width, SAMPLE_WORK)?;
        if width == 0 || height == 0 {
            continue;
        }
        let across = line.get_mut(..width).unwrap_or_default();
        rows(plane, stride, height, size(below.width()), area.x0 % 2 == 1, across);
        let down = line.get_mut(..height).unwrap_or_default();
        columns(plane, stride, width, size(below.height()), area.y0 % 2 == 1, down);
    }
    Ok(())
}

fn rows<T: Lift>(
    plane: &mut [T],
    stride: usize,
    height: usize,
    low: usize,
    odd: bool,
    line: &mut [Lane<T>],
) {
    let width = line.len();
    let area = plane.get_mut(..stride.saturating_mul(height)).unwrap_or_default();
    for group in area.chunks_mut(stride.saturating_mul(LANES).max(1)) {
        for (lane, row) in group.chunks_mut(stride.max(1)).enumerate() {
            let (lows, highs) =
                row.get(..width).unwrap_or_default().split_at_checked(low).unwrap_or_default();
            for (values, first) in [(lows, usize::from(odd)), (highs, usize::from(!odd))] {
                let places = line.get_mut(first..).unwrap_or_default().iter_mut().step_by(2);
                for (place, &value) in places.zip(values) {
                    if let Some(slot) = place.get_mut(lane) {
                        *slot = value;
                    }
                }
            }
        }
        T::line(line, odd);
        for (lane, row) in group.chunks_mut(stride.max(1)).enumerate() {
            for (slot, place) in row.iter_mut().zip(line.iter()) {
                if let Some(&value) = place.get(lane) {
                    *slot = value;
                }
            }
        }
    }
}

fn columns<T: Lift>(
    plane: &mut [T],
    stride: usize,
    width: usize,
    low: usize,
    odd: bool,
    line: &mut [Lane<T>],
) {
    for left in (0..width).step_by(LANES) {
        let right = left.saturating_add(LANES).min(width);
        for (y, row) in plane.chunks(stride.max(1)).take(line.len()).enumerate() {
            let at = match y.checked_sub(low) {
                None => y.wrapping_mul(2).wrapping_add(usize::from(odd)),
                Some(y) => y.wrapping_mul(2).wrapping_add(usize::from(!odd)),
            };
            if let (Some(place), Some(row)) = (line.get_mut(at), row.get(left..right)) {
                for (slot, &value) in place.iter_mut().zip(row) {
                    *slot = value;
                }
            }
        }
        T::line(line, odd);
        for (row, place) in plane.chunks_mut(stride.max(1)).zip(line.iter()) {
            for (slot, &value) in row.get_mut(left..right).unwrap_or_default().iter_mut().zip(place)
            {
                *slot = value;
            }
        }
    }
}
