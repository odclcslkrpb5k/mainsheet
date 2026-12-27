//! `DCTDecode` and `CCITTFaxDecode`: the decoders the family shares take their data whole, so it is gathered first; and of a
//! JPEG the end is found on the way, for the program goes on right behind it.

use paranoid_ccitt::{Coding, Params};
use paranoid_jpeg::{ColorSpace, Limits, Scale, Transform};

use super::{State, Step};

/// The most bytes that are gathered, and the most pixels they may make: with three bytes each as much again as all files
/// may hold together (`files.rs`).
const MAX_GATHERED: usize = 32 << 20;
const MAX_PIXELS: u64 = 1 << 24;

/// Units of work for one image: half a second.
const MAX_WORK: u64 = 1 << 29;

/// Where in a JPEG file a byte stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Before a marker, or in the data of a scan; whether the last byte was 0xFF.
    Between {
        is_marked: bool,
        in_scan: bool,
    },
    /// In the two bytes of a segment's length: the first one, if it is there; and whether a scan's data follows.
    Length {
        first: Option<u8>,
        is_scan: bool,
    },
    /// So many bytes before the end of a segment.
    Segment {
        left: usize,
        is_scan: bool,
    },
    End,
}

impl Place {
    /// Where the next byte stands, after `byte`.
    fn after(self, byte: u8) -> Self {
        let between = |in_scan| Self::Between { is_marked: false, in_scan };
        match self {
            Self::Between { is_marked: false, in_scan } => {
                Self::Between { is_marked: byte == 0xFF, in_scan }
            }
            Self::Between { is_marked: true, in_scan } => match byte {
                0xFF => self,
                // A byte that is no marker, and those that stand alone: restarts, the beginning, and one of no use.
                0x00 | 0x01 | 0xD0..=0xD8 => between(in_scan),
                0xD9 => Self::End,
                _ => Self::Length { first: None, is_scan: byte == 0xDA },
            },
            Self::Length { first: None, is_scan } => Self::Length { first: Some(byte), is_scan },
            Self::Length { first: Some(first), is_scan } => {
                // The length counts its own two bytes.
                let left = usize::from(u16::from_be_bytes([first, byte])).saturating_sub(2);
                if left == 0 { between(is_scan) } else { Self::Segment { left, is_scan } }
            }
            Self::Segment { left, is_scan } if left > 1 => {
                Self::Segment { left: left.saturating_sub(1), is_scan }
            }
            Self::Segment { is_scan, .. } => between(is_scan),
            Self::End => Self::End,
        }
    }
}

/// `DCTDecode`.
#[derive(Debug)]
pub(crate) struct Jpeg {
    gathered: Vec<u8>,
    place: Place,
    /// What the program says of the colours, if the file says nothing.
    transform: Option<i32>,
    /// The file is wanted as it is, and not its samples.
    is_raw: bool,
    pub(crate) work: u64,
}

impl Jpeg {
    pub(crate) fn new(transform: Option<i32>) -> Self {
        let place = Place::Between { is_marked: false, in_scan: false };
        Self { gathered: Vec::new(), place, transform, is_raw: false, work: 0 }
    }

    /// Has it give the file as it is, if nothing of it was read yet: whether it does.
    pub(crate) fn pass_on(&mut self) -> bool {
        self.is_raw |= self.gathered.is_empty();
        self.is_raw
    }

    pub(crate) fn size(&self) -> usize {
        self.gathered.capacity()
    }

