//! The first directory of a TIFF file, as far as the decoder leaves it to us (ECMA-388 §9.1.5.3): the resolution in the
//! EXIF part of a JPEG, which is such a file, and two rules in which XPS is stricter than most readers of TIFF.

/// Bytes of an entry: its tag, its type, how many values, and the values or where they are.
const ENTRY: usize = 12;
/// Where the place of the first directory stands in the file.
const FIRST: usize = 4;
/// The types of value that are read: a short, and a ratio of two longs.
const SHORT: u16 = 3;
const RATIONAL: u16 = 5;
/// The tags that are read.
const X_RESOLUTION: u16 = 282;
const Y_RESOLUTION: u16 = 283;
const RESOLUTION_UNIT: u16 = 296;
const EXTRA_SAMPLES: u16 = 338;

/// Centimetres to the inch.
pub(crate) const CM_PER_INCH: f64 = 2.54;

/// A file and the byte order it is written in.
#[derive(Debug, Clone, Copy)]
struct File<'d> {
    data: &'d [u8],
    is_little: bool,
}

impl<'d> File<'d> {
    /// `None` for one of another form; so for the one with offsets of 64 bits, which is not TIFF 6.0.
    fn open(data: &'d [u8]) -> Option<Self> {
        let is_little = match data.first_chunk::<4>()? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { data, is_little })
    }

    fn short(self, at: usize) -> Option<u16> {
        let bytes = *self.data.get(at..)?.first_chunk::<2>()?;
        Some(if self.is_little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    }

    fn long(self, at: usize) -> Option<u32> {
        let bytes = *self.data.get(at..)?.first_chunk::<4>()?;
        Some(if self.is_little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
    }

    fn place(self, at: usize) -> Option<usize> {
        usize::try_from(self.long(at)?).ok()
    }

    /// Where the first directory's entries begin, and where they end.
    fn entries(self) -> Option<(usize, usize)> {
        let at = self.place(FIRST)?;
        let begin = at.checked_add(2)?;
        let length = usize::from(self.short(at)?).checked_mul(ENTRY)?;
        Some((begin, begin.checked_add(length)?))
    }

    /// Where the entry of `tag` is: the first, if there are more.
    fn find(self, tag: u16) -> Option<usize> {
        let (begin, end) = self.entries()?;
        (begin..end).step_by(ENTRY).find(|at| self.short(*at) == Some(tag))
    }

    /// The value of `tag` as a number above 0.
    fn ratio(self, tag: u16) -> Option<f64> {
        let at = self.find(tag)?;
        if self.short(at.checked_add(2)?)? != RATIONAL {
            return None;
        }
        let place = self.place(at.checked_add(8)?)?;
        let above = f64::from(self.long(place)?);
        let below = f64::from(self.long(place.checked_add(4)?)?);
        (above > 0.0 && below > 0.0).then(|| above / below)
    }
}

/// The dots per inch across and down that the EXIF part of a picture gives.
pub(crate) fn resolution(exif: &[u8]) -> Option<(f64, f64)> {
    let file = File::open(exif)?;
    let (across, down) = (file.ratio(X_RESOLUTION)?, file.ratio(Y_RESOLUTION)?);
    let unit = file.find(RESOLUTION_UNIT).and_then(|at| {
        (file.short(at.checked_add(2)?)? == SHORT).then(|| file.short(at.checked_add(8)?))?
    });
    // 3 is centimetres. All else is inches, and so is no unit (M2.26 has 1 so for TIFF).
    let scale = if unit == Some(3) { CM_PER_INCH } else { 1.0 };
    Some((across * scale, down * scale))
}

/// What of a TIFF picture must be known before it is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Only {
    /// It says what its samples beyond the colours are. If not, they are no opacity (S2.11).
    pub(crate) names_extra: bool,
}

/// Cuts the file's further directories off: only the first may be used (M2.27), where decoders pass over one that says that
/// it is a small copy. `None` for a file that is no TIFF 6.0.
pub(crate) fn only_first(data: &mut [u8]) -> Option<Only> {
    let file = File::open(data)?;
    let (_, end) = file.entries()?;
    let names_extra = file.find(EXTRA_SAMPLES).is_some();
    if let Some(next) = data.get_mut(end..).and_then(<[u8]>::first_chunk_mut::<4>) {
        *next = [0; 4];
    }
    Some(Only { names_extra })
}
