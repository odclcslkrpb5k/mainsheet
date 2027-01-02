#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! The pictures of XPS documents and of books: JPEG, PNG and, for books, GIF and WebP, decoded within limits of size, memory and work, and brought to the colours of
//! the screen by the profile that they bring. Written for XPS and shared since EPUB needs the same.

pub mod directory;

use directory::CM_PER_INCH;
use mainsheet_color::cmyk_bytes_to_rgb;
use mainsheet_color::icc::{Profile, Quick};
use mainsheet_raster::{Budget, Exhausted, Picture, Samples};
use paranoid_jpeg::{Scale, Transform};
use std::fmt;

/// The most pixels of a picture: an A3 sheet at 600 dots an inch has 70 million, which a JPEG may, as it can be decoded
/// smaller. Of the other kinds half of that, for their samples are held twice while they are decoded.
pub const MOST_JPEG: u64 = 1 << 26;
pub const MOST_PIXELS: u64 = 1 << 25;
/// The longest side of a picture.
pub const MOST_SIDE: u32 = 65_535;
/// The most memory that decoding a JPEG may take.
const MOST_WORKING: u64 = 256 << 20;
/// Inches to the metre, which PNG counts by.
const INCHES_PER_METRE: f64 = 1.0 / 0.0254;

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

/// Why there is no picture, though it may be a good one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It takes more work than is allowed.
    Exhausted,
    OutOfMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exhausted => "the picture takes more work than is allowed",
            Self::OutOfMemory => "there is no memory for the picture",
        })
    }
}

impl std::error::Error for Error {}

impl From<Exhausted> for Error {
    fn from(_: Exhausted) -> Self {
        Self::Exhausted
    }
}

/// How large a picture of so many pixels and of so many dots an inch, if it says so, is shown, in pixels of the device.
pub type Shown<'s> = &'s dyn Fn((u32, u32), Option<(f64, f64)>) -> (u32, u32);

/// A picture as it comes from a decoder.
#[derive(Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// Bytes a pixel, the opacity among them.
    pub channels: usize,
    pub has_opacity: bool,
    pub data: Vec<u8>,
    /// How opaque each pixel is, where that is not among its bytes: beside ink.
    pub beside: Option<Vec<u8>>,
    pub dpi: Option<(f64, f64)>,
    pub profile: Option<Vec<u8>>,
    /// As stored, and which part of that it was decoded at.
    pub full: (u32, u32),
    pub scale: f64,
    /// The same in eighths, if it could be decoded larger.
    pub eighths: Option<usize>,
}

