//! A tile's samples: its blocks decoded into bands, the bands into components (Annexes E and F),
//! the components into colours (Annex G), and those into the image.

use crate::block::{self, Scratch, Shape};
use crate::codestream::{Area, Coding, Kind, Main, Size, Tile};
use crate::packets::{Band, Block, Grid, Layout};
use crate::wavelet;
use crate::{Component, Error, Meter, size};

/// Work to go over a coefficient once in one coding pass, to begin a block, and to join a byte of
/// its data.
const PASS_WORK: u64 = 3;
const BLOCK_WORK: u64 = 400;
const BYTE_WORK: u64 = 12;
/// Work to mix, shift and store a sample.
const SAMPLE_WORK: u64 = 2;

/// Decodes every tile into components of the image's own, halved `reduce` times; and whether
/// nothing was missing.
pub(crate) fn decode(
    main: &Main<'_>,
    reduce: u8,
    meter: &mut Meter,
) -> Result<(Vec<Component>, bool), Error> {
    let mut components = Vec::new();
    let mut total = 0u64;
    let whole = main.size.area().halved(reduce);
    meter.reserve(&mut components, main.size.components.len())?;
    for &kind in &main.size.components {
        let area = main.size.component(kind).halved(reduce);
        let count = u64::from(area.width()).saturating_mul(u64::from(area.height()));
        total = total.saturating_add(count);
        if total > meter.limits.max_samples {
            return Err(Error::TooLarge);
        }
        components.push(Component {
            width: area.width(),
            height: area.height(),
            step: (kind.dx, kind.dy),
            offset: (
                area.x0.saturating_mul(kind.dx).saturating_sub(whole.x0),
                area.y0.saturating_mul(kind.dy).saturating_sub(whole.y0),
            ),
            precision: kind.precision.min(16),
            signed: kind.signed,
            samples: meter.zeros(usize::try_from(count).unwrap_or(usize::MAX))?,
        });
    }
    let mut scratch = Scratch::default();
    let mut damaged = false;
    let complete = main.tiles(meter, |tile, meter| {
        let mut layout = Layout::new(&main.size, tile, meter)?;
        damaged |= !layout.read(tile, meter)?;
        let mut to =
            Target { size: &main.size, tile, layout: &layout, reduce, scratch: &mut scratch };
        damaged |= !to.draw(&mut components, meter)?;
        Ok(())
    })?;
    Ok((components, complete && !damaged))
}

/// A component's coefficients, and then its samples.
enum Plane {
    Whole(Vec<i32>),
    Real(Vec<f32>),
}

struct Target<'a> {
    size: &'a Size,
    tile: &'a Tile,
    layout: &'a Layout,
    reduce: u8,
    scratch: &'a mut Scratch,
}

