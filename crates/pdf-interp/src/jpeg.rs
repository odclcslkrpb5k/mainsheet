//! `DCTDecode` image data (ISO 32000-2 §7.4.8), decoded by `paranoid-jpeg` (the family's
//! shared codec, docs/dependencies.md) at the DCT scale an image is drawn at.
//!
//! What a decode costs is counted by the decoder itself, step by step before each step, in
//! units of about a nanosecond: bytes walked, Huffman tables built, blocks each scan visits,
//! inverse DCTs, output samples. It is allowed what the page's budget has left, and the page
//! pays what it reports whatever the outcome, a failure after many scans included: no decode
//! can do more than the page had left. Its memory is bounded before it starts, from the frame
//! and its components: a progressive image holds its coefficients at full size whatever the
//! scale.
//!
//! PDF's own rules stay here. An Adobe APP14 marker decides the colour transform; without one,
//! `/ColorTransform`; without that, three components are transformed and four are not
//! (§7.4.8, as `MuPDF` and libjpeg do). Adobe's inverted CMYK is not undone: in PDF a `/Decode`
//! array does that. An image whose data ends early is drawn as far as it goes (the rest
//! mid-grey, as libjpeg leaves it) and noted as damaged.

use mainsheet_pdf_syntax::{Dict, Object};
use mainsheet_raster::{Budget, Exhausted};
use paranoid_jpeg::{ColorSpace, Error, Info, Limits, Scale, Transform};

/// Budget per decode, besides its work: setting it up and taking its result.
const DECODE_COST: u64 = 256;
/// Budget per byte probed: walking the markers, copying any ICC or EXIF segment.
const PROBE_BYTE_COST: u64 = 1;
/// Largest frame, in pixels: 2^26 (67 MP, a 600 dpi scan of an A3 sheet).
const MAX_PIXELS: u64 = 1 << 26;
/// Most memory one decode may hold: 128 MiB, half the smallest arena the render helper gets
/// (docs/plan.md §5), so that a decode, the page and the image cache fit together.
const MAX_DECODE_BYTES: u64 = 128 << 20;
/// Bytes of a progressive image's coefficients per 8×8 block of each component: 64 of them,
/// two bytes each.
const COEFFICIENT_BYTES: u64 = 128;

/// A decoded JPEG: its size at the scale it was decoded at, its components, its samples
/// (interleaved, a byte each), and whether its data was whole.
#[derive(Debug)]
pub(crate) struct Decoded {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: usize,
    pub(crate) samples: Vec<u8>,
    pub(crate) complete: bool,
}

/// What a decode came to.
#[derive(Debug)]
pub(crate) enum Outcome {
    Image(Decoded),
    /// Not a JPEG this decoder reads, or damaged beyond reading.
    Invalid,
    /// Needing more memory than a decode may have.
    TooLarge,
}

/// What choosing a scale needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

fn limits(max_work: u64) -> Limits {
    Limits { max_side: 65_535, max_pixels: MAX_PIXELS, max_work }
}

/// The frame of `data`, read after paying for walking it; `None` if it is not a JPEG this
/// decoder reads.
///
/// # Errors
/// [`Exhausted`] when the page cannot pay for the walk.
pub(crate) fn probe(data: &[u8], budget: &mut Budget) -> Result<Option<Frame>, Exhausted> {
    budget.spend(u64::try_from(data.len()).unwrap_or(u64::MAX).saturating_mul(PROBE_BYTE_COST))?;
    Ok(paranoid_jpeg::probe(data, limits(0))
        .ok()
        .map(|info| Frame { width: info.width, height: info.height }))
}

/// The smallest scale whose output still covers `width × height` device pixels.
pub(crate) fn scale_for(frame: Frame, width: u32, height: u32) -> Scale {
    Scale::covering((frame.width, frame.height), width, height)
}

/// The colour transform, by the precedence above.
fn transform(info: &Info, params: &Dict) -> Transform {
    let wanted = match (info.adobe_transform, params.get(b"ColorTransform")) {
        (Some(flag), _) => flag != 0,
        (None, Some(Object::Int(0))) => false,
        (None, Some(Object::Int(1))) => true,
        (None, _) => info.components.len() == 3,
    };
    // Three components called R, G and B are that, as libjpeg has it.
    let wanted = wanted && info.color_space() != ColorSpace::Rgb;
    if wanted { Transform::Force } else { Transform::None }
}

/// The most memory decoding `info` at `scale` holds: each component's sample plane at the
/// scale, a progressive image's coefficients at full size, and the output.
fn memory(info: &Info, scale: Scale) -> u64 {
    let blocks = |side: u32| u64::from(side.div_ceil(8));
    let frame_blocks = blocks(info.width).saturating_mul(blocks(info.height));
    let size = u64::try_from(scale.eighths()).unwrap_or(8);
    let components = u64::try_from(info.components.len()).unwrap_or(u64::MAX);
    let plane = frame_blocks.saturating_mul(size.saturating_mul(size));
    let coefficients =
        if info.progressive { frame_blocks.saturating_mul(COEFFICIENT_BYTES) } else { 0 };
    let (w, h) = scale.output_size(info.width, info.height);
    let output = u64::from(w).saturating_mul(u64::from(h));
    plane.saturating_add(coefficients).saturating_add(output).saturating_mul(components)
}

/// Decodes `data` at `scale`, paying for it as above.
///
/// # Errors
/// [`Exhausted`] when the page's budget cannot pay for the decode.
pub(crate) fn decode(
    data: &[u8],
    params: &Dict,
    scale: Scale,
    budget: &mut Budget,
) -> Result<Outcome, Exhausted> {
    budget.spend(DECODE_COST)?;
    budget.spend(u64::try_from(data.len()).unwrap_or(u64::MAX).saturating_mul(PROBE_BYTE_COST))?;
    let Ok(info) = paranoid_jpeg::probe(data, limits(0)) else { return Ok(Outcome::Invalid) };
    if memory(&info, scale) > MAX_DECODE_BYTES {
        return Ok(Outcome::TooLarge);
    }
    let mut work = 0;
    let result = paranoid_jpeg::decode_metered(
        data,
        scale,
        transform(&info, params),
        false,
        limits(budget.remaining()),
        &mut work,
    );
    budget.spend(work)?;
    match result {
        Ok(image) => {
            let size = image.raster.size();
            let components = image.raster.channels().count();
            Ok(Outcome::Image(Decoded {
                width: size.width(),
                height: size.height(),
                components,
                samples: image.raster.into_samples(),
                complete: image.complete,
            }))
        }
        Err(Error::WorkLimit) => Err(Exhausted),
        Err(Error::OutOfMemory | Error::TooLarge { .. }) => Ok(Outcome::TooLarge),
        Err(Error::Truncated | Error::Unsupported(_) | Error::Corrupt(_)) => Ok(Outcome::Invalid),
    }
}
