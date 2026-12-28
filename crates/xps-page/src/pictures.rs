//! The pictures of a document (ECMA-388 §9.1.5 and §15.3), decoded: kept from page to page, up to a bound.

use std::collections::BTreeMap;

use crate::Error;
use crate::directory::{self, CM_PER_INCH};
use mainsheet_color::cmyk_bytes_to_rgb;
use mainsheet_color::icc::{Profile, Quick};
use mainsheet_raster::{Budget, Picture, Samples};
use mainsheet_xps_syntax::{Error as SyntaxError, Kind, MAX_PART, Meter, Package, PartId};
use paranoid_jpeg::{Scale, Transform};

/// The most bytes of pictures that are kept (docs/plan-xps.md §5). Beyond it all are let go, and decoded again when they
/// are needed.
const KEPT: usize = 256 << 20;
/// The most pixels of a picture: an A3 sheet at 600 dots an inch has 70 million, which a JPEG may, as it can be decoded
/// smaller. Of the other kinds half of that, for their samples are held twice while they are decoded.
const MOST_JPEG: u64 = 1 << 26;
const MOST_PIXELS: u64 = 1 << 25;
/// The longest side of a picture.
const MOST_SIDE: u32 = 65_535;
/// The most memory that decoding a JPEG may take.
const MOST_WORKING: u64 = 256 << 20;
/// The most bytes of a colour profile that is a part of its own; those with tables for printing have some 2 MB.
const MOST_PROFILE: usize = 16 << 20;

/// Resolution of a picture that states none (§13.4.1).
const USUAL_DPI: f64 = 96.0;
/// Units of the format to the inch: a viewbox is in these.
const UNITS_PER_INCH: f64 = 96.0;
/// Inches to the metre, which PNG counts by.
const INCHES_PER_METRE: f64 = 1.0 / 0.0254;

/// Units of work for each byte of a picture's file that is looked through for what is said beside its samples.
const LOOK_WORK: usize = 8;
/// Units of work for each byte of a picture whose colours are changed: from ink, by a profile, or by an opacity. (Measured:
/// 2.8 ns, 1.3 ns and 0.4 ns.)
const INK_WORK: usize = 3;
const PROFILE_WORK: usize = 2;
const OPACITY_WORK: usize = 1;
/// Units of work for making a profile's tables.
const TABLES_WORK: u64 = 1 << 19;

/// What the bytes of a JPEG begin with, and of a PNG. (TIFF is told by its directory.)
const JPEG: &[u8] = &[0xFF, 0xD8];
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A picture, ready to paint with.
#[derive(Debug)]
pub(crate) struct Image {
    pub(crate) picture: Picture,
    /// Its pixels for each unit of the format, across and down.
    pub(crate) per_unit: (f64, f64),
    /// It has a profile that is not used.
    pub(crate) is_off_colour: bool,
    /// Of a JPEG that was decoded smaller than it can be, eighths of its size.
    eighths: Option<usize>,
    /// Pixels each way, as stored.
    full: (u32, u32),
}

#[derive(Debug, Default)]
pub(crate) struct Pictures {
    /// By part, and the part of its colour profile. `None` for one that cannot be shown.
    known: BTreeMap<(PartId, Option<PartId>), Option<Image>>,
    bytes: usize,
}

/// A picture as it comes from a decoder.
struct Decoded {
    width: u32,
    height: u32,
    /// Bytes a pixel, the opacity among them.
    channels: usize,
    has_opacity: bool,
    data: Vec<u8>,
    /// How opaque each pixel is, where that is not among its bytes: beside ink.
    beside: Option<Vec<u8>>,
    dpi: Option<(f64, f64)>,
    profile: Option<Vec<u8>>,
    /// As stored, and which part of that it was decoded at.
    full: (u32, u32),
    scale: f64,
    /// The same in eighths, if it could be decoded larger.
    eighths: Option<usize>,
}

fn whole(raster: paranoid_pixels::Raster) -> Decoded {
    let (size, channels) = (raster.size(), raster.channels());
    Decoded {
        width: size.width(),
        height: size.height(),
        channels: channels.count(),
        has_opacity: channels.alpha(),
        data: raster.into_samples(),
        beside: None,
        dpi: None,
        profile: None,
        full: (size.width(), size.height()),
        scale: 1.0,
        eighths: None,
    }
}

