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
//! The protocol between a viewer and its render helper (docs/plan.md §4).
//!
//! Every message, both ways, is one frame of [`FRAME`] bytes: a kind byte, three zero bytes,
//! then seven little-endian `u32` words. A message uses the words it needs; every other byte
//! must be zero. So each message has exactly one encoding, and [`Request::decode`] and
//! [`Reply::decode`] take a frame whole or refuse it whole: an unknown kind, a nonzero spare
//! byte or a field out of range is an [`Error`], never a guess.
//!
//! The helper is untrusted once it has the go-ahead, so the viewer treats every [`Reply`] as
//! hostile: decoding is the first check, and the viewer still checks each value against what it
//! asked for (a page it requested, a size that fits its framebuffer).
//!
//! The sequence: the helper locks itself down and sends [`Reply::Ready`]; the viewer checks the
//! lockdown and sends [`Request::Go`]; the helper opens the document and sends
//! [`Reply::Opened`] or [`Reply::Refused`]; then requests and replies alternate, one at a time.

use std::fmt;

/// The size of every frame: a 4-byte header and seven 4-byte words. Small enough to read and
/// write whole in one call; large enough for the biggest message (a render request).
pub const FRAME: usize = 32;

/// The words after the header.
const WORDS: usize = 7;

/// One frame on the wire.
pub type Frame = [u8; FRAME];

/// Why a frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The kind byte names no message.
    UnknownKind(u8),
    /// A byte the message does not use is not zero.
    SpareNotZero,
    /// A field holds a value it may not (an unknown reason, a flag bit not defined).
    BadField,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(k) => write!(f, "unknown frame kind {k}"),
            Self::SpareNotZero => f.write_str("a spare byte of the frame is not zero"),
            Self::BadField => f.write_str("a field of the frame is out of range"),
        }
    }
}

impl std::error::Error for Error {}

/// The most of a password that is sent: no format reads more of one than 127 bytes (PDF 2.0).
pub const MAX_PASSWORD: usize = 128;

/// Bytes of a password in one frame, after the word that says how many of them count.
const PASSWORD_BYTES: usize = FRAME - 8;

/// A piece of a password: at least one byte, at most [`PASSWORD_BYTES`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    len: u8,
    bytes: [u8; PASSWORD_BYTES],
}

impl fmt::Debug for Piece {
    /// Without the bytes: a fault that quotes a frame ends up on a terminal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Piece({} bytes)", self.len)
    }
}

impl Piece {
    /// The pieces of the first [`MAX_PASSWORD`] bytes of `password`, in the order to send them.
    pub fn all(password: &[u8]) -> impl Iterator<Item = Self> + '_ {
        let counted = password.get(..MAX_PASSWORD).unwrap_or(password);
        counted.chunks(PASSWORD_BYTES).map(|chunk| {
            let mut bytes = [0; PASSWORD_BYTES];
            for (slot, byte) in bytes.iter_mut().zip(chunk) {
                *slot = *byte;
            }
            Self { len: u8::try_from(chunk.len()).unwrap_or(0), bytes }
        })
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or_default()
    }

    fn encode(&self) -> Frame {
        let mut out = frame(PASSWORD, [u32::from(self.len), 0, 0, 0, 0, 0, 0]);
        for (slot, byte) in out.iter_mut().skip(8).zip(self.bytes()) {
            *slot = *byte;
        }
        out
    }

    /// The piece in a frame of the right kind: what is past its length must be zero.
    fn decode(f: &Frame, len: u32) -> Result<Self, Error> {
        let len = u8::try_from(len).map_err(|_e| Error::BadField)?;
        if len == 0 || usize::from(len) > PASSWORD_BYTES {
            return Err(Error::BadField);
        }
        let mut bytes = [0; PASSWORD_BYTES];
        for (slot, byte) in bytes.iter_mut().zip(f.iter().skip(8)) {
            *slot = *byte;
        }
        if bytes.iter().skip(usize::from(len)).any(|b| *b != 0) {
            return Err(Error::SpareNotZero);
        }
        Ok(Self { len, bytes })
    }
}

/// What the viewer asks of the helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// A piece of the document's password, before `Go`: the pieces are one after another.
    Password(Piece),
    /// The lockdown checked out: open the document.
    Go,
    /// The size of a page as shown.
    Geometry { page: u32 },
    /// Render the viewport `x, y, width, height` (device pixels from the top left) of `page` at
    /// `dpi_milli / 1000` dots per inch into the framebuffer, `width × 4` bytes a row, BGRX.
    Render { id: u32, page: u32, dpi_milli: u32, x: u32, y: u32, width: u32, height: u32 },
    /// Exit.
    Quit,
}

/// Why the helper could not do what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The page number is past the last page.
    NoSuchPage,
    /// The page or viewport is too large to render, or its size is not a number.
    TooLarge,
    /// The helper's memory could not hold the render.
    OutOfMemory,
    /// The request itself was malformed (a resolution of 0, say).
    BadRequest,
}

