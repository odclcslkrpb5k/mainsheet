//! Sampled images (ISO 32000-2 §8.9): image `XObject`s and inline images, their samples and
//! decode arrays, their colour spaces, and their masks: stencil masks (`/ImageMask`), explicit
//! masks and colour-key masks (`/Mask`), and soft masks (`/SMask`, with `/Matte`).
//!
//! An image is drawn from a tile: the part of it that can show, converted to RGB with an
//! opacity, and reduced by a whole factor per axis (averaging each block of samples) to about
//! the size it is drawn at, so a large image drawn small is smoothed rather than aliased, and
//! only what shows is ever converted. The raster core then paints the tile, each device pixel
//! showing the tile pixel under its centre.
//!
//! Every count comes from the document. Width and height are bounded before any arithmetic,
//! the budget is charged for every sample a tile reads before reading it, and the tile is
//! allocated fallibly. Samples missing from short data read as zero, and the image is noted
//! as damaged.

use mainsheet_pdf_syntax::{Decoded, Dict, Document, FilterError, ImageCodec, Object};
use mainsheet_raster::{Budget, Exhausted, Rgb};

use crate::colour::{Lookup, Space};
use crate::features::{Feature, Features};
use crate::interp::Transfer;
use crate::resources::Resources;

/// Widest or tallest image, in samples: 2^20, wider than any scanner or camera writes. The
/// budget bounds the samples actually read; this keeps index arithmetic far from overflow.
const MAX_SIDE: u32 = 1 << 20;
/// Most colour components a sample may have: `DeviceN`'s limit (ISO 32000-2 Annex C.2).
const MAX_COMPONENTS: usize = 32;
/// Budget per sample position a tile reads, before its components: placing it and averaging
/// it in. With the costs below, about what each takes in nanoseconds (tests/scaling.rs
/// measures every kind of image against every other attack).
const SAMPLE_COST: u64 = 2;
/// Budget per raw component read through a table (or a mask or colour-key sample).
const COMPONENT_COST: u64 = 1;
/// Budget per component read and decoded where there is no table.
const DECODED_COMPONENT_COST: u64 = 1;
/// Budget per sample converted through its colour space where there is no table.
const CONVERT_COST: u64 = 6;
/// Most samples a tile pixel reads along each axis: drawn much smaller than its samples, an
/// image is subsampled at evenly spaced points of each footprint, as `MuPDF` subsamples before
/// it filters, so a huge scan still draws within its page's budget.
const MAX_TAPS: u32 = 4;
/// Budget per colour-table entry: converting one colour through its space.
const TABLE_ENTRY_COST: u64 = 16;
/// Budget per image read, besides its data and tables: its dictionary and colour space.
const READ_COST: u64 = 64;

/// An image's samples, decoded from its filters, with their layout.
#[derive(Debug)]
pub(crate) struct Samples {
    pub(crate) width: u32,
    pub(crate) height: u32,
    bpc: u8,
    comps: usize,
    /// Bytes per row: every row starts on a byte boundary (§8.9.3).
    stride: usize,
    data: Vec<u8>,
    /// Per component, the decoded value of sample 0 and of the largest sample (`/Decode`).
    decode: Vec<[f64; 2]>,
}

impl Samples {
    fn new(
        width: u32,
        height: u32,
        bpc: u8,
        comps: usize,
        data: Vec<u8>,
        decode: Vec<[f64; 2]>,
    ) -> Option<Self> {
        let bits =
            usize::try_from(width).ok()?.checked_mul(comps)?.checked_mul(usize::from(bpc))?;
        let stride = bits.checked_add(7)? >> 3;
        Some(Self { width, height, bpc, comps, stride, data, decode })
    }

    /// Whether the data holds every row.
    fn complete(&self) -> bool {
        usize::try_from(self.height)
            .ok()
            .and_then(|h| h.checked_mul(self.stride))
            .is_some_and(|need| self.data.len() >= need)
    }

    /// The largest sample value.
    fn max(&self) -> u32 {
        1u32.checked_shl(u32::from(self.bpc)).map_or(u32::MAX, |v| v.saturating_sub(1)).max(1)
    }

    /// Component `c` of the sample at `(x, y)`, raw: zero where the data ran out.
    fn raw(&self, x: usize, y: usize, c: usize) -> u32 {
        let bpc = usize::from(self.bpc);
        let Some(bit) = x
            .checked_mul(self.comps)
            .and_then(|v| v.checked_add(c))
            .and_then(|v| v.checked_mul(bpc))
        else {
            return 0;
        };
        let Some(at) = y.checked_mul(self.stride).and_then(|r| r.checked_add(bit >> 3)) else {
            return 0;
        };
        let byte = |i: usize| self.data.get(i).map_or(0, |&b| u32::from(b));
        match self.bpc {
            8 => byte(at),
            16 => (byte(at) << 8) | byte(at.saturating_add(1)),
            _ => {
                let shift = 8usize.saturating_sub(bpc).saturating_sub(bit & 7);
                let shift = u32::try_from(shift).unwrap_or(0);
                (byte(at) >> shift) & self.max()
            }
        }
    }

