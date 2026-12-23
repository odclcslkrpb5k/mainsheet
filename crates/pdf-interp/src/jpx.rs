//! `JPXDecode` image data (ISO 32000-2 §7.4.9), decoded by `mainsheet-jpx` at the resolution an
//! image is drawn at, and its channels made into the samples PDF wants: eight bits each, side by
//! side, as many as the image's colour space has components.
//!
//! PDF's rules, and what both oracles make of them: a `/ColorSpace` entry wins over what the file
//! says of itself; without one the file's own counts. A palette is applied unless the entry is an
//! `Indexed` space. Luminance and differences become RGB, whatever the entry. Opacity in the file
//! counts only where `/SMaskInData` says so.
//!
//! The decoder has an allowance of its own on each page (`Options::codec_budget`) and pays by its
//! own meter, whatever comes of it; an image it does not suffice for is not drawn. An image too large for the memory allowed is decoded at half its size, or a
//! quarter, and so drawn softer: better than not at all.

use mainsheet_jpx::{Colour, Component, Error, Image, Limits, Palette, decode_metered};
use mainsheet_raster::{Budget, Exhausted};

use crate::colour::Space;
use crate::image::Unread;

/// Most memory one decode may hold: 192 MiB, three quarters of the smallest arena the render
/// helper gets (docs/plan.md §5): a 300 dpi scan of an A4 sheet in colour.
const MAX_BYTES: u64 = 192 << 20;
/// Bytes a sample takes while an image of one tile is decoded: its coefficient's four, and two in
/// the image. The rest of the memory is for the data and what is known of its code-blocks.
const SAMPLE_BYTES: u64 = 6;
const SAMPLES_SHARE: u64 = MAX_BYTES / 8 * 7;
/// Budget to read an image's headers, besides a quarter for each byte that may have to be searched
/// for them; and to turn a sample into what PDF wants, once decoded.
const PROBE_COST: u64 = 2000;
const SAMPLE_COST: u64 = 6;

pub(crate) use mainsheet_jpx::Info;

/// What the image's dictionary asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wanted {
    /// The components of its colour space, if it names one, and whether that is `Indexed`.
    pub(crate) space: Option<(usize, bool)>,
    /// `/SMaskInData`: 1 for opacity in the file, 2 for opacity its colours were multiplied by.
    pub(crate) opacity: u8,
}

/// A decoded image: samples of eight bits, and, where the dictionary named no colour space, the
/// file's own.
#[derive(Debug)]
pub(crate) struct Decoded {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: usize,
    pub(crate) samples: Vec<u8>,
    pub(crate) space: Space,
    pub(crate) opacity: Option<Vec<u8>>,
    pub(crate) complete: bool,
}

/// What a decode came to.
#[derive(Debug)]
pub(crate) enum Outcome {
    Image(Decoded),
    /// Not a JPEG 2000 image, or damaged beyond reading.
    Invalid,
    /// Needing more memory or work than a decode may have, or what this decoder does not do.
    Beyond,
}

/// What `data` says it is.
pub(crate) fn probe(data: &[u8], budget: &mut Budget) -> Result<Result<Info, Unread>, Exhausted> {
    budget.spend(PROBE_COST)?;
    budget.spend_usize(data.len() / 4)?;
    Ok(mainsheet_jpx::probe(data).map_err(|e| match e {
        Error::Corrupt(_) => Unread::Invalid,
        Error::Unsupported(_) | Error::TooLarge | Error::WorkLimit | Error::OutOfMemory => {
            Unread::Unsupported
        }
    }))
}

/// How many times to halve the image: as often as it still covers `width × height` device pixels,
/// and as often as it must to fit in memory.
pub(crate) fn reduction(info: Info, width: u32, height: u32) -> u8 {
    let mut reduce = 0u8;
    let components = u64::try_from(info.components).unwrap_or(u64::MAX);
    while reduce < info.reductions {
        let side = |n: u32, by: u8| n.checked_shr(by.into()).unwrap_or(0);
        let next = reduce.saturating_add(1);
        let covers = side(info.width, next) >= width && side(info.height, next) >= height;
        let pixels = u64::from(side(info.width, reduce))
            .saturating_mul(u64::from(side(info.height, reduce)));
        let fits = pixels.saturating_mul(components).saturating_mul(SAMPLE_BYTES) <= SAMPLES_SHARE;
        if fits && !covers {
            break;
        }
        reduce = next;
    }
    reduce
}