/// How large the picture is shown, in pixels of the device, if one of its units is `units` of them.
fn shown(full: (u32, u32), dpi: Option<(f64, f64)>, units: (f64, f64)) -> (u32, u32) {
    let (across, down) = dpi.unwrap_or((USUAL_DPI, USUAL_DPI));
    let side = |pixels: u32, dpi: f64, unit: f64| {
        crate::brushes::whole((f64::from(pixels) * UNITS_PER_INCH / dpi * unit).ceil())
    };
    (side(full.0, across, units.0), side(full.1, down, units.1))
}

/// The most memory that decoding a JPEG takes: its samples at the size it is decoded at, with the output beside them, and all
/// coefficients of one that comes in several passes.
fn working(info: &paranoid_jpeg::Info, scale: Scale) -> u64 {
    /// Pixels along a side of a block; and bytes of a block's coefficients, 64 of two bytes.
    const BLOCK: u32 = 8;
    const COEFFICIENTS: u64 = 128;
    let blocks = |side: u32| u64::from(side.div_ceil(BLOCK));
    let all = blocks(info.width).saturating_mul(blocks(info.height));
    let side = u64::try_from(scale.eighths()).unwrap_or(BLOCK.into());
    let samples = all.saturating_mul(side.saturating_mul(side)).saturating_mul(2);
    let coefficients = if info.progressive { all.saturating_mul(COEFFICIENTS) } else { 0 };
    let channels = u64::try_from(info.components.len()).unwrap_or(u64::MAX);
    samples.saturating_add(coefficients).saturating_mul(channels)
}

/// Decodes a JPEG, no smaller than it is shown.
fn jpeg(data: &[u8], units: (f64, f64), budget: &mut Budget) -> Result<Option<Decoded>, Error> {
    use paranoid_jpeg::Error as Fault;
    let limits =
        |max_work| paranoid_jpeg::Limits { max_side: MOST_SIDE, max_pixels: MOST_JPEG, max_work };
    // Looking through it takes no more than this, whatever is in it.
    budget.spend_usize(data.len())?;
    let info = match paranoid_jpeg::probe(data, limits(budget.remaining())) {
        Ok(info) => info,
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Err(_) => return Ok(None),
    };
    // What EXIF says goes before what JFIF says (§9.1.5.1).
    let jfif = info.density.and_then(|density| {
        let scale = match density.unit {
            1 => 1.0,
            2 => CM_PER_INCH,
            _ => return None,
        };
        Some((f64::from(density.x) * scale, f64::from(density.y) * scale))
    });
    let dpi = info.exif.as_deref().and_then(directory::resolution).or(jfif);
    let full = (info.width, info.height);
    let (width, height) = shown(full, dpi, units);
    // Or as large as there is memory for: blurred when it is seen larger than that.
    let wanted = Scale::covering(full, width, height);
    let may = |scale: &Scale| {
        scale.eighths() <= wanted.eighths() && working(&info, *scale) <= MOST_WORKING
    };
    let sizes = [Scale::Full, Scale::Half, Scale::Quarter, Scale::Eighth];
    let Some(scale) = sizes.into_iter().find(may) else { return Ok(None) };
    // Adobe's programs write ink the other way round, and say who they are.
    let is_inverted = info.components.len() == 4 && info.adobe_transform.is_some();
    let mut work = 0;
    let limits = limits(budget.remaining());
    let image =
        paranoid_jpeg::decode_metered(data, scale, Transform::Auto, is_inverted, limits, &mut work);
    budget.spend(work)?;
    match image {
        Ok(image) if image.complete => Ok(Some(Decoded {
            dpi,
            profile: info.icc,
            full,
            eighths: (scale == wanted && scale != Scale::Full).then(|| scale.eighths()),
            scale: f64::from(u8::try_from(scale.eighths()).unwrap_or(8)) / 8.0,
            ..whole(image.raster)
        })),
        Err(Fault::WorkLimit) => Err(Error::Exhausted),
        Err(Fault::OutOfMemory) => Err(Error::OutOfMemory),
        Ok(_)
        | Err(
            Fault::Truncated | Fault::Unsupported(_) | Fault::Corrupt(_) | Fault::TooLarge { .. },
        ) => Ok(None),
    }
}

