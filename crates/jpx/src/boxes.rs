//! The JP2 file around a codestream (T.800 Annex I): boxes, of which PDF uses those that say what
//! the channels are. A box that is damaged is passed over: the codestream is what matters.

use crate::Error;

/// The colour space the file gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Colour {
    /// None, or one this decoder does not know.
    #[default]
    Unknown,
    Srgb,
    Grey,
    /// sRGB as luminance and two differences.
    Sycc,
    Cmyk,
    /// An ICC profile, for this many components.
    Icc(u8),
}

/// What a channel is (I.5.3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    /// Which channel: of the palette's if there is one, or else a component.
    pub number: u16,
    /// 0 for colour, 1 for opacity, 2 for opacity the colours were multiplied by.
    pub kind: u16,
    /// The colour it is, from 1, or 0 for the whole image.
    pub of: u16,
}

/// A palette (I.5.3.4) and how it is used (I.5.3.5).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Palette {
    /// Bits of each column's values.
    pub precisions: Vec<u8>,
    /// Entry by entry, a value for each column, cut to 16 bits.
    pub values: Vec<u16>,
    /// For each channel, the component it comes from, and the palette's column it goes through,
    /// if any.
    pub map: Vec<(u16, Option<u8>)>,
}

/// What a file holds.
#[derive(Debug, Default)]
pub(crate) struct File<'a> {
    pub(crate) codestream: &'a [u8],
    pub(crate) colour: Colour,
    pub(crate) palette: Option<Palette>,
    pub(crate) channels: Vec<Channel>,
}

/// The first bytes of a codestream: SOC, then SIZ.
const START: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];
/// The most channels read from a file: a channel is a component or a palette's column, and PDF has
/// no use for more than a colour space's few and an opacity.
const MAX_CHANNELS: usize = 255;
/// The most entries of a palette (I.5.3.4).
const MAX_ENTRIES: usize = 1024;

/// The box at the start of `data`: its kind, its contents, and what follows it.
fn next_box(data: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    let (length, rest) = data.split_first_chunk::<4>()?;
    let (kind, rest) = rest.split_first_chunk::<4>()?;
    let (contents, length) = match u32::from_be_bytes(*length) {
        0 => return Some((*kind, rest, &[])),
        1 => {
            let (long, rest) = rest.split_first_chunk::<8>()?;
            (rest, u64::from_be_bytes(*long).checked_sub(16)?)
        }
        n => (rest, u64::from(n).checked_sub(8)?),
    };
    // One that says it is longer than what is left has what is left.
    let length = usize::try_from(length).unwrap_or(usize::MAX).min(contents.len());
    let (contents, rest) = contents.split_at_checked(length)?;
    Some((*kind, contents, rest))
}

impl<'a> File<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Result<Self, Error> {
        if data.starts_with(&START) {
            return Ok(Self { codestream: data, ..Self::default() });
        }
        let mut file = Self::default();
        let mut rest = data;
        while let Some((kind, contents, after)) = next_box(rest) {
            match &kind {
                b"jp2h" => file.header(contents),
                b"jp2c" => {
                    file.codestream = contents;
                    break;
                }
                _ => {}
            }
            rest = after;
        }
        if !file.codestream.starts_with(&START) {
            // Boxes that lead nowhere: the codestream is found by its first bytes.
            let at = data.windows(START.len()).position(|w| w == START);
            let found = at.and_then(|at| data.get(at..));
            file.codestream = found.ok_or(Error::Corrupt("no codestream"))?;
        }
        Ok(file)
    }

    fn header(&mut self, mut rest: &[u8]) {
        let (mut palette, mut map) = (None, None);
        while let Some((kind, contents, after)) = next_box(rest) {
            match &kind {
                // The first one that is understood counts.
                b"colr" if self.colour == Colour::Unknown => self.colour = colour(contents),
                b"pclr" if palette.is_none() => palette = columns(contents),
                b"cmap" if map.is_none() => map = Some(mapping(contents)),
                b"cdef" if self.channels.is_empty() => self.channels = channels(contents),
                _ => {}
            }
            rest = after;
        }
        if let (Some((precisions, values)), Some(map)) = (palette, map) {
            // A map to columns there are not is no map.
            let fits = |&(_, column): &(u16, Option<u8>)| {
                column.is_none_or(|c| usize::from(c) < precisions.len())
            };
            if !map.is_empty() && map.iter().all(fits) {
                self.palette = Some(Palette { precisions, values, map });
            }
        }
    }
}

fn colour(contents: &[u8]) -> Colour {
    match contents {
        [1, _, _, a, b, c, d, ..] => match u32::from_be_bytes([*a, *b, *c, *d]) {
            12 => Colour::Cmyk,
            16 => Colour::Srgb,
            17 => Colour::Grey,
            18 => Colour::Sycc,
            _ => Colour::Unknown,
        },
        // A profile's bytes 16 to 19 name its colour space.
        [2 | 3, _, _, profile @ ..] => match profile.get(16..20) {
            Some(b"GRAY") => Colour::Icc(1),
            Some(b"RGB ") => Colour::Icc(3),
            Some(b"CMYK") => Colour::Icc(4),
            _ => Colour::Unknown,
        },
        _ => Colour::Unknown,
    }
}

/// The palette's precisions and values.
fn columns(contents: &[u8]) -> Option<(Vec<u8>, Vec<u16>)> {
    let (&[high, low, count], rest) = contents.split_first_chunk::<3>()?;
    let entries = usize::from(u16::from_be_bytes([high, low]));
    let (depths, mut rest) = rest.split_at_checked(usize::from(count))?;
    if entries == 0 || entries > MAX_ENTRIES || count == 0 {
        return None;
    }
    let precisions: Vec<u8> = depths.iter().map(|d| (d & 0x7F).saturating_add(1)).collect();
    let mut values = Vec::new();
    values.try_reserve_exact(entries.checked_mul(usize::from(count))?).ok()?;
    for _ in 0..entries {
        for &precision in &precisions {
            let (bytes, after) = rest.split_at_checked(usize::from(precision.div_ceil(8)))?;
            let value = bytes.iter().fold(0u64, |v, &b| v << 8 | u64::from(b));
            let value = value.wrapping_shr(u32::from(precision.saturating_sub(16)));
            values.push(u16::try_from(value).unwrap_or(u16::MAX));
            rest = after;
        }
    }
    let precisions = precisions.into_iter().map(|p| p.min(16)).collect();
    Some((precisions, values))
}

fn mapping(contents: &[u8]) -> Vec<(u16, Option<u8>)> {
    let entries = contents.as_chunks::<4>().0.iter().take(MAX_CHANNELS);
    entries.map(|&[a, b, kind, c]| (u16::from_be_bytes([a, b]), (kind == 1).then_some(c))).collect()
}

fn channels(contents: &[u8]) -> Vec<Channel> {
    let entries = contents.get(2..).unwrap_or_default().as_chunks::<6>().0;
    let entries = entries.iter().take(MAX_CHANNELS);
    entries
        .map(|&[a, b, c, d, e, f]| Channel {
            number: u16::from_be_bytes([a, b]),
            kind: u16::from_be_bytes([c, d]),
            of: u16::from_be_bytes([e, f]),
        })
        .collect()
}