    /// Component `c`'s raw sample mapped through its decode range.
    fn value(&self, raw: u32, c: usize) -> f64 {
        let [lo, hi] = self.decode.get(c).copied().unwrap_or([0.0, 1.0]);
        lo + f64::from(raw) * (hi - lo) / f64::from(self.max())
    }
}

/// How an image's samples become colour.
#[derive(Debug)]
enum Kind {
    /// A stencil mask: samples decoding to 0 paint the current fill colour, the rest nothing.
    Stencil,
    /// Colour in a colour space, with a table for each raw value when that is cheaper.
    Colour { space: Space, table: Table },
}

/// Raw samples to RGB, precomputed where the samples are small.
#[derive(Debug)]
enum Table {
    /// One component of up to 8 bits: the colour of each raw value.
    Single(Vec<[u8; 3]>),
    /// RGB of up to 8 bits a component: each component's byte for each raw value.
    Channels([Vec<u8>; 3]),
    /// Anything else, converted per sample.
    None,
}

/// What makes part of an image transparent.
#[derive(Debug)]
enum Alpha {
    Opaque,
    /// A colour-key mask: pixels whose every raw component lies in its range are not painted.
    Key(Vec<[u32; 2]>),
    /// An explicit mask: a stencil mask's samples, painted where they decode to 0.
    Mask(Samples),
    /// A soft mask: opacity from a greyscale image, and the colour the image was pre-blended
    /// with, if any (`/Matte`).
    Soft {
        samples: Samples,
        matte: Option<Vec<f64>>,
    },
}

/// An image read and decoded, ready to draw any number of times.
#[derive(Debug)]
pub(crate) struct Image {
    samples: Samples,
    kind: Kind,
    alpha: Alpha,
    /// The grid tiles are built on: the larger of the image's and its mask's size on each
    /// axis, so a mask finer than its image keeps its detail.
    pub(crate) grid: (u32, u32),
    /// Whether it asks to be interpolated (`/Interpolate`): smoothed however far enlarged.
    pub(crate) interpolate: bool,
    /// Budget per sample position a tile reads: what reading and converting one costs here.
    cost: u64,
}

/// Where an image comes from, which decides what its dictionary may name.
#[derive(Clone, Copy)]
pub(crate) enum Source<'r> {
    /// An image `XObject`: references are followed; names are not looked up in any
    /// resources, so a cached image means the same whoever draws it.
    XObject,
    /// An inline image: colour spaces may be named in the resources, but nothing may be a
    /// reference (§8.9.7), so no mask or palette stream is read on every inline image.
    Inline(&'r Resources),
}

/// Colour-space lookups for an image `XObject`: references followed, no resource names.
struct NoNames<'d, 'a>(&'d Document<'a>);

impl Lookup for NoNames<'_, '_> {
    fn resolve(&mut self, object: &Object) -> Object {
        self.0.resolve(object).unwrap_or(Object::Null)
    }

    fn stream_bytes(&mut self, object: &Object) -> Vec<u8> {
        if let Object::Stream(s) = object { self.0.stream_data(s).data } else { Vec::new() }
    }

    fn named(&mut self, _: &[u8]) -> Option<Object> {
        None
    }
}

/// Whether `object` holds a reference anywhere (bounded by the parser's nesting limit).
fn has_reference(object: &Object) -> bool {
    match object {
        Object::Ref(_) => true,
        Object::Array(items) => items.iter().any(has_reference),
        Object::Dict(dict) => dict.0.iter().any(|(_, v)| has_reference(v)),
        Object::Null
        | Object::Bool(_)
        | Object::Int(_)
        | Object::Real(_)
        | Object::String(_)
        | Object::Name(_)
        | Object::Stream(_) => false,
    }
}

/// The layout of samples decoded by an image codec (JPEG, JPEG 2000): their size and components,
/// a byte each; and what a JPEG 2000 file says that the dictionary may leave to it.
#[derive(Debug, Clone)]
pub(crate) struct Shape {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: usize,
    /// The colour space, where the dictionary has none.
    pub(crate) space: Option<Space>,
    /// Opacity, a byte a pixel, and the colour the others were blended with by it, if any.
    pub(crate) opacity: Option<(Vec<u8>, Option<Vec<f64>>)>,
    /// Smoothed however much it is enlarged, as if it had asked for `/Interpolate`: both oracles
    /// do so with JPEG 2000 images (measured 2026-12-22).
    pub(crate) smooth: bool,
}

/// Why an image is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unread {
    /// Its data is in a format not decoded yet (DCT, JPX, CCITT, JBIG2).
    Unsupported,
    /// Its dictionary does not describe an image.
    Invalid,
}