fn png(data: &[u8], budget: &mut Budget) -> Result<Option<Decoded>, Error> {
    use paranoid_png::Error as Fault;
    /// Where a PNG says how many bits its samples have.
    const DEPTH: usize = 24;
    // Those of 16 bits take twice as much until they are cut to 8.
    let half = u64::from(data.get(DEPTH) == Some(&16));
    let limits = |max_work| paranoid_png::Limits {
        max_side: MOST_SIDE,
        max_pixels: MOST_PIXELS.checked_div(half.saturating_add(1)).unwrap_or(0),
        max_work,
    };
    let mut work = 0;
    let image = paranoid_png::decode_metered(data, limits(budget.remaining()), &mut work);
    budget.spend(work)?;
    let image = match image {
        Ok(image) if image.complete => image,
        Err(Fault::WorkLimit) => return Err(Error::Exhausted),
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Ok(_)
        | Err(
            Fault::Truncated | Fault::Unsupported(_) | Fault::Corrupt(_) | Fault::TooLarge { .. },
        ) => return Ok(None),
    };
    // Walked once more for what is said beside the samples.
    let mut work = 0;
    let info = paranoid_png::probe_metered(data, limits(budget.remaining()), &mut work);
    budget.spend(work)?;
    let info = match info {
        Ok(info) => info,
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Err(_) => return Ok(None),
    };
    // Of a density without a unit only the proportion is known, and nobody goes by it.
    let dpi = info.density.filter(|density| density.unit == 1).map(|density| {
        (f64::from(density.x) / INCHES_PER_METRE, f64::from(density.y) / INCHES_PER_METRE)
    });
    Ok(Some(Decoded { dpi, profile: info.icc, ..whole(image.raster) }))
}

fn tiff(data: &mut [u8], budget: &mut Budget) -> Result<Option<Decoded>, Error> {
    use paranoid_tiff::Error as Fault;
    budget.spend_usize(data.len().saturating_mul(LOOK_WORK))?;
    let Some(only) = directory::only_first(data) else { return Ok(None) };
    let limits =
        |max_work| paranoid_tiff::Limits { max_side: MOST_SIDE, max_pixels: MOST_PIXELS, max_work };
    // One directory is read, and the profile copied: paid for above.
    let info = match paranoid_tiff::probe(data, limits(budget.remaining())) {
        Ok(info) => info,
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Err(_) => return Ok(None),
    };
    let mut work = 0;
    let image = paranoid_tiff::decode_metered(data, limits(budget.remaining()), &mut work);
    budget.spend(work)?;
    let mut decoded = match image {
        Ok(image) if image.complete => Decoded { beside: image.alpha, ..whole(image.raster) },
        Err(Fault::WorkLimit) => return Err(Error::Exhausted),
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Ok(_)
        | Err(
            Fault::Truncated | Fault::Unsupported(_) | Fault::Corrupt(_) | Fault::TooLarge { .. },
        ) => return Ok(None),
    };
    if decoded.has_opacity && !only.names_extra {
        budget.spend_usize(decoded.data.len())?;
        for pixel in decoded.data.chunks_exact_mut(decoded.channels.max(1)) {
            if let Some(opacity) = pixel.last_mut() {
                *opacity = u8::MAX;
            }
        }
    }
    decoded.dpi = info.resolution.map(|resolution| {
        // Without a unit they are inches (M2.26).
        let scale = if resolution.unit == Some(3) { CM_PER_INCH } else { 1.0 };
        let ratio = |(above, below): (u32, u32)| f64::from(above) / f64::from(below) * scale;
        (ratio(resolution.x), ratio(resolution.y))
    });
    decoded.profile = info.icc;
    Ok(Some(decoded))
}