/// What a decoder gives that says no more.
#[must_use]
pub fn whole(raster: paranoid_pixels::Raster) -> Decoded {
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

/// Decodes a JPEG, no smaller than it is shown. `None` if it cannot be.
///
/// # Errors
/// [`Error`]
pub fn jpeg(data: &[u8], shown: Shown<'_>, budget: &mut Budget) -> Result<Option<Decoded>, Error> {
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
    let (width, height) = shown(full, dpi);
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

/// Decodes a PNG. `None` if it cannot be.
///
/// # Errors
/// [`Error`]
pub fn png(data: &[u8], budget: &mut Budget) -> Result<Option<Decoded>, Error> {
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

/// Decodes the first picture of a GIF, on a clear ground as large as the file says all of it is. `None` if there is none. One whose data
/// ends early is shown as far as it goes, as everywhere.
///
/// # Errors
/// [`Error`]
pub fn gif(data: &[u8], budget: &mut Budget) -> Result<Option<Decoded>, Error> {
    use paranoid_gif::{Error as Fault, Frames, Limits};
    let max_work = budget.remaining();
    let limits = Limits { max_side: MOST_SIDE, max_pixels: MOST_PIXELS, max_work };
    let Ok(mut frames) = Frames::new(data, limits) else { return Ok(None) };
    // (Once only: what stands behind a picture that is broken is another.)
    let frame = frames.next_frame();
    // (What was refused is in it, and may be more than there was.)
    budget.spend(frames.spent().min(max_work))?;
    let frame = match frame {
        Ok(Some(frame)) => frame,
        Err(Fault::WorkLimit) => return Err(Error::Exhausted),
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Ok(None)
        | Err(
            Fault::Truncated | Fault::Unsupported(_) | Fault::Corrupt(_) | Fault::TooLarge { .. },
        ) => return Ok(None),
    };
    let raster = match frame.rgba() {
        Ok(raster) => raster,
        Err(Fault::OutOfMemory) => return Err(Error::OutOfMemory),
        Err(_) => return Ok(None),
    };
    let screen = (usize::from(frames.info().width), usize::from(frames.info().height));
    let place = (usize::from(frame.rect.left), usize::from(frame.rect.top));
    let size = (usize::from(frame.rect.width), usize::from(frame.rect.height));
    if (place, size) == ((0, 0), screen) {
        return Ok(Some(whole(raster)));
    }
    on_screen(screen, place, size, &raster.into_samples(), budget)
}

/// Decodes a WebP; of one that moves the first picture, on a clear ground as large as all of it. `None` if it cannot be. One whose data ends
/// early is shown as far as it goes, as everywhere.
///
/// # Errors
/// [`Error`]
pub fn webp(data: &[u8], budget: &mut Budget) -> Result<Option<Decoded>, Error> {
    use paranoid_webp::{Error as Fault, Limits};
    let max_work = budget.remaining();
    let limits = Limits { max_side: MOST_SIDE, max_pixels: MOST_PIXELS, max_work };
    let mut work = 0;
    let image = paranoid_webp::decode_metered(data, limits, &mut work);
    // (What was refused is in it, and may be more than there was.)
    budget.spend(work.min(max_work))?;
    match image {
        Ok(image) => Ok(Some(whole(image.raster))),
        Err(Fault::WorkLimit) => Err(Error::Exhausted),
        Err(Fault::OutOfMemory) => Err(Error::OutOfMemory),
        Err(Fault::Truncated | Fault::Corrupt(_) | Fault::TooLarge { .. }) => Ok(None),
    }
}

/// Bytes of a pixel with its opacity.
const RGBA: usize = 4;

/// A picture of `size` at its place on a larger ground, which is clear; what lies beside that is cut off.
fn on_screen(
    screen: (usize, usize),
    (left, top): (usize, usize),
    size: (usize, usize),
    samples: &[u8],
    budget: &mut Budget,
) -> Result<Option<Decoded>, Error> {
    let row = screen.0.saturating_mul(RGBA);
    let count = row.saturating_mul(screen.1);
    budget.spend_usize(count)?;
    let mut data: Vec<u8> = Vec::new();
    data.try_reserve_exact(count).map_err(|_e| Error::OutOfMemory)?;
    data.resize(count, 0);
    let seen = screen.0.saturating_sub(left).min(size.0).saturating_mul(RGBA);
    let from = samples.chunks_exact(size.0.saturating_mul(RGBA).max(1));
    for (to, from) in data.chunks_exact_mut(row.max(1)).skip(top).zip(from) {
        let begin = left.saturating_mul(RGBA);
        let to = to.get_mut(begin..begin.saturating_add(seen));
        if let Some((to, from)) = to.zip(from.get(..seen)) {
            to.copy_from_slice(from);
        }
    }
    let pixels = |length: usize| u32::try_from(length).unwrap_or(0);
    let full = (pixels(screen.0), pixels(screen.1));
    Ok(Some(Decoded {
        width: full.0,
        height: full.1,
        channels: RGBA,
        has_opacity: true,
        data,
        beside: None,
        dpi: None,
        profile: None,
        full,
        scale: 1.0,
        eighths: None,
    }))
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
///
/// # Errors
/// [`Error`]
pub fn convert(decoded: &mut Decoded, profile: &[u8], budget: &mut Budget) -> Result<bool, Error> {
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

/// At how many eighths of its size a JPEG of `full` pixels is decoded to be shown `wanted` pixels wide and high.
#[must_use]
pub fn eighths(full: (u32, u32), wanted: (u32, u32)) -> usize {
    Scale::covering(full, wanted.0, wanted.1).eighths()
}

/// Whether a JPEG of `full` pixels that was decoded at so many eighths of its size ([`Decoded::eighths`]) is large enough to be shown
/// `wanted` pixels wide and high.
#[must_use]
pub fn is_enough(full: (u32, u32), eighths: Option<usize>, wanted: (u32, u32)) -> bool {
    let needed = Scale::covering(full, wanted.0, wanted.1).eighths();
    eighths.is_none_or(|eighths| needed <= eighths)
}

/// Whether these are the first bytes of a JPEG, or of a PNG.
#[must_use]
pub fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(JPEG)
}

#[must_use]
pub fn is_png(data: &[u8]) -> bool {
    data.starts_with(PNG)
}

/// How many pixels across and down a picture has, by its first bytes. `None` for what is no picture
/// of these, and for one that has none or too many.
///
/// # Errors
/// [`Error`]
pub fn size(data: &[u8], budget: &mut Budget) -> Result<Option<(u32, u32)>, Error> {
    /// Where a PNG and a GIF say it.
    const PNG_AT: usize = 16;
    const GIF_AT: usize = 6;
    let found = if is_jpeg(data) {
        budget.spend_usize(data.len())?;
        let max_work = budget.remaining();
        let limits = paranoid_jpeg::Limits { max_side: MOST_SIDE, max_pixels: MOST_JPEG, max_work };
        match paranoid_jpeg::probe(data, limits) {
            Ok(info) => Some((info.width, info.height)),
            Err(paranoid_jpeg::Error::OutOfMemory) => return Err(Error::OutOfMemory),
            Err(_) => None,
        }
    } else if is_png(data) {
        let said = data.get(PNG_AT..).and_then(<[u8]>::first_chunk::<8>);
        said.map(|&[a, b, c, d, e, f, g, h]| {
            (u32::from_be_bytes([a, b, c, d]), u32::from_be_bytes([e, f, g, h]))
        })
    } else if is_gif(data) {
        let said = data.get(GIF_AT..).and_then(<[u8]>::first_chunk::<4>);
        said.map(|&[a, b, c, d]| {
            (u16::from_le_bytes([a, b]).into(), u16::from_le_bytes([c, d]).into())
        })
    } else if is_webp(data) {
        // (It costs a unit for each byte, and does not say how many were spent.)
        budget.spend_usize(data.len())?;
        let max_work = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let limits =
            paranoid_webp::Limits { max_side: MOST_SIDE, max_pixels: MOST_PIXELS, max_work };
        match paranoid_webp::probe(data, limits) {
            Ok(info) => Some((info.width, info.height)),
            Err(paranoid_webp::Error::OutOfMemory) => return Err(Error::OutOfMemory),
            Err(_) => None,
        }
    } else {
        None
    };
    let is_sane = |side: u32| (1..=MOST_SIDE).contains(&side);
    Ok(found.filter(|(width, height)| is_sane(*width) && is_sane(*height)))
}

#[must_use]
pub fn is_gif(data: &[u8]) -> bool {
    data.starts_with(b"GIF8")
}

#[must_use]
pub fn is_webp(data: &[u8]) -> bool {
    /// Where the name of the format stands, behind the length of the file.
    const NAME: usize = 8;
    data.starts_with(b"RIFF") && data.get(NAME..).is_some_and(|rest| rest.starts_with(b"WEBP"))
}

impl Decoded {
    /// The picture in the colours of the screen, and whether it has a profile that could not be used. `None` if it has no form that can be
    /// painted.
    ///
    /// # Errors
    /// [`Error`]
    pub fn finish(mut self, budget: &mut Budget) -> Result<Option<(Picture, bool)>, Error> {
        let mut is_off_colour = false;
        if let Some(profile) = self.profile.take() {
            is_off_colour = !convert(&mut self, &profile, budget)?;
        }
        if self.channels == 4 && !self.has_opacity {
            budget.spend_usize(self.data.len().saturating_mul(INK_WORK))?;
            from_ink(&mut self);
        }
        let samples = match (self.channels, self.has_opacity) {
            (1, false) => Samples::Grey,
            (2, true) => Samples::GreyAlpha,
            (3, false) => Samples::Rgb,
            (4, true) => Samples::Rgba,
            _ => return Ok(None),
        };
        if self.has_opacity {
            budget.spend_usize(self.data.len().saturating_mul(OPACITY_WORK))?;
        }
        let picture = Picture::new(self.width, self.height, samples, self.data);
        Ok(picture.map(|picture| (picture, is_off_colour)))
    }
}