/// Why the document could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The bytes do not start like the format, within the first KiB.
    NotThisFormat,
    /// No document structure could be found, even by repair.
    Unreadable,
    /// The document has no pages.
    NoPages,
    /// It is encrypted, and needs a password.
    Locked,
    /// It is encrypted in a way the helper does not know.
    UnknownEncryption,
}

/// What the helper answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Locked down; `fds` has bit n set for each open descriptor n below 32.
    Ready { fds: u32 },
    /// The document opened.
    Opened { pages: u32, repaired: bool, encrypted: bool },
    /// The document could not be opened.
    Refused(Refusal),
    /// A page's size as shown, in thousandths of a point.
    Geometry { page: u32, width_milli: u32, height_milli: u32 },
    /// Render `id` is in the framebuffer: `width × height` pixels. `features` names what the
    /// page used that is not drawn yet ([`FEATURES`]); `work` is the budget it spent.
    Rendered { id: u32, width: u32, height: u32, features: u32, work: u64 },
    /// Request `id` (a render) or the geometry request for page `id` failed.
    Failed { id: u32, why: Failure },
}

/// What a page may use that is not drawn yet, by bit number in [`Reply::Rendered`]'s
/// `features`. The helper maps the interpreter's names onto these; a test there checks that
/// every name the interpreter has appears here.
pub const FEATURES: [&str; 10] = [
    "text",
    "image",
    "inline-image",
    "special-colour",
    "optional-content",
    "annotations",
    "damaged",
    "exhausted",
    "font-substituted",
    "font-missing",
];

/// The bit for feature `name`, if it is one of [`FEATURES`].
#[must_use]
pub fn feature_bit(name: &str) -> Option<u32> {
    let index = FEATURES.iter().position(|f| *f == name)?;
    u32::try_from(index).ok().and_then(|i| 1u32.checked_shl(i))
}

/// The names of the features set in `bits`, in [`FEATURES`] order; undefined bits are ignored.
pub fn feature_names(bits: u32) -> impl Iterator<Item = &'static str> {
    FEATURES.iter().enumerate().filter_map(move |(i, name)| {
        let bit = u32::try_from(i).ok().and_then(|i| 1u32.checked_shl(i))?;
        (bits & bit != 0).then_some(*name)
    })
}

/// The bits [`FEATURES`] defines.
fn defined_features() -> u32 {
    FEATURES.iter().filter_map(|name| feature_bit(name)).fold(0, |all, bit| all | bit)
}

/// A frame from its kind and words.
fn frame(kind: u8, words: [u32; WORDS]) -> Frame {
    let mut out = [0u8; FRAME];
    if let Some(k) = out.first_mut() {
        *k = kind;
    }
    if let Some(body) = out.get_mut(4..) {
        for (chunk, word) in body.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *chunk = word.to_le_bytes();
        }
    }
    out
}

/// A frame's kind and words, after checking its three header spare bytes are zero.
fn split(f: &Frame) -> Result<(u8, [u32; WORDS]), Error> {
    let [kind, a, b, c, ref body @ ..] = *f;
    if a != 0 || b != 0 || c != 0 {
        return Err(Error::SpareNotZero);
    }
    let mut words = [0u32; WORDS];
    for (word, chunk) in words.iter_mut().zip(body.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*chunk);
    }
    Ok((kind, words))
}

/// A `u64` as its low and high words.
fn halves(v: u64) -> (u32, u32) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = v.to_le_bytes();
    (u32::from_le_bytes([b0, b1, b2, b3]), u32::from_le_bytes([b4, b5, b6, b7]))
}

/// A `u64` from its low and high words.
fn join(lo: u32, hi: u32) -> u64 {
    let ([b0, b1, b2, b3], [b4, b5, b6, b7]) = (lo.to_le_bytes(), hi.to_le_bytes());
    u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7])
}

/// `words` beyond the first `used` must be zero.
fn spare_zero(words: &[u32; WORDS], used: usize) -> Result<(), Error> {
    if words.iter().skip(used).all(|w| *w == 0) { Ok(()) } else { Err(Error::SpareNotZero) }
}

// Kind bytes. Requests and replies have their own spaces; 0 is never a kind, so an all-zero
// frame (a reader that got nothing) is refused.
const GO: u8 = 1;
const GEOMETRY: u8 = 2;
const RENDER: u8 = 3;
const QUIT: u8 = 4;
const PASSWORD: u8 = 5;

// Reply kinds, numbered on their own from 1.
const READY: u8 = 1;
const OPENED: u8 = 2;
const REFUSED: u8 = 3;
const GEOMETRY_REPLY: u8 = 4;
const RENDERED: u8 = 5;
const FAILED: u8 = 6;

// Flag bits of `Reply::Opened`.
const REPAIRED: u32 = 1;
const ENCRYPTED: u32 = 2;