/// Reads an entry by its abbreviation (§8.9.7), which only inline images have, or else its full name.
fn entry(doc: &Document<'_>, dict: &Dict, full: &[u8], short: &[u8]) -> Option<Object> {
    let value = dict.get(short).or_else(|| dict.get(full))?;
    doc.resolve(value).ok().filter(|v| !matches!(v, Object::Null))
}

/// A positive whole number of samples, at most [`MAX_SIDE`].
fn side(value: Option<Object>) -> Option<u32> {
    let n = value?.as_int()?;
    u32::try_from(n).ok().filter(|n| (1..=MAX_SIDE).contains(n))
}

/// Reads an image from its dictionary and decoded data. Masks are read here too, once, and
/// their data is charged as the image's is.
pub(crate) fn read(
    doc: &Document<'_>,
    source: Source<'_>,
    dict: &Dict,
    decoded: Decoded,
    shape: Option<Shape>,
    budget: &mut Budget,
    features: &mut Features,
) -> Result<Result<Image, Unread>, Exhausted> {
    budget.spend(READ_COST)?;
    if decoded.problem == Some(FilterError::Unsupported) {
        return Ok(Err(Unread::Unsupported));
    }
    if matches!(source, Source::Inline(_)) && dict.0.iter().any(|(_, v)| has_reference(v)) {
        return Ok(Err(Unread::Invalid));
    }
    let damaged = decoded.problem.is_some();
    let get = |full, short| entry(doc, dict, full, short);
    let (Some(width), Some(height)) = (side(get(b"Width", b"W")), side(get(b"Height", b"H")))
    else {
        return Ok(Err(Unread::Invalid));
    };
    // Decoded JPEG samples have their own size at the scale they were decoded at.
    let (width, height) = shape.as_ref().map_or((width, height), |s| (s.width, s.height));
    let is = |full, short| matches!(get(full, short), Some(Object::Bool(true)));
    let smooth = is(b"Interpolate", b"I") || shape.as_ref().is_some_and(|s| s.smooth);
    let stencil = is(b"ImageMask", b"IM");
    if stencil && shape.is_some() {
        return Ok(Err(Unread::Invalid));
    }
    let decode_array = get(b"Decode", b"D").and_then(|d| crate::interp::number_array(&d));
    let image = if stencil {
        let decode = one_range(decode_array.as_deref());
        let Some(samples) = Samples::new(width, height, 1, 1, decoded.data, decode) else {
            return Ok(Err(Unread::Invalid));
        };
        Image::stencil(samples)
    } else {
        let bpc = match shape {
            Some(_) => Some(8),
            None => get(b"BitsPerComponent", b"BPC")
                .and_then(|b| b.as_int())
                .and_then(|b| u8::try_from(b).ok())
                .filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16)),
        };
        let Some(bpc) = bpc else { return Ok(Err(Unread::Invalid)) };
        let space = match get(b"ColorSpace", b"CS") {
            Some(cs) => image_space(doc, source, &cs, shape.as_ref(), features),
            None => shape.as_ref().and_then(|s| s.space.clone()),
        };
        let Some(space) = space else { return Ok(Err(Unread::Invalid)) };
        // An indexed lookup's bytes, a tint transform's data and program.
        budget.spend(space.read_cost())?;
        let comps = space.components();
        if comps == 0
            || comps > MAX_COMPONENTS
            || (bpc == 16 && matches!(space, Space::Indexed { .. }))
        {
            return Ok(Err(Unread::Invalid));
        }
        let max =
            f64::from(1u32.checked_shl(u32::from(bpc)).map_or(u32::MAX, |v| v.saturating_sub(1)));
        let default: Vec<[f64; 2]> = if matches!(space, Space::Indexed { .. }) {
            vec![[0.0, max]]
        } else {
            vec![[0.0, 1.0]; comps]
        };
        let decode = match decode_array {
            Some(d) if d.len() == comps.saturating_mul(2) => d.as_chunks::<2>().0.to_vec(),
            _ => default,
        };
        let Some(samples) = Samples::new(width, height, bpc, comps, decoded.data, decode) else {
            return Ok(Err(Unread::Invalid));
        };
        // A table pays for itself only when there are more samples than entries.
        let entries = u64::from(samples.max()).saturating_add(1);
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let table = if samples.bpc <= 8 && pixels >= entries {
            // Each entry converted once, through a tint transform if the space has one.
            let per_entry = TABLE_ENTRY_COST.saturating_add(space.convert_cost());
            budget.spend(entries.saturating_mul(per_entry))?;
            table(&space, &samples)
        } else {
            Table::None
        };
        let alpha = match (shape.and_then(|s| s.opacity), source) {
            (Some(own), _) => own_opacity(own, width, height, comps),
            (None, Source::XObject) => alpha(doc, dict, &space, &samples, budget, features)?,
            (None, Source::Inline(_)) => key_mask(doc, dict, &samples, features),
        };
        let grid = match &alpha {
            Alpha::Mask(m) | Alpha::Soft { samples: m, .. } => {
                (width.max(m.width), height.max(m.height))
            }
            Alpha::Opaque | Alpha::Key(_) => (width, height),
        };
        let cost = sample_cost(&table, &alpha, comps, space.convert_cost());
        Image {
            samples,
            kind: Kind::Colour { space, table },
            alpha,
            grid,
            interpolate: false,
            cost,
        }
    };
    let image = Image { interpolate: smooth, ..image };
    if damaged || !image.samples.complete() {
        features.add(Feature::Damaged);
    }
    Ok(Ok(image))
}

