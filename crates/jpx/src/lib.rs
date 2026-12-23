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
//! JPEG 2000 images (ITU-T T.800, part 1) as PDF embeds them (ISO 32000-2 §7.4.9), for untrusted
//! input: JP2 files and bare codestreams, every progression, both wavelets, regions of interest,
//! packed headers, and every coding style but the high-throughput one of part 15.
//!
//! [`decode_metered`] gives each component's samples at a reduced resolution if asked, which costs
//! a quarter as much for each step down. Rounding is `OpenJPEG`'s, which is what the viewers this
//! one is judged against use. Work is paid for and memory counted before either is spent; data
//! that ends early or is damaged gives the picture as far as it goes, with [`Image::complete`]
//! false.

use std::fmt;

mod block;
mod boxes;
mod codestream;
mod packets;
mod tile;
mod wavelet;

pub use boxes::{Channel, Colour, Palette};

/// Caps on what a decode may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most samples, of all components together, at the resolution asked for.
    pub max_samples: u64,
    /// The most bytes held at one time.
    pub max_bytes: u64,
    /// The most work, in units of about a nanosecond.
    pub max_work: u64,
}

/// Why no image could be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The data breaks the standard's rules, or ends too soon.
    Corrupt(&'static str),
    /// Something this decoder does not do.
    Unsupported(&'static str),
    /// More samples or memory than the limits allow.
    TooLarge,
    /// More work than the limits allow.
    WorkLimit,
    /// An allocation failed.
    OutOfMemory,
}

impl Error {
    /// Whether it ends the decode, and not only the part it was met in.
    pub(crate) fn is_final(self) -> bool {
        !matches!(self, Self::Corrupt(_) | Self::Unsupported(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(what) => write!(f, "damaged JPEG 2000 data: {what}"),
            Self::Unsupported(what) => write!(f, "JPEG 2000 not decoded here: {what}"),
            Self::TooLarge => f.write_str("a JPEG 2000 image larger than the limits allow"),
            Self::WorkLimit => f.write_str("the JPEG 2000 image needs more work than allowed"),
            Self::OutOfMemory => f.write_str("no memory for the JPEG 2000 image"),
        }
    }
}

impl std::error::Error for Error {}

/// What an image is, from its headers alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    /// The most steps down there are: each halves both sides.
    pub reductions: u8,
}

/// One component's samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub width: u32,
    pub height: u32,
    /// Pixels of the image one sample spans, across and down.
    pub step: (u32, u32),
    /// Pixels before the first sample's, where the image does not begin on this component's grid.
    pub offset: (u32, u32),
    /// Bits a sample, at most 16: finer ones are cut to that.
    pub precision: u8,
    /// Whether the samples were signed. They are given with half their range added, from 0 up.
    pub signed: bool,
    pub samples: Vec<u16>,
}

/// A decoded image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub components: Vec<Component>,
    pub colour: Colour,
    /// The palette the components index, if the file has one. It is not applied.
    pub palette: Option<Palette>,
    /// What each channel is, if the file says.
    pub channels: Vec<Channel>,
    /// Nothing was damaged or left out.
    pub complete: bool,
}

/// Reads the headers alone.
///
/// # Errors
/// [`Error::Corrupt`] and [`Error::Unsupported`] when no image could be decoded.
pub fn probe(data: &[u8]) -> Result<Info, Error> {
    let file = boxes::File::parse(data)?;
    let limits = Limits { max_samples: u64::MAX, max_bytes: u64::MAX, max_work: PROBE_WORK };
    let mut meter = Meter { limits, spent: 0, held: 0 };
    let main = codestream::Main::parse(file.codestream, &mut meter)?;
    let (width, height) = main.size.reduced(0);
    Ok(Info {
        width,
        height,
        components: main.size.components.len(),
        reductions: main.reductions(),
    })
}

/// Work a probe may do: the main header's marker segments.
const PROBE_WORK: u64 = 1 << 26;

/// Decodes the image in `data`, both sides halved `reduce` times, adding the work done to `work`
/// whether it succeeds or fails.
///
/// # Errors
/// The limits' errors whenever they are met; the others only when there is nothing to show.
pub fn decode_metered(
    data: &[u8],
    reduce: u8,
    limits: Limits,
    work: &mut u64,
) -> Result<Image, Error> {
    let mut meter = Meter { limits, spent: 0, held: 0 };
    let result = decode(data, reduce, &mut meter);
    *work = work.saturating_add(meter.spent);
    result
}

fn decode(data: &[u8], reduce: u8, meter: &mut Meter) -> Result<Image, Error> {
    let file = boxes::File::parse(data)?;
    let main = codestream::Main::parse(file.codestream, meter)?;
    if reduce > main.reductions() {
        return Err(Error::Unsupported("fewer resolutions than were asked for"));
    }
    let (width, height) = main.size.reduced(reduce);
    let (components, complete) = tile::decode(&main, reduce, meter)?;
    Ok(Image {
        width,
        height,
        components,
        colour: file.colour,
        palette: file.palette,
        channels: file.channels,
        complete,
    })
}

/// What the decode has taken so far.
#[derive(Debug)]
pub(crate) struct Meter {
    pub(crate) limits: Limits,
    spent: u64,
    held: u64,
}

impl Meter {
    /// Pays for `units` of work about to be done.
    #[inline]
    pub(crate) fn spend(&mut self, units: u64) -> Result<(), Error> {
        self.spent = self.spent.saturating_add(units);
        if self.spent > self.limits.max_work { Err(Error::WorkLimit) } else { Ok(()) }
    }

    /// Pays for `units` of work for each of `count` things.
    pub(crate) fn spend_each(&mut self, count: usize, units: u64) -> Result<(), Error> {
        self.spend(u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(units))
    }

    /// Room in `list` for `more`, counted first.
    pub(crate) fn reserve<T>(&mut self, list: &mut Vec<T>, more: usize) -> Result<(), Error> {
        if list.capacity().saturating_sub(list.len()) >= more {
            return Ok(());
        }
        // At least twice what there was, so that growing one by one stays linear.
        let more = more.max(list.len());
        let bytes = more.saturating_mul(size_of::<T>());
        self.held = self.held.saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
        if self.held > self.limits.max_bytes {
            return Err(Error::TooLarge);
        }
        self.spend(u64::try_from(bytes).unwrap_or(u64::MAX) / BYTES_PER_WORK)?;
        list.try_reserve_exact(more).map_err(|_e| Error::OutOfMemory)
    }

    /// `count` zeros, counted first.
    pub(crate) fn zeros<T: Clone + Default>(&mut self, count: usize) -> Result<Vec<T>, Error> {
        let mut list = Vec::new();
        self.reserve(&mut list, count)?;
        list.resize(count, T::default());
        Ok(list)
    }

    /// What is held now, for [`Meter::release_to`].
    pub(crate) fn mark(&self) -> u64 {
        self.held
    }

    /// Everything counted since `mark` was taken has been freed.
    pub(crate) fn release_to(&mut self, mark: u64) {
        self.held = self.held.min(mark);
    }
}

/// Bytes reserved and cleared to a unit of work.
const BYTES_PER_WORK: u64 = 8;

/// `n / 2^shift`, rounded up.
#[inline]
pub(crate) fn halved(n: u32, shift: u8) -> u32 {
    let shift = u32::from(shift);
    if shift >= 32 {
        return u32::from(n > 0);
    }
    let down = n.wrapping_shr(shift);
    if down.wrapping_shl(shift) == n { down } else { down.saturating_add(1) }
}

#[inline]
pub(crate) fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}