/// Whether a profile's colours are those of sRGB, but for rounding: then nothing has to be done.
fn is_srgb(profile: &Profile) -> bool {
    /// From one value to the next that is tried: nine of each channel.
    const STEP: usize = 31;
    let near = |value: u8, shown: u8| value.abs_diff(shown) <= 1;
    let tried = || (0..=u8::MAX).step_by(STEP);
    if profile.components() == 1 {
        return (0..=u8::MAX).all(|v| profile.to_srgb(&[v]).iter().all(|shown| near(v, *shown)));
    }
    tried().all(|red| {
        tried().all(|green| {
            tried().all(|blue| {
                let device = [red, green, blue];
                device
                    .iter()
                    .zip(profile.to_srgb(&device))
                    .all(|(value, shown)| near(*value, shown))
            })
        })
    })
}

/// Changes the colours of a picture as a profile has them; `false` if it is not for such a picture.
fn convert(decoded: &mut Decoded, profile: &[u8], budget: &mut Budget) -> Result<bool, Error> {
    budget.spend_usize(profile.len())?;
    let Some(profile) = Profile::parse(profile) else { return Ok(false) };
    let colours = decoded.channels.saturating_sub(usize::from(decoded.has_opacity));
    if profile.components() != colours {
        return Ok(false);
    }
    budget.spend(TABLES_WORK)?;
    if is_srgb(&profile) {
        return Ok(true);
    }
    budget.spend_usize(decoded.data.len().saturating_mul(PROFILE_WORK))?;
    let pixels = decoded.data.chunks_exact_mut(decoded.channels.max(1));
    if let Some(quick) = Quick::new(&profile) {
        for colour in pixels.filter_map(<[u8]>::first_chunk_mut::<3>) {
            *colour = quick.to_srgb(*colour);
        }
    } else {
        // Grey stays grey: any of its three channels.
        let greys: [u8; 256] = std::array::from_fn(|value| {
            let [grey, ..] = profile.to_srgb(&[u8::try_from(value).unwrap_or(u8::MAX)]);
            grey
        });
        for grey in pixels.filter_map(<[u8]>::first_mut) {
            *grey = greys.get(usize::from(*grey)).copied().unwrap_or(0);
        }
    }
    Ok(true)
}

/// Four inks to three colours, in place; and to four bytes where there is an opacity beside them.
fn from_ink(decoded: &mut Decoded) {
    let count = decoded.data.len() / 4;
    if let Some(beside) = decoded.beside.take() {
        for (pixel, opacity) in decoded.data.as_chunks_mut::<4>().0.iter_mut().zip(beside) {
            let [cyan, magenta, yellow, black] = *pixel;
            let [red, green, blue] = cmyk_bytes_to_rgb(cyan, magenta, yellow, black);
            *pixel = [red, green, blue, opacity];
        }
        decoded.has_opacity = true;
        return;
    }
    for pixel in 0..count {
        let (from, to) = (pixel.saturating_mul(4), pixel.saturating_mul(3));
        let ink = decoded.data.get(from..).and_then(<[u8]>::first_chunk::<4>).copied();
        let [cyan, magenta, yellow, black] = ink.unwrap_or_default();
        if let Some(place) = decoded.data.get_mut(to..).and_then(<[u8]>::first_chunk_mut::<3>) {
            *place = cmyk_bytes_to_rgb(cyan, magenta, yellow, black);
        }
    }
    decoded.data.truncate(count.saturating_mul(3));
    decoded.channels = 3;
}

/// The bytes of a part; `None` if it is not there or broken in a way that is not the page's fault.
fn part(
    package: &Package<'_>,
    part: PartId,
    most: usize,
    budget: &mut Budget,
) -> Result<Option<Vec<u8>>, Error> {
    let mut meter = Meter::new(budget.remaining());
    let data = package.read(part, most, &mut meter);
    budget.spend(meter.used())?;
    match data {
        Ok(data) => Ok(Some(data)),
        // A checksum that is wrong is a fault of the page (docs/plan-xps.md §5).
        Err(e @ (SyntaxError::Zip(_) | SyntaxError::WorkLimit | SyntaxError::OutOfMemory)) => {
            Err(e.into())
        }
        Err(_) => Ok(None),
    }
}