    pub(super) fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let most = if self.is_raw { room.saturating_sub(out.len()) } else { input.len() };
        let mut used = 0usize;
        for byte in input.iter().take(most) {
            used = used.saturating_add(1);
            self.place = self.place.after(*byte);
            if self.place == Place::End {
                break;
            }
        }
        let now = input.get(..used).unwrap_or_default();
        if self.is_raw {
            out.extend_from_slice(now);
        } else if self.gathered.len().saturating_add(used) > MAX_GATHERED {
            return Step { used, state: State::Broken };
        } else {
            self.gathered.extend_from_slice(now);
        }
        if self.place != Place::End {
            return Step { used, state: State::Going };
        }
        let is_whole = self.is_raw || self.finish(out);
        Step { used, state: if is_whole { State::Ended } else { State::Broken } }
    }

    /// Decodes what was gathered, which may be cut short: whether anything came of it.
    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) -> bool {
        if self.is_raw {
            return true;
        }
        let data = std::mem::take(&mut self.gathered);
        let limits = Limits { max_side: 65_535, max_pixels: MAX_PIXELS, max_work: MAX_WORK };
        let Ok(info) = paranoid_jpeg::probe(&data, limits) else { return false };
        // As PDF has it, whose filter this is too (ISO 32000-2 §7.4.8): the file's own word, then the program's, and three
        // components are taken for the ones that are seldom called by name.
        let is_coded = match (info.adobe_transform, self.transform) {
            (Some(flag), _) => flag != 0,
            (None, Some(flag)) => flag != 0,
            (None, None) => info.components.len() == 3,
        } && info.color_space() != ColorSpace::Rgb;
        let transform = if is_coded { Transform::Force } else { Transform::None };
        let image = paranoid_jpeg::decode_metered(
            &data,
            Scale::Full,
            transform,
            false,
            limits,
            &mut self.work,
        );
        let Ok(image) = image else { return false };
        out.extend_from_slice(image.raster.samples());
        true
    }
}

/// `CCITTFaxDecode`.
#[derive(Debug)]
pub(crate) struct Fax {
    params: Params,
    /// Ones are white, as they are unless the program says otherwise.
    is_white_one: bool,
    /// All the data there will be is in sight: what the document holds.
    is_direct: bool,
    gathered: Vec<u8>,
    pub(crate) work: u64,
}

impl Fax {
    /// `kind` is the filter's `K`; `rows` is 0 if nobody knows.
    pub(crate) fn new(
        kind: i32,
        columns: u32,
        rows: u32,
        byte_align: bool,
        is_white_one: bool,
    ) -> Self {
        let coding = match kind {
            0 => Coding::Group3,
            1.. => Coding::Group3TwoD,
            _ => Coding::Group4,
        };
        let rows = Some(rows).filter(|r| *r > 0);
        let params = Params { coding, columns, rows, byte_align, lsb_first: false };
        Self { params, is_white_one, is_direct: false, gathered: Vec::new(), work: 0 }
    }

    pub(crate) fn see_all(&mut self) {
        self.is_direct = true;
    }

    pub(crate) fn size(&self) -> usize {
        self.gathered.capacity()
    }

    pub(super) fn step(&mut self, input: &[u8], out: &mut Vec<u8>) -> Step {
        if self.is_direct {
            let used = self.decode(input, out);
            return Step {
                used: used.unwrap_or(0),
                state: if used.is_some() { State::Ended } else { State::Broken },
            };
        }
        // Where its data ends only its source knows.
        if self.gathered.len().saturating_add(input.len()) > MAX_GATHERED {
            return Step { used: input.len(), state: State::Broken };
        }
        self.gathered.extend_from_slice(input);
        Step { used: input.len(), state: State::Going }
    }

    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) {
        let data = std::mem::take(&mut self.gathered);
        self.decode(&data, out);
    }

    /// Decodes `data`, and says how much of it that was.
    fn decode(&mut self, data: &[u8], out: &mut Vec<u8>) -> Option<usize> {
        let limits = paranoid_ccitt::Limits {
            max_side: 65_535,
            // Eight to a byte.
            max_pixels: MAX_PIXELS * 8,
            max_work: MAX_WORK,
        };
        let image =
            paranoid_ccitt::decode_metered(data, self.params, limits, &mut self.work).ok()?;
        // The decoder has 1 for black.
        let flip = if self.is_white_one { u8::MAX } else { 0 };
        out.extend(image.data.iter().map(|b| b ^ flip));
        Some(image.consumed)
    }
}
