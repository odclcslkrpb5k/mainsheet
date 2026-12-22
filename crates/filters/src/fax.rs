//! `CCITTFaxDecode` (ISO 32000-2 §7.4.6): `paranoid-ccitt`, with PDF's parameters and polarity.

use paranoid_ccitt::{Coding, Limits, decode_metered};

use crate::{Decoded, Error};

/// The widest or tallest fax image read: past any page, and what the codec itself allows.
const MAX_SIDE: u32 = 1_000_000;

/// The filter's parameters (Table 11). `EndOfLine` and `EndOfBlock` are not among them: the
/// decoder finds either where it stands. Nor is `DamagedRowsBeforeError`: every row that decodes
/// is kept, however many are damaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fax {
    /// `K`: below 0 Group 4, 0 Group 3, above 0 Group 3 with two-dimensional rows.
    pub k: i64,
    pub columns: i64,
    /// Rows wanted, 0 to take what the data has: the image's height, or `Rows` where that is not
    /// known. (Both oracles read on past a `Rows` below the height.)
    pub rows: i64,
    pub byte_align: bool,
    /// `BlackIs1`: black pixels are 1 bits, where PDF's default has them 0.
    pub black_is_1: bool,
}

impl Default for Fax {
    fn default() -> Self {
        // 1728 is a fax machine's line: a page 215 mm wide at 8 pixels a millimetre.
        Self { k: 0, columns: 1728, rows: 0, byte_align: false, black_is_1: false }
    }
}

impl Fax {
    pub(crate) fn decode(
        &self,
        input: &[u8],
        limit: usize,
        max_work: u64,
        work: &mut u64,
    ) -> Decoded {
        let fail = |problem| Decoded::new(Vec::new(), Some(problem));
        let Some(columns) = u32::try_from(self.columns).ok().filter(|&c| c > 0) else {
            return fail(Error::DamagedImage);
        };
        let params = paranoid_ccitt::Params {
            coding: match self.k {
                0 => Coding::Group3,
                1.. => Coding::Group3TwoD,
                _ => Coding::Group4,
            },
            columns,
            rows: u32::try_from(self.rows).ok().filter(|&r| r > 0),
            byte_align: self.byte_align,
            lsb_first: false,
        };
        // The rows' bytes are what is limited; a row of few columns still takes a whole byte.
        let stride = u64::from(columns.div_ceil(8));
        let rows = u64::try_from(limit).unwrap_or(u64::MAX).checked_div(stride).unwrap_or(0);
        let max_pixels = rows.saturating_mul(u64::from(columns));
        let limits = Limits { max_side: MAX_SIDE, max_pixels, max_work };
        match decode_metered(input, params, limits, work) {
            Ok(image) => {
                let mut data = image.data;
                // Rows that were wanted and are not there are left out, as from any short stream:
                // the image reads them as zeros, black by default, as in both oracles.
                let given = usize::try_from(image.rows).unwrap_or(usize::MAX);
                data.truncate(given.saturating_mul(image.stride));
                if !self.black_is_1 {
                    // The bits past a row's width turn too: nothing reads them.
                    for byte in &mut data {
                        *byte = !*byte;
                    }
                }
                Decoded::new(data, (!image.complete).then_some(Error::DamagedImage))
            }
            Err(paranoid_ccitt::Error::Corrupt) => fail(Error::DamagedImage),
            Err(paranoid_ccitt::Error::OutOfMemory) => fail(Error::AllocationFailed),
            Err(paranoid_ccitt::Error::TooLarge { .. } | paranoid_ccitt::Error::WorkLimit) => {
                fail(Error::OutputLimit { limit })
            }
        }
    }
}
