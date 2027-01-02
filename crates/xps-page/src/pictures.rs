//! The pictures of a document (ECMA-388 §9.1.5 and §15.3), decoded: kept from page to page, up to a bound.

use std::collections::BTreeMap;

use crate::Error;
use mainsheet_picture::directory::{self, CM_PER_INCH};
use mainsheet_picture::{
    Decoded, MOST_PIXELS, MOST_SIDE, convert, is_jpeg, is_png, jpeg, png, whole,
};
use mainsheet_raster::{Budget, Picture};
use mainsheet_xps_syntax::{Error as SyntaxError, Kind, MAX_PART, Meter, Package, PartId};
use paranoid_jpeg::Scale;

/// The most bytes of pictures that are kept (docs/plan-xps.md §5). Beyond it all are let go, and decoded again when they
/// are needed.
const KEPT: usize = 256 << 20;
/// The most bytes of a colour profile that is a part of its own; those with tables for printing have some 2 MB.
const MOST_PROFILE: usize = 16 << 20;

/// Resolution of a picture that states none (§13.4.1).
const USUAL_DPI: f64 = 96.0;
/// Units of the format to the inch: a viewbox is in these.
const UNITS_PER_INCH: f64 = 96.0;

/// Units of work for each byte of a picture's file that is looked through for what is said beside its samples.
const LOOK_WORK: usize = 8;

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

/// How large the picture is shown, in pixels of the device, if one of its units is `units` of them.
fn shown(full: (u32, u32), dpi: Option<(f64, f64)>, units: (f64, f64)) -> (u32, u32) {
    let (across, down) = dpi.unwrap_or((USUAL_DPI, USUAL_DPI));
    let side = |pixels: u32, dpi: f64, unit: f64| {
        crate::brushes::whole((f64::from(pixels) * UNITS_PER_INCH / dpi * unit).ceil())
    };
    (side(full.0, across, units.0), side(full.1, down, units.1))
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
    let decoded = if kind == Kind::Jpeg && is_jpeg(&data) {
        jpeg(&data, &|full, dpi| shown(full, dpi, units), budget)?
    } else if kind == Kind::Png && is_png(&data) {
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
    if is_done {
        decoded.profile = None;
    }
    let (full, scale, eighths, dpi) = (decoded.full, decoded.scale, decoded.eighths, decoded.dpi);
    let Some((picture, is_other)) = decoded.finish(budget)? else { return Ok(None) };
    is_off_colour |= is_other;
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