/// The decode array of a single component: as given, or the whole range.
fn one_range(given: Option<&[f64]>) -> Vec<[f64; 2]> {
    match given {
        Some([lo, hi]) => vec![[*lo, *hi]],
        _ => vec![[0.0, 1.0]],
    }
}

/// Budget per sample position a tile reads of an image converted through `table` and masked
/// by `alpha`, with `comps` colour components.
fn sample_cost(table: &Table, alpha: &Alpha, comps: usize, transform: u64) -> u64 {
    let comps = u64::try_from(comps).unwrap_or(u64::MAX);
    // Converting a sample: its components decoded, the conversion, and any tint transform.
    let convert = DECODED_COMPONENT_COST
        .saturating_mul(comps)
        .saturating_add(CONVERT_COST)
        .saturating_add(transform);
    let colour = match table {
        Table::Single(_) => COMPONENT_COST,
        Table::Channels(_) => COMPONENT_COST.saturating_mul(3),
        Table::None => convert,
    };
    let masking = match alpha {
        Alpha::Opaque => 0,
        Alpha::Key(_) => COMPONENT_COST.saturating_mul(comps),
        Alpha::Mask(_) => COMPONENT_COST,
        // A matte decodes every component again.
        Alpha::Soft { matte, .. } => {
            COMPONENT_COST.saturating_add(if matte.is_some() { convert } else { 0 })
        }
    };
    SAMPLE_COST.saturating_add(colour).saturating_add(masking)
}

/// An image's colour space, read through `source`'s names. Decoded JPEG samples (`shape`) win
/// over a colour space that disagrees with their component count, as other readers do: the
/// device space with as many components, noted as damaged. `None` if there is none.
fn image_space(
    doc: &Document<'_>,
    source: Source<'_>,
    cs: &Object,
    shape: Option<&Shape>,
    features: &mut Features,
) -> Option<Space> {
    let space = match source {
        Source::XObject => Space::parse(cs, &mut NoNames(doc), features),
        Source::Inline(resources) => Space::parse(cs, &mut (doc, resources), features),
    };
    match shape {
        Some(s) if s.components != space.components() => {
            features.add(Feature::Damaged);
            match s.components {
                1 => Some(Space::Gray),
                3 => Some(Space::Rgb),
                4 => Some(Space::Cmyk),
                _ => None,
            }
        }
        _ => Some(space),
    }
}

/// The opacity a JPEG 2000 file holds (`/SMaskInData`), which stands in for a soft mask.
fn own_opacity(
    (data, matte): (Vec<u8>, Option<Vec<f64>>),
    width: u32,
    height: u32,
    comps: usize,
) -> Alpha {
    let matte = matte.filter(|m| m.len() == comps);
    Samples::new(width, height, 8, 1, data, vec![[0.0, 1.0]])
        .map_or(Alpha::Opaque, |samples| Alpha::Soft { samples, matte })
}

/// The components of the colour space an image's dictionary names, and whether it is an index
/// into a palette.
pub(crate) fn named_space(doc: &Document<'_>, dict: &Dict) -> Option<(usize, bool)> {
    let cs = entry(doc, dict, b"ColorSpace", b"CS")?;
    // What is wrong with it is noted when the image is read.
    let space = image_space(doc, Source::XObject, &cs, None, &mut Features::default())?;
    Some((space.components(), matches!(space, Space::Indexed { .. })))
}

/// The precomputed conversion for `space`'s samples, where they are small enough to table.
fn table(space: &Space, samples: &Samples) -> Table {
    if samples.bpc > 8 {
        return Table::None;
    }
    let values = 0..=samples.max();
    match (space, samples.comps) {
        (_, 1) => {
            Table::Single(values.map(|raw| space.image_rgb(&[samples.value(raw, 0)]).0).collect())
        }
        // A CalRGB image's samples are taken as RGB, as PDFium converts an image line.
        (Space::Rgb | Space::CalRgb(_), 3) => Table::Channels(
            [0, 1, 2].map(|c| values.clone().map(|raw| byte(samples.value(raw, c))).collect()),
        ),
        _ => Table::None,
    }
}