/// Decodes `data`, its sides halved `reduce` times.
///
/// # Errors
/// [`Exhausted`] when the page's budget cannot pay for it.
pub(crate) fn decode(
    data: &[u8],
    reduce: u8,
    wanted: Wanted,
    budget: &mut Budget,
) -> Result<Outcome, Exhausted> {
    budget.spend(PROBE_COST)?;
    budget.spend_usize(data.len() / 4)?;
    let limits = Limits {
        max_samples: MAX_BYTES / SAMPLE_BYTES,
        max_bytes: MAX_BYTES,
        max_work: budget.remaining_for_codecs(),
    };
    let mut work = 0;
    let decoded = decode_metered(data, reduce, limits, &mut work);
    budget.spend_on_codecs(work);
    let image = match decoded {
        Ok(image) => image,
        Err(Error::WorkLimit | Error::TooLarge | Error::OutOfMemory | Error::Unsupported(_)) => {
            return Ok(Outcome::Beyond);
        }
        Err(Error::Corrupt(_)) => return Ok(Outcome::Invalid),
    };
    Ok(assemble(&image, wanted, budget).unwrap_or(Outcome::Invalid))
}

/// A channel: a component, and the palette's column it goes through, if any.
#[derive(Debug, Clone, Copy)]
struct Channel<'i> {
    component: &'i Component,
    column: Option<(&'i Palette, usize)>,
}

impl Channel<'_> {
    /// The sample at `(x, y)` of the image, as the byte PDF wants: spread over all its values, or
    /// as it is if it is to be looked up.
    #[inline]
    fn byte(&self, x: usize, y: usize, as_index: bool) -> u8 {
        let c = self.component;
        let part = |n: usize, before: u32, step: u32| {
            let n = n.saturating_sub(usize::try_from(before).unwrap_or(0));
            n.checked_div(usize::try_from(step).unwrap_or(1)).unwrap_or(n)
        };
        let (x, y) = (part(x, c.offset.0, c.step.0), part(y, c.offset.1, c.step.1));
        let width = usize::try_from(c.width).unwrap_or(0);
        // A component that ends before the image does goes on as it ended.
        let last = |n: u32| usize::try_from(n).unwrap_or(0).saturating_sub(1);
        let at = y.min(last(c.height)).saturating_mul(width).saturating_add(x.min(last(c.width)));
        let value = c.samples.get(at).copied().unwrap_or(0);
        let (value, precision) = match self.column {
            Some((palette, column)) => {
                let columns = palette.precisions.len();
                let entries = palette.values.len().checked_div(columns).unwrap_or(0);
                let entry = usize::from(value).min(entries.saturating_sub(1));
                let at = entry.saturating_mul(columns).saturating_add(column);
                let precision = palette.precisions.get(column).copied().unwrap_or(8);
                (palette.values.get(at).copied().unwrap_or(0), precision)
            }
            None => (value, c.precision),
        };
        if as_index {
            return u8::try_from(value).unwrap_or(u8::MAX);
        }
        eight_bits(value, precision)
    }
}

/// `value`, of `precision` bits, as eight: rounded from more, and with zeros below from fewer, so
/// that white is not quite white, as both oracles have it (measured 2026-12-22).
#[inline]
fn eight_bits(value: u16, precision: u8) -> u8 {
    let wide = u32::from(value);
    let byte = match precision {
        8 => wide,
        9.. => {
            let less = u32::from(precision).saturating_sub(8);
            let half = wide.wrapping_shr(less.saturating_sub(1)) & 1;
            wide.wrapping_shr(less).saturating_add(half)
        }
        _ => wide.wrapping_shl(8u32.saturating_sub(precision.into())),
    };
    u8::try_from(byte).unwrap_or(u8::MAX)
}