impl Target<'_> {
    /// Draws the tile; whether all its blocks could be decoded.
    fn draw(&mut self, components: &mut [Component], meter: &mut Meter) -> Result<bool, Error> {
        let mut whole = true;
        // Three that are one colour are made together, the others one by one.
        let together = if self.tile.params.mixed { 3 } else { 1 };
        let count = self.size.components.len();
        let mut first = 0usize;
        while first < count {
            let mark = meter.mark();
            let group = if first == 0 { together.min(count) } else { 1 };
            let mut planes = Vec::new();
            meter.reserve(&mut planes, group)?;
            for n in first..first.saturating_add(group) {
                let (plane, area, all) = self.plane(n, meter)?;
                whole &= all;
                planes.push((plane, area));
            }
            if let [(a, x), (b, y), (c, z)] = planes.as_mut_slice() {
                let same = (x.width(), x.height()) == (y.width(), y.height())
                    && (y.width(), y.height()) == (z.width(), z.height());
                if !(same && mix(a, b, c)) {
                    whole = false;
                }
            }
            for (n, (plane, area)) in (first..).zip(planes) {
                let kind = self.size.components.get(n).copied();
                let (Some(kind), Some(to)) = (kind, components.get_mut(n)) else { continue };
                meter.spend_each(
                    size(area.width()).saturating_mul(size(area.height())),
                    SAMPLE_WORK,
                )?;
                let image = self.size.component(kind).halved(self.reduce);
                store(&plane, area, kind, to, image);
            }
            meter.release_to(mark);
            first = first.saturating_add(group);
        }
        Ok(whole)
    }

    /// Component `n`'s samples in this tile, before they are mixed and shifted; its area at the
    /// resolution wanted; and whether all its blocks could be decoded.
    fn plane(&mut self, n: usize, meter: &mut Meter) -> Result<(Plane, Area, bool), Error> {
        let kind = self.size.components.get(n).copied();
        let coding = self.tile.params.coding.get(n).and_then(Option::as_ref);
        let (Some(kind), Some(coding)) = (kind, coding) else {
            return Err(Error::Corrupt("a component whose coding is not said"));
        };
        let whole = Size::tile_component(self.tile.area, kind);
        let Some(kept) = coding.levels.checked_sub(self.reduce) else {
            return Err(Error::Unsupported("fewer resolutions than were asked for"));
        };
        let mut areas = [Area::default(); 33];
        for (r, slot) in (0..=kept).zip(&mut areas) {
            *slot = whole.halved(coding.levels.saturating_sub(r));
        }
        let areas = areas.get(..=usize::from(kept)).unwrap_or_default();
        let area = areas.last().copied().unwrap_or_default();
        let (stride, height) = (size(area.width()), size(area.height()));
        let count = stride.saturating_mul(height);
        if coding.reversible {
            let mut plane = meter.zeros(count)?;
            let all = self.blocks(n, kind, coding, areas, &mut plane, |v, _| v / 2, meter)?;
            wavelet::inverse(&mut plane, stride, areas, meter)?;
            Ok((Plane::Whole(plane), area, all))
        } else {
            let mut plane = meter.zeros(count)?;
            let all =
                self.blocks(n, kind, coding, areas, &mut plane, |v, step| real(v) * step, meter)?;
            wavelet::inverse(&mut plane, stride, areas, meter)?;
            Ok((Plane::Real(plane), area, all))
        }
    }

    /// Decodes component `n`'s blocks into their places in `plane`, each value made by `value`
    /// from the coefficient and its band's step.
    #[expect(clippy::too_many_arguments, reason = "a component and all that says how it is coded")]
    fn blocks<T: Copy>(
        &mut self,
        n: usize,
        kind: Kind,
        coding: &Coding,
        areas: &[Area],
        plane: &mut [T],
        value: impl Fn(i32, f32) -> T,
        meter: &mut Meter,
    ) -> Result<bool, Error> {
        let region = self.tile.params.regions.get(n).copied().unwrap_or(0);
        let stride = areas.last().map_or(0, |a| size(a.width()));
        let mut whole = true;
        meter.spend_each(self.layout.grids.len(), 2)?;
        for grid in &self.layout.grids {
            let Some(band) = self.layout.bands.get(size(grid.band)) else { continue };
            let resolution = usize::from(band.resolution);
            if usize::from(band.component) != n || resolution >= areas.len() {
                continue;
            }
            let below = resolution.checked_sub(1).and_then(|r| areas.get(r)).copied();
            let below = below.unwrap_or_default();
            let left = if band.kind & 1 == 1 { size(below.width()) } else { 0 };
            let top = if band.kind & 2 == 2 { size(below.height()) } else { 0 };
            let step = 0.5 * step_size(kind, band);
            for block in blocks_of(self.layout, grid) {
                let Some(own) = block.planes else { continue };
                // As many bit-planes as a coefficient of 32 bits has room for.
                let planes = own.saturating_add(region.into()).max(0);
                let Some(planes) = u8::try_from(planes).ok().filter(|&p| p < 31) else {
                    whole = false;
                    continue;
                };
                let shape = Shape {
                    width: block.width.into(),
                    height: block.height.into(),
                    kind: band.kind,
                    style: coding.style,
                    planes,
                    bypass_from: own.saturating_sub(4),
                    cut: block.cut,
                };
                self.load(block, shape, meter)?;
                block::decode(self.scratch, shape);
                if region > 0 {
                    unshift(&mut self.scratch.values, region);
                }
                let (x, y) =
                    (left.saturating_add(size(block.x)), top.saturating_add(size(block.y)));
                let rows = plane.chunks_mut(stride.max(1)).skip(y);
                for (row, from) in rows.zip(self.scratch.values.chunks(shape.width.max(1))) {
                    for (slot, &v) in row.get_mut(x..).unwrap_or_default().iter_mut().zip(from) {
                        *slot = value(v, step);
                    }
                }
            }
        }
        Ok(whole)
    }

    /// Joins a block's data, and clears the room it is decoded in, all paid for.
    fn load(&mut self, block: &Block, shape: Shape, meter: &mut Meter) -> Result<(), Error> {
        let scratch = &mut *self.scratch;
        scratch.data.clear();
        scratch.segments.clear();
        let mut passes = 0u64;
        let mut next = block.first;
        while let Some(chunk) = self.layout.chunks.get(size(next)) {
            next = chunk.next;
            let end = chunk.at.saturating_add(size(chunk.length));
            let bytes = self.tile.data.get(chunk.at..end).unwrap_or_default();
            meter.reserve(&mut scratch.data, bytes.len())?;
            meter.spend_each(bytes.len(), BYTE_WORK)?;
            scratch.data.extend_from_slice(bytes);
            passes = passes.saturating_add(chunk.passes.into());
            let end = scratch.data.len();
            match scratch.segments.last_mut() {
                Some(last) if !chunk.fresh => {
                    *last = (end, last.1.saturating_add(chunk.passes));
                }
                _ => {
                    meter.reserve(&mut scratch.segments, 1)?;
                    scratch.segments.push((end, chunk.passes));
                }
            }
        }
        let count = shape.width.saturating_mul(shape.height);
        // No more passes are made than there are planes for.
        let most = u64::from(shape.planes).saturating_mul(3);
        let samples = u64::try_from(count).unwrap_or(u64::MAX);
        meter.spend(
            samples.saturating_mul(passes.min(most).saturating_add(1)).saturating_mul(PASS_WORK),
        )?;
        meter.spend(BLOCK_WORK)?;
        let flags = block::columns(shape.width, shape.height);
        scratch.flags.clear();
        meter.reserve(&mut scratch.flags, flags)?;
        scratch.flags.resize(flags, [0; 4]);
        scratch.values.clear();
        meter.reserve(&mut scratch.values, count)?;
        scratch.values.resize(count, 0);
        Ok(())
    }
}