/// A value in 0..=255, rounded to a byte.
fn round_byte(v: f64) -> u8 {
    byte(v / 255.0)
}

/// A component in 0..=1 as a byte.
fn byte(v: f64) -> u8 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped above to 0..=255 after scaling"
    )]
    let b = (v * 255.0).round() as u8;
    b
}

/// A mask's samples, whether they are in a format not drawn, and their size when an image codec
/// gave them (eight bits, one component).
type MaskSamples = (Vec<u8>, bool, Option<(u32, u32)>);

fn mask_samples(
    doc: &Document<'_>,
    s: &mainsheet_pdf_syntax::Stream,
    budget: &mut Budget,
    features: &mut Features,
) -> Result<MaskSamples, Exhausted> {
    let image = crate::jbig2::settle(doc, &s.dict, doc.image_data(s), budget)?;
    budget.spend_usize(image.data.data.len() / 64)?;
    let mut unsupported = image.data.problem == Some(FilterError::Unsupported);
    note_mask_problem(image.data.problem, features);
    let mut size = None;
    let mut data = image.data.data;
    if let Some((ImageCodec::Jpx, _)) = image.codec {
        let reduce = crate::jpx::probe(&data, budget)?
            .map_or(0, |info| crate::jpx::reduction(info, u32::MAX, u32::MAX));
        // The first of its colours, whatever they are.
        let wanted = crate::jpx::Wanted { space: Some((1, false)), opacity: 0 };
        match crate::jpx::decode(&data, reduce, wanted, budget)? {
            crate::jpx::Outcome::Image(j) => {
                if !j.complete {
                    features.add(Feature::Damaged);
                }
                size = Some((j.width, j.height));
                data = j.samples;
            }
            crate::jpx::Outcome::Beyond => {
                features.add(Feature::Image);
                unsupported = true;
            }
            crate::jpx::Outcome::Invalid => {
                features.add(Feature::Damaged);
                unsupported = true;
            }
        }
    } else if let Some((_, params)) = image.codec {
        match crate::jpeg::decode(&data, &params, paranoid_jpeg::Scale::Full, budget)? {
            crate::jpeg::Outcome::Image(j) if j.components == 1 => {
                if !j.complete {
                    features.add(Feature::Damaged);
                }
                size = Some((j.width, j.height));
                data = j.samples;
            }
            crate::jpeg::Outcome::TooLarge => {
                features.add(Feature::Image);
                unsupported = true;
            }
            crate::jpeg::Outcome::Image(_) | crate::jpeg::Outcome::Invalid => {
                features.add(Feature::Damaged);
                unsupported = true;
            }
        }
    }
    Ok((data, unsupported, size))
}

/// The image's mask, from `/SMask` (which wins, §11.6.5.3) or `/Mask`. A mask in a format not
/// decoded yet is left out, so the image is drawn opaque, and noted; a mask whose data is
/// short reads zeros for the rest, as the image does.
fn alpha(
    doc: &Document<'_>,
    dict: &Dict,
    space: &Space,
    image: &Samples,
    budget: &mut Budget,
    features: &mut Features,
) -> Result<Alpha, Exhausted> {
    let get = |key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
    if let Some(Object::Stream(s)) = get(b"SMask") {
        let mask_get = |full: &[u8]| entry(doc, &s.dict, full, full);
        let (data, unsupported, size) = mask_samples(doc, &s, budget, features)?;
        let (width, height, bpc) = match size {
            Some((w, h)) => (Some(w), Some(h), Some(8)),
            None => (
                side(mask_get(b"Width")),
                side(mask_get(b"Height")),
                mask_get(b"BitsPerComponent")
                    .and_then(|b| b.as_int())
                    .and_then(|b| u8::try_from(b).ok())
                    .filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16)),
            ),
        };
        let decode =
            match mask_get(b"Decode").and_then(|d| crate::interp::number_array(&d)).as_deref() {
                Some([lo, hi]) => vec![[*lo, *hi]],
                _ => vec![[0.0, 1.0]],
            };
        let matte = mask_get(b"Matte")
            .and_then(|m| crate::interp::number_array(&m))
            .filter(|m| m.len() == space.components());
        return Ok(match (width, height, bpc) {
            (Some(w), Some(h), Some(bpc)) if !unsupported => {
                Samples::new(w, h, bpc, 1, data, decode)
                    .map_or(Alpha::Opaque, |samples| Alpha::Soft { samples, matte })
            }
            _ => Alpha::Opaque,
        });
    }
    match get(b"Mask") {
        Some(Object::Stream(s)) => {
            let mask_get = |full: &[u8]| entry(doc, &s.dict, full, full);
            let (data, unsupported, size) = mask_samples(doc, &s, budget, features)?;
            let decode = match mask_get(b"Decode")
                .and_then(|d| crate::interp::number_array(&d))
                .as_deref()
            {
                Some([lo, hi]) => vec![[*lo, *hi]],
                _ => vec![[0.0, 1.0]],
            };
            let (width, height) = size.map_or_else(
                || (side(mask_get(b"Width")), side(mask_get(b"Height"))),
                |(w, h)| (Some(w), Some(h)),
            );
            if matches!(mask_get(b"ImageMask"), Some(Object::Bool(true))) {
                // An image mask is one bit a sample (§8.9.6.3), painted where it decodes to 0: a
                // JPEG cannot be one.
                return Ok(match (width, height) {
                    (Some(w), Some(h)) if !unsupported && size.is_none() => {
                        Samples::new(w, h, 1, 1, data, decode).map_or(Alpha::Opaque, Alpha::Mask)
                    }
                    _ => Alpha::Opaque,
                });
            }
            // A mask that is not flagged as an image mask is a greyscale image: both oracles
            // take its samples as opacity, as a soft mask's (pdf.js issue 6621: a 1-bit
            // DeviceGray mask on a JPEG, white where the seal shows).
            let bpc = if size.is_some() {
                Some(8)
            } else {
                mask_get(b"BitsPerComponent")
                    .and_then(|b| b.as_int())
                    .and_then(|b| u8::try_from(b).ok())
                    .filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16))
            };
            Ok(match (width, height, bpc) {
                (Some(w), Some(h), Some(bpc)) if !unsupported => {
                    Samples::new(w, h, bpc, 1, data, decode)
                        .map_or(Alpha::Opaque, |samples| Alpha::Soft { samples, matte: None })
                }
                _ => Alpha::Opaque,
            })
        }
        _ => Ok(key_mask(doc, dict, image, features)),
    }
}