fn assemble(image: &Image, wanted: Wanted, budget: &mut Budget) -> Option<Outcome> {
    let as_index = wanted.space.is_some_and(|(_, indexed)| indexed);
    let palette = image.palette.as_ref().filter(|_| !as_index);
    let channel = |n: usize| match palette {
        Some(palette) => {
            let &(component, column) = palette.map.get(n)?;
            let component = image.components.get(usize::from(component))?;
            Some(Channel { component, column: column.map(|c| (palette, usize::from(c))) })
        }
        None => image.components.get(n).map(|component| Channel { component, column: None }),
    };
    let count = palette.map_or(image.components.len(), |p| p.map.len());

    // The colours in their order, and the opacity: as the file says, or as they come.
    let mut colours: Vec<Channel<'_>> = Vec::new();
    let mut opacity = None;
    let mut defined: Vec<_> = image.channels.iter().filter(|c| c.kind == 0 && c.of > 0).collect();
    defined.sort_unstable_by_key(|c| c.of);
    if as_index || defined.is_empty() {
        colours.extend((0..count).map_while(channel));
    } else {
        colours.extend(defined.iter().filter_map(|c| channel(c.number.into())));
    }
    if wanted.opacity > 0 && !as_index {
        let found = image.channels.iter().find(|c| matches!(c.kind, 1 | 2));
        opacity = found.and_then(|c| channel(c.number.into()));
    }

    let differences = is_luminance(image, &colours) && !as_index;
    let own = match (image.colour, colours.len()) {
        _ if differences => 3,
        (Colour::Grey, 1..) | (_, 1 | 2) => 1,
        (Colour::Icc(n), have) if usize::from(n) <= have => n.into(),
        (Colour::Srgb, 3..) | (_, 3) => 3,
        (_, 4..) => 4,
        _ => return None,
    };
    // A space of more components than there are gets what there is, and is replaced for it.
    let components = match wanted.space {
        Some((n, _)) if n <= colours.len() => n,
        _ => own,
    };
    colours.truncate(components);
    let space = match own {
        1 => Space::Gray,
        3 => Space::Rgb,
        _ => Space::Cmyk,
    };

    let side = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
    let (width, height) = (side(image.width), side(image.height));
    let pixels = width.saturating_mul(height);
    let cost = u64::try_from(pixels.saturating_mul(components.saturating_add(1)))
        .unwrap_or(u64::MAX)
        .saturating_mul(SAMPLE_COST);
    if cost > budget.remaining_for_codecs() {
        return Some(Outcome::Beyond);
    }
    budget.spend_on_codecs(cost);
    let room = |count: usize| {
        let mut list: Vec<u8> = Vec::new();
        list.try_reserve_exact(count).ok().map(|()| list)
    };
    let Some(mut samples) = room(pixels.saturating_mul(components)) else {
        return Some(Outcome::Beyond);
    };
    for y in 0..height {
        for x in 0..width {
            if differences && let [light, blueness, redness] = colours.as_slice() {
                let all = [light, blueness, redness].map(|c| c.byte(x, y, false));
                samples.extend(rgb(all));
            } else {
                samples.extend(colours.iter().map(|c| c.byte(x, y, as_index)));
            }
        }
    }
    let opacity = match opacity {
        Some(channel) => {
            let Some(mut list) = room(pixels) else { return Some(Outcome::Beyond) };
            for y in 0..height {
                list.extend((0..width).map(|x| channel.byte(x, y, false)));
            }
            Some(list)
        }
        None => None,
    };
    Some(Outcome::Image(Decoded {
        width: image.width,
        height: image.height,
        components,
        samples,
        space,
        opacity,
        complete: image.complete,
    }))
}

/// Whether the colours are luminance and two differences: as the file says, or, as both oracles
/// take it, where the second of three is given at half the width of a whole first.
fn is_luminance(image: &Image, colours: &[Channel<'_>]) -> bool {
    let [first, second, third] = colours else { return false };
    let (whole, half) = (first.component.step, second.component.step);
    whole == (1, 1) && half == third.component.step && (image.colour == Colour::Sycc || half.0 == 2)
}

/// Luminance and differences as RGB, with `OpenJPEG`'s constants and its cutting of fractions.
fn rgb([light, blueness, redness]: [u8; 3]) -> [u8; 3] {
    let (y, b, r) = (f32::from(light), f32::from(blueness) - 128.0, f32::from(redness) - 128.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=255, and whole already"
    )]
    let byte = |v: f32| v.clamp(0.0, 255.0) as u8;
    [
        byte(y + (1.402 * r).trunc()),
        byte(y - (0.344 * b + 0.714 * r).trunc()),
        byte(y + (1.772 * b).trunc()),
    ]
}