fn blocks_of<'l>(layout: &'l Layout, grid: &Grid) -> &'l [Block] {
    let first = size(grid.first);
    layout.blocks.get(first..first.saturating_add(grid.count())).unwrap_or_default()
}

/// A band's step (E-3), without its gain: the wavelet's constants make up for it.
fn step_size(kind: Kind, band: &Band) -> f32 {
    let power = i32::from(kind.precision).saturating_sub(band.step.0.into());
    let step = (1.0 + f64::from(band.step.1) / 2048.0) * 2f64.powi(power);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "rounded to a float, as the reference decoder does"
    )]
    let step = step as f32;
    step
}

/// A whole number as a real one, rounded to the nearest there is.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "the nearest float is what is wanted"
)]
fn real(v: i32) -> f32 {
    v as f32
}

/// Brings a region of interest's coefficients back down among the others (H.1).
fn unshift(values: &mut [i32], region: u8) {
    // The values have a bit below the units, so the least of the region is twice 2^region.
    let least = 2i32.checked_shl(region.into()).unwrap_or(i32::MAX);
    for v in values {
        let size = v.wrapping_abs();
        if size >= least {
            let size = size.checked_shr(region.into()).unwrap_or(0);
            *v = if *v < 0 { size.wrapping_neg() } else { size };
        }
    }
}

/// Turns luminance and two differences into three colours (G.2, G.3); whether they could be.
fn mix(a: &mut Plane, b: &mut Plane, c: &mut Plane) -> bool {
    match (a, b, c) {
        (Plane::Whole(a), Plane::Whole(b), Plane::Whole(c)) => {
            for ((red, green), blue) in a.iter_mut().zip(b).zip(c) {
                let (light, blueness, redness) = (*red, *green, *blue);
                *green = light.wrapping_sub(blueness.wrapping_add(redness) >> 2);
                (*red, *blue) = (redness.wrapping_add(*green), blueness.wrapping_add(*green));
            }
            true
        }
        (Plane::Real(a), Plane::Real(b), Plane::Real(c)) => {
            for ((red, green), blue) in a.iter_mut().zip(b).zip(c) {
                let (light, blueness, redness) = (*red, *green, *blue);
                *red = light + redness * 1.402;
                *green = light - blueness * 0.344_13 - redness * 0.714_14;
                *blue = light + blueness * 1.772;
            }
            true
        }
        _ => false,
    }
}

/// Puts a tile's samples in their place in the image, from 0 up, at most 16 bits each.
fn store(plane: &Plane, area: Area, kind: Kind, to: &mut Component, image: Area) {
    let half = 1i64.wrapping_shl(u32::from(kind.precision).saturating_sub(1));
    let most = half.saturating_mul(2).saturating_sub(1);
    let less = u32::from(kind.precision.saturating_sub(16));
    // Signed samples are given with half their range added: the same sum as undoing the shift of
    // unsigned ones.
    let sample = |v: i64| {
        // Not `clamp`, which panics where its bounds cross.
        let v = v.saturating_add(half).max(0);
        let v = v.min(most).wrapping_shr(less);
        u16::try_from(v).unwrap_or(u16::MAX)
    };
    let left = size(area.x0.saturating_sub(image.x0));
    let top = size(area.y0.saturating_sub(image.y0));
    let width = size(area.width());
    let rows = to.samples.chunks_mut(size(to.width).max(1)).skip(top);
    let rows = rows.map(|row| row.get_mut(left..).unwrap_or_default());
    match plane {
        Plane::Whole(plane) => {
            for (row, from) in rows.zip(plane.chunks(width.max(1))) {
                for (slot, &v) in row.iter_mut().zip(from) {
                    *slot = sample(v.into());
                }
            }
        }
        Plane::Real(plane) => {
            for (row, from) in rows.zip(plane.chunks(width.max(1))) {
                for (slot, &v) in row.iter_mut().zip(from) {
                    #[expect(
                        clippy::as_conversions,
                        clippy::cast_possible_truncation,
                        reason = "rounded, half to even; a cast from a float stops at the ends"
                    )]
                    let v = v.round_ties_even() as i64;
                    *slot = sample(v);
                }
            }
        }
    }
}