/// A colour-key mask (`/Mask` as an array of ranges), or opaque.
fn key_mask(doc: &Document<'_>, dict: &Dict, image: &Samples, features: &mut Features) -> Alpha {
    match dict.get(b"Mask").and_then(|v| doc.resolve(v).ok()) {
        Some(Object::Array(ranges)) => {
            let limit = image.max();
            let ranges: Option<Vec<u32>> = ranges
                .iter()
                .map(|r| {
                    doc.resolve(r)
                        .ok()?
                        .as_int()
                        .map(|v| u32::try_from(v.max(0)).unwrap_or(u32::MAX).min(limit))
                })
                .collect();
            match ranges {
                Some(r) if r.len() == image.comps.saturating_mul(2) => {
                    Alpha::Key(r.as_chunks::<2>().0.to_vec())
                }
                _ => {
                    features.add(Feature::Damaged);
                    Alpha::Opaque
                }
            }
        }
        _ => Alpha::Opaque,
    }
}

/// Notes a mask whose data did not decode cleanly: in a format not decoded yet, or damaged.
fn note_mask_problem(problem: Option<FilterError>, features: &mut Features) {
    match problem {
        None => {}
        Some(FilterError::Unsupported) => features.add(Feature::Image),
        Some(_) => features.add(Feature::Damaged),
    }
}

/// One axis of a tile: the image's `grid` samples resampled to `size` tile pixels (fewer when
/// the image is drawn smaller than its samples, otherwise as many), of which `from..to` are
/// built.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Axis {
    pub(crate) grid: u32,
    pub(crate) size: u32,
    pub(crate) from: u32,
    pub(crate) to: u32,
}

impl Axis {
    /// How many (sample, weight) pairs [`Axis::weights`] lists, at most: counted without
    /// listing them, in one pass over the tile pixels (no more than a page's width or height).
    fn reads(&self) -> u64 {
        if self.step() > f64::from(MAX_TAPS) {
            let pixels = u64::from(self.to.saturating_sub(self.from));
            return pixels.saturating_mul(u64::from(MAX_TAPS));
        }
        (self.from..self.to)
            .map(|i| {
                let (_, _, first, last) = self.footprint(i);
                u64::from(last.saturating_sub(first))
            })
            .fold(0u64, u64::saturating_add)
    }

    /// Grid samples per tile pixel.
    fn step(&self) -> f64 {
        f64::from(self.grid) / f64::from(self.size.max(1))
    }

    /// Tile pixel `i`'s footprint on the grid, `lo..hi`, and the samples it touches,
    /// `first..last`.
    fn footprint(&self, i: u32) -> (f64, f64, u32, u32) {
        let (step, end) = (self.step(), f64::from(self.grid));
        let lo = (f64::from(i) * step).clamp(0.0, end);
        let hi = ((f64::from(i) + 1.0) * step).clamp(0.0, end);
        let first = crate::interp::whole(lo, 0, self.grid);
        let last = crate::interp::whole(hi.ceil(), 0, self.grid);
        (lo, hi, first, last)
    }