impl Request {
    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Password(piece) => piece.encode(),
            Self::Go => frame(GO, [0; WORDS]),
            Self::Geometry { page } => frame(GEOMETRY, [page, 0, 0, 0, 0, 0, 0]),
            Self::Render { id, page, dpi_milli, x, y, width, height } => {
                frame(RENDER, [id, page, dpi_milli, x, y, width, height])
            }
            Self::Quit => frame(QUIT, [0; WORDS]),
        }
    }

    /// # Errors
    /// [`Error`] if the frame is not exactly the encoding of a request.
    pub fn decode(f: &Frame) -> Result<Self, Error> {
        let (kind, w) = split(f)?;
        let [w0, w1, w2, w3, w4, w5, w6] = w;
        match kind {
            GO => spare_zero(&w, 0).map(|()| Self::Go),
            GEOMETRY => spare_zero(&w, 1).map(|()| Self::Geometry { page: w0 }),
            RENDER => Ok(Self::Render {
                id: w0,
                page: w1,
                dpi_milli: w2,
                x: w3,
                y: w4,
                width: w5,
                height: w6,
            }),
            QUIT => spare_zero(&w, 0).map(|()| Self::Quit),
            PASSWORD => Piece::decode(f, w0).map(Self::Password),
            other => Err(Error::UnknownKind(other)),
        }
    }
}

impl Failure {
    fn code(self) -> u32 {
        match self {
            Self::NoSuchPage => 1,
            Self::TooLarge => 2,
            Self::OutOfMemory => 3,
            Self::BadRequest => 4,
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        match code {
            1 => Ok(Self::NoSuchPage),
            2 => Ok(Self::TooLarge),
            3 => Ok(Self::OutOfMemory),
            4 => Ok(Self::BadRequest),
            _ => Err(Error::BadField),
        }
    }
}

impl Refusal {
    fn code(self) -> u32 {
        match self {
            Self::NotThisFormat => 1,
            Self::Unreadable => 2,
            Self::NoPages => 3,
            Self::Locked => 4,
            Self::UnknownEncryption => 5,
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        match code {
            1 => Ok(Self::NotThisFormat),
            2 => Ok(Self::Unreadable),
            3 => Ok(Self::NoPages),
            4 => Ok(Self::Locked),
            5 => Ok(Self::UnknownEncryption),
            _ => Err(Error::BadField),
        }
    }
}

impl Reply {
    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Ready { fds } => frame(READY, [fds, 0, 0, 0, 0, 0, 0]),
            Self::Opened { pages, repaired, encrypted } => {
                let flags =
                    if repaired { REPAIRED } else { 0 } | if encrypted { ENCRYPTED } else { 0 };
                frame(OPENED, [pages, flags, 0, 0, 0, 0, 0])
            }
            Self::Refused(why) => frame(REFUSED, [why.code(), 0, 0, 0, 0, 0, 0]),
            Self::Geometry { page, width_milli, height_milli } => {
                frame(GEOMETRY_REPLY, [page, width_milli, height_milli, 0, 0, 0, 0])
            }
            Self::Rendered { id, width, height, features, work } => {
                let (lo, hi) = halves(work);
                frame(RENDERED, [id, width, height, features, lo, hi, 0])
            }
            Self::Failed { id, why } => frame(FAILED, [id, why.code(), 0, 0, 0, 0, 0]),
        }
    }

    /// # Errors
    /// [`Error`] if the frame is not exactly the encoding of a reply.
    pub fn decode(f: &Frame) -> Result<Self, Error> {
        let (kind, w) = split(f)?;
        let [w0, w1, w2, w3, w4, w5, _] = w;
        match kind {
            READY => spare_zero(&w, 1).map(|()| Self::Ready { fds: w0 }),
            OPENED => {
                spare_zero(&w, 2)?;
                if w1 & !(REPAIRED | ENCRYPTED) != 0 {
                    return Err(Error::BadField);
                }
                Ok(Self::Opened {
                    pages: w0,
                    repaired: w1 & REPAIRED != 0,
                    encrypted: w1 & ENCRYPTED != 0,
                })
            }
            REFUSED => {
                spare_zero(&w, 1)?;
                Refusal::from_code(w0).map(Self::Refused)
            }
            GEOMETRY_REPLY => {
                spare_zero(&w, 3)?;
                Ok(Self::Geometry { page: w0, width_milli: w1, height_milli: w2 })
            }
            RENDERED => {
                spare_zero(&w, 6)?;
                if w3 & !defined_features() != 0 {
                    return Err(Error::BadField);
                }
                let work = join(w4, w5);
                Ok(Self::Rendered { id: w0, width: w1, height: w2, features: w3, work })
            }
            FAILED => {
                spare_zero(&w, 2)?;
                Failure::from_code(w1).map(|why| Self::Failed { id: w0, why })
            }
            other => Err(Error::UnknownKind(other)),
        }
    }
}
