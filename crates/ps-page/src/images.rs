//! Images on a page (docs/plan-postscript.md §6): their samples are written as they come, straight to the paper, for an
//! ordinary scan is larger than all else that the runner holds.

use crate::number::put_number;

/// What the samples of an image are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Samples {
    /// Whether each place is painted with the current colour, or left as it is: painted where a bit is as this says.
    Mask {
        painted: bool,
    },
    Gray,
    Rgb,
    Cmyk,
    /// Each a place in a table of colours of 1, 3 or 4 bytes.
    Indexed {
        components: u8,
        table: Vec<u8>,
    },
}

/// Which places of an image are left as they were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mask {
    /// Those whose samples are all within these bounds: the least and the greatest of each component.
    Key(Vec<u16>),
    /// Another image says so, of one bit to a place, laid over the same square: painted where a bit is as `painted`. Its
    /// rows come with [`crate::Page::mask`].
    Stencil { width: u32, height: u32, painted: bool },
}

impl Mask {
    /// Bytes of the other image.
    #[must_use]
    pub fn length(&self) -> u64 {
        match self {
            Self::Key(_) => 0,
            Self::Stencil { width, height, .. } => {
                u64::from(*width).div_ceil(8).saturating_mul((*height).into())
            }
        }
    }
}

/// An image: rows of samples from the top, each row in whole bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Bits of a sample: 1, 2, 4, 8 or 16.
    pub bits: u8,
    pub samples: Samples,
    /// What the least and the greatest sample stand for, for each component; none if that is as usual.
    pub decode: Vec<f64>,
    /// Whether it may be drawn smoothly.
    pub smooth: bool,
    pub mask: Option<Mask>,
    /// What comes is a JPEG file, and not samples: how long that is nobody knows before it is there.
    pub is_jpeg: bool,
}

impl Picture {
    /// Samples of a place.
    fn components(&self) -> u64 {
        match self.samples {
            Samples::Mask { .. } | Samples::Gray | Samples::Indexed { .. } => 1,
            Samples::Rgb => 3,
            Samples::Cmyk => 4,
        }
    }

    /// Bytes of a row.
    #[must_use]
    pub fn row(&self) -> u64 {
        let bits = self.components().saturating_mul(u64::from(self.bits));
        u64::from(self.width).saturating_mul(bits).div_ceil(8)
    }

    /// Bytes of all samples.
    #[must_use]
    pub fn length(&self) -> u64 {
        self.row().saturating_mul(self.height.into())
    }

    /// What stands for a sample that never came: what shows nothing, or is white.
    pub(crate) fn blank(&self) -> u8 {
        match self.samples {
            Samples::Mask { painted: true } | Samples::Cmyk | Samples::Indexed { .. } => 0,
            Samples::Mask { painted: false } | Samples::Gray | Samples::Rgb => u8::MAX,
        }
    }

    /// Its dictionary, but for the length; by the short names that an image within a drawing has, or the full ones.
    pub(crate) fn dictionary(&self, is_inline: bool) -> Vec<u8> {
        let [width, height, bits, mask, decode, space, smooth] = if is_inline {
            ["W", "H", "BPC", "IM", "D", "CS", "I"]
        } else {
            [
                "Width",
                "Height",
                "BitsPerComponent",
                "ImageMask",
                "Decode",
                "ColorSpace",
                "Interpolate",
            ]
        };
        let mut out =
            format!("/{width} {} /{height} {} /{bits} {} ", self.width, self.height, self.bits)
                .into_bytes();
        match &self.samples {
            Samples::Mask { painted } => {
                let order = if *painted { "1 0" } else { "0 1" };
                out.extend_from_slice(format!("/{mask} true /{decode} [{order}] ").as_bytes());
            }
            Samples::Gray => out.extend_from_slice(format!("/{space} /DeviceGray ").as_bytes()),
            Samples::Rgb => out.extend_from_slice(format!("/{space} /DeviceRGB ").as_bytes()),
            Samples::Cmyk => out.extend_from_slice(format!("/{space} /DeviceCMYK ").as_bytes()),
            Samples::Indexed { components, table } => {
                let base = match components {
                    1 => "DeviceGray",
                    3 => "DeviceRGB",
                    _ => "DeviceCMYK",
                };
                let last = table
                    .len()
                    .checked_div(usize::from(*components))
                    .unwrap_or(0)
                    .saturating_sub(1)
                    .min(255);
                out.extend_from_slice(format!("/{space} [/Indexed /{base} {last} <").as_bytes());
                for byte in table {
                    out.extend_from_slice(format!("{byte:02x}").as_bytes());
                }
                out.extend_from_slice(b">] ");
            }
        }
        if !self.decode.is_empty() && !matches!(self.samples, Samples::Mask { .. }) {
            out.extend_from_slice(format!("/{decode} [").as_bytes());
            for value in &self.decode {
                put_number(&mut out, *value);
            }
            out.extend_from_slice(b"] ");
        }
        // An image within a drawing cannot have one.
        if let Some(Mask::Key(bounds)) = self.mask.as_ref().filter(|_| !is_inline) {
            out.extend_from_slice(b"/Mask [");
            for bound in bounds {
                out.extend_from_slice(format!("{bound} ").as_bytes());
            }
            out.extend_from_slice(b"] ");
        }
        if self.is_jpeg {
            out.extend_from_slice(b"/Filter /DCTDecode ");
        }
        if self.smooth {
            out.extend_from_slice(format!("/{smooth} true ").as_bytes());
        }
        out
    }
}