    /// For each tile pixel `from..to`, the grid samples its footprint covers, each with the
    /// length of the overlap: a box filter, exact at fractional ratios. A footprint wider than
    /// [`MAX_TAPS`] samples is read at that many evenly spaced points instead, equally weighted.
    fn weights(&self) -> Vec<Vec<(u32, f64)>> {
        let taps = f64::from(MAX_TAPS);
        let subsample = self.step() > taps;
        (self.from..self.to)
            .map(|i| {
                let (lo, hi, first, last) = self.footprint(i);
                if subsample {
                    let gap = (hi - lo) / taps;
                    let end = self.grid.saturating_sub(1);
                    return (0..MAX_TAPS)
                        .map(|t| {
                            let at = lo + (f64::from(t) + 0.5) * gap;
                            (crate::interp::whole(at, 0, end), gap)
                        })
                        .collect();
                }
                (first..last)
                    .filter_map(|k| {
                        let k0 = f64::from(k);
                        let w = hi.min(k0 + 1.0) - lo.max(k0);
                        (w > 0.0).then_some((k, w))
                    })
                    .collect()
            })
            .collect()
    }
}

/// The part of an image a tile holds, on each axis.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Region {
    pub(crate) x: Axis,
    pub(crate) y: Axis,
}

impl Image {
    /// A stencil mask (`/ImageMask`): one bit a sample, painting the fill colour.
    fn stencil(samples: Samples) -> Self {
        let grid = (samples.width, samples.height);
        let cost = SAMPLE_COST.saturating_add(COMPONENT_COST);
        Self { samples, kind: Kind::Stencil, alpha: Alpha::Opaque, grid, interpolate: false, cost }
    }

    /// The bytes its samples and masks hold.
    pub(crate) fn bytes(&self) -> usize {
        let mask = match &self.alpha {
            Alpha::Mask(m) | Alpha::Soft { samples: m, .. } => m.data.len(),
            Alpha::Opaque | Alpha::Key(_) => 0,
        };
        self.samples.data.len().saturating_add(mask)
    }

    /// Whether it has a soft mask of its own.
    pub(crate) fn is_softly_masked(&self) -> bool {
        matches!(self.alpha, Alpha::Soft { .. })
    }

    pub(crate) fn is_stencil(&self) -> bool {
        matches!(self.kind, Kind::Stencil)
    }

    /// Builds the tile for `region`: RGBA, each pixel the opacity-weighted average of the
    /// samples under its footprint. A stencil mask paints `fill`. Its width and height are
    /// the lengths of the region's ranges.
    pub(crate) fn tile(
        &self,
        region: Region,
        fill: Rgb,
        transfer: Option<&Transfer>,
        budget: &mut Budget,
    ) -> Result<Option<(Vec<u8>, u32, u32)>, Exhausted> {
        let Region { x, y } = region;
        if x.from >= x.to || y.from >= y.to {
            return Ok(None);
        }
        // Paid for before the weights are even listed: a huge image's lists are long.
        budget.spend(x.reads().saturating_mul(y.reads()).saturating_mul(self.cost))?;
        let (xw, yw) = (x.weights(), y.weights());
        let (columns, rows) = (xw.len(), yw.len());
        let Some(len) = columns.checked_mul(rows).and_then(|n| n.checked_mul(4)) else {
            return Err(Exhausted);
        };
        let mut out = Vec::new();
        if out.try_reserve_exact(len).is_err() {
            return Err(Exhausted);
        }
        let (gw, gh) = self.grid;
        // One grid row filtered across: opacity-weighted red, green, blue, and opacity, per
        // tile column. A grid row on the boundary between two tile rows is filtered once.
        let mut filtered: Option<(u32, Vec<[f64; 4]>)> = None;
        let mut sums = vec![[0.0f64; 4]; columns];
        let widths: Vec<f64> = xw.iter().map(|w| w.iter().map(|(_, w)| w).sum()).collect();
        for row in &yw {
            sums.fill([0.0; 4]);
            let height: f64 = row.iter().map(|(_, w)| w).sum();
            for &(gy, wy) in row {
                if filtered.as_ref().is_none_or(|(at, _)| *at != gy) {
                    let mut line = vec![[0.0f64; 4]; columns];
                    for (cell, weights) in line.iter_mut().zip(&xw) {
                        for &(gx, wx) in weights {
                            let (rgb, a) = self.pixel(gx, gy, gw, gh, fill);
                            let rgb = transfer.map_or(rgb, |t| t.apply(Rgb(rgb)).0);
                            let a = f64::from(a) * wx;
                            for (s, c) in cell.iter_mut().zip(rgb) {
                                *s += f64::from(c) * a;
                            }
                            if let Some(s) = cell.get_mut(3) {
                                *s += a;
                            }
                        }
                    }
                    filtered = Some((gy, line));
                }
                if let Some((_, line)) = &filtered {
                    for (sum, cell) in sums.iter_mut().zip(line) {
                        for (s, c) in sum.iter_mut().zip(cell) {
                            *s += c * wy;
                        }
                    }
                }
            }
            for (&[r, g, b, a], width) in sums.iter().zip(&widths) {
                let colour = |c: f64| if a > 0.0 { round_byte(c / a) } else { 0 };
                let area = width * height;
                let opacity = if area > 0.0 { round_byte(a / area) } else { 0 };
                out.extend_from_slice(&[colour(r), colour(g), colour(b), opacity]);
            }
        }
        let (Ok(width), Ok(height)) = (u32::try_from(columns), u32::try_from(rows)) else {
            return Ok(None);
        };
        Ok(Some((out, width, height)))
    }