/// Reads and decodes a picture for a scale of `units` pixels of the device to a unit of the format.
fn read(
    package: &Package<'_>,
    (picture, profile): (PartId, Option<PartId>),
    units: (f64, f64),
    budget: &mut Budget,
) -> Result<Option<Image>, Error> {
    let kind = package.kind(picture);
    if !matches!(kind, Kind::Jpeg | Kind::Png | Kind::Tiff) {
        return Ok(None);
    }
    let Some(mut data) = part(package, picture, MAX_PART, budget)? else { return Ok(None) };
    // It must be what the package says it is: a reader that goes by the one and one that goes by the other would differ.
    let decoded = if kind == Kind::Jpeg && data.starts_with(JPEG) {
        jpeg(&data, units, budget)?
    } else if kind == Kind::Png && data.starts_with(PNG) {
        png(&data, budget)?
    } else if kind == Kind::Tiff {
        tiff(&mut data, budget)?
    } else {
        None
    };
    drop(data);
    let Some(mut decoded) = decoded else { return Ok(None) };
    // The profile beside it goes before the one within, if it can be used (§15.3.7).
    let mut is_off_colour = false;
    let mut is_done = false;
    if let Some(profile) = profile {
        let beside = if package.kind(profile) == Kind::Profile {
            part(package, profile, MOST_PROFILE, budget)?
        } else {
            None
        };
        is_done = match beside {
            Some(profile) => convert(&mut decoded, &profile, budget)?,
            None => false,
        };
        is_off_colour = !is_done;
    }
    if let (false, Some(profile)) = (is_done, decoded.profile.take()) {
        is_off_colour |= !convert(&mut decoded, &profile, budget)?;
    }
    if decoded.channels == 4 && !decoded.has_opacity {
        budget.spend_usize(decoded.data.len().saturating_mul(INK_WORK))?;
        from_ink(&mut decoded);
    }
    let samples = match (decoded.channels, decoded.has_opacity) {
        (1, false) => Samples::Grey,
        (2, true) => Samples::GreyAlpha,
        (3, false) => Samples::Rgb,
        (4, true) => Samples::Rgba,
        _ => return Ok(None),
    };
    if decoded.has_opacity {
        budget.spend_usize(decoded.data.len().saturating_mul(OPACITY_WORK))?;
    }
    let Decoded { width, height, data, full, scale, eighths, dpi, .. } = decoded;
    let Some(picture) = Picture::new(width, height, samples, data) else { return Ok(None) };
    let (across, down) = dpi.unwrap_or((USUAL_DPI, USUAL_DPI));
    let per_unit = (across * scale / UNITS_PER_INCH, down * scale / UNITS_PER_INCH);
    Ok(Some(Image { picture, per_unit, is_off_colour, eighths, full }))
}

impl Image {
    /// Whether it was decoded too small for this scale.
    fn is_too_small(&self, units: (f64, f64)) -> bool {
        let Some(eighths) = self.eighths else { return false };
        let part = f64::from(u8::try_from(eighths).unwrap_or(8)) / 8.0;
        let dpi =
            (self.per_unit.0 * UNITS_PER_INCH / part, self.per_unit.1 * UNITS_PER_INCH / part);
        let (width, height) = shown(self.full, Some(dpi), units);
        Scale::covering(self.full, width, height).eighths() > eighths
    }
}

impl Pictures {
    /// The picture in a part, with the profile in another if it names one, for a scale of `units` pixels of the device to a
    /// unit of the format; `None` if it cannot be shown.
    pub(crate) fn get(
        &mut self,
        package: &Package<'_>,
        which: (PartId, Option<PartId>),
        units: (f64, f64),
        budget: &mut Budget,
    ) -> Result<Option<&mut Image>, Error> {
        let is_known = match self.known.get(&which) {
            Some(Some(image)) => !image.is_too_small(units),
            Some(None) => true,
            None => false,
        };
        if !is_known {
            let taken = |image: &Image| image.picture.bytes();
            let old = self.known.remove(&which).flatten();
            self.bytes = self.bytes.saturating_sub(old.as_ref().map_or(0, taken));
            drop(old);
            if self.bytes > KEPT / 2 {
                self.known.clear();
                self.bytes = 0;
            }
            let image = read(package, which, units, budget)?;
            self.bytes = self.bytes.saturating_add(image.as_ref().map_or(0, taken));
            self.known.insert(which, image);
        }
        Ok(self.known.get_mut(&which).and_then(Option::as_mut))
    }

    /// Counts what a picture took more, for its smaller copies.
    pub(crate) fn grew(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes);
    }
}