    /// The colour and opacity of grid pixel `(x, y)` on a `gw` × `gh` grid.
    fn pixel(&self, x: u32, y: u32, gw: u32, gh: u32, fill: Rgb) -> ([u8; 3], u8) {
        let at = |samples: &Samples| (scale(x, samples.width, gw), scale(y, samples.height, gh));
        let image = &self.samples;
        let (sx, sy) = at(image);
        let (space, table) = match &self.kind {
            Kind::Stencil => {
                let painted = image.value(image.raw(sx, sy, 0), 0) < 0.5;
                return (fill.0, if painted { u8::MAX } else { 0 });
            }
            Kind::Colour { space, table } => (space, table),
        };
        let mut opacity = u8::MAX;
        let mut matte = None;
        match &self.alpha {
            Alpha::Opaque => {}
            Alpha::Key(ranges) => {
                let keyed = ranges.iter().enumerate().all(|(c, [lo, hi])| {
                    let v = image.raw(sx, sy, c);
                    *lo <= v && v <= *hi
                });
                if keyed {
                    opacity = 0;
                }
            }
            Alpha::Mask(m) => {
                let (mx, my) = at(m);
                if m.value(m.raw(mx, my, 0), 0) >= 0.5 {
                    opacity = 0;
                }
            }
            Alpha::Soft { samples: m, matte: pre } => {
                let (mx, my) = at(m);
                let a = m.value(m.raw(mx, my, 0), 0);
                opacity = byte(a);
                matte = pre.as_deref().map(|pre| (pre, a));
            }
        }
        if opacity == 0 {
            return ([0; 3], 0);
        }
        (self.colour(space, table, sx, sy, matte), opacity)
    }

    /// The RGB colour of the image sample at `(x, y)`; with a matte and the sample's opacity,
    /// recovered from its pre-blending in the image's own colour space (§11.6.5.3):
    /// c = m + (c′ − m) / a.
    fn colour(
        &self,
        space: &Space,
        table: &Table,
        x: usize,
        y: usize,
        matte: Option<(&[f64], f64)>,
    ) -> [u8; 3] {
        let s = &self.samples;
        let index = |raw: u32| usize::try_from(raw).unwrap_or(usize::MAX);
        if matches!(space, Space::Lab { .. }) {
            // PDFium converts a Lab image from its samples scaled to bytes, by fixed rules
            // (colour::lab_sample): its Decode array and a matte are not used.
            let byte = |c: usize| {
                let scaled = u64::from(s.raw(x, y, c))
                    .saturating_mul(255)
                    .checked_div(u64::from(s.max()))
                    .unwrap_or(0);
                u8::try_from(scaled).unwrap_or(u8::MAX)
            };
            return crate::colour::lab_sample(byte(0), byte(1), byte(2)).0;
        }
        let table = if matte.is_some() { &Table::None } else { table };
        match table {
            Table::Single(colours) => colours.get(index(s.raw(x, y, 0))).copied().unwrap_or([0; 3]),
            Table::Channels(channels) => {
                let mut rgb = [0u8; 3];
                for ((out, channel), c) in rgb.iter_mut().zip(channels).zip(0..) {
                    *out = channel.get(index(s.raw(x, y, c))).copied().unwrap_or(0);
                }
                rgb
            }
            Table::None => {
                let mut comps = [0.0; MAX_COMPONENTS];
                for (c, v) in comps.iter_mut().enumerate().take(s.comps) {
                    *v = s.value(s.raw(x, y, c), c);
                    if let Some((pre, a)) = matte
                        && let Some(m) = pre.get(c)
                        && a > 0.0
                    {
                        *v = m + (*v - m) / a;
                    }
                }
                space.image_rgb(comps.get(..s.comps).unwrap_or_default()).0
            }
        }
    }
}

/// `x` of `0..grid` scaled to `0..size`, as an index (nearest sample).
fn scale(x: u32, size: u32, grid: u32) -> usize {
    let scaled =
        u64::from(x).saturating_mul(u64::from(size)).checked_div(u64::from(grid)).unwrap_or(0);
    usize::try_from(scaled).unwrap_or(usize::MAX)
}
