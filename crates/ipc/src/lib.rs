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

pub mod run;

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

/// The longest address of a link that is told: past what browsers and servers take in practice.
pub const MAX_ADDRESS: usize = 4096;

/// The longest title of an entry of the outline, in bytes: 200 characters of four.
pub const MAX_TITLE: usize = 800;

/// The longest name of a layer, in bytes: 200 characters of four.
pub const MAX_NAME: usize = 800;

/// The most of a search's words that is sent, in bytes.
pub const MAX_NEEDLE: usize = 1024;

/// The most text of one selection that is told, in bytes: some fifty dense pages, and what one request to
/// an X server can hold.
pub const MAX_SELECTED: usize = 200_000;

/// Boxes that show one selection or one place found, at most.
pub const MAX_BOXES: usize = 4096;

/// Places found on one page, at most.
pub const MAX_FOUND: usize = 1 << 14;

/// The most pages of one chapter, in a document whose pages are counted a chapter at a time.
pub const MAX_CHAPTER_PAGES: u32 = 10_000;

/// How many times larger than it is written everything in a book is shown, in hundredths, step by step; and which step is the ordinary one.
pub const LETTERS: [u32; 11] = [70, 80, 90, 100, 110, 125, 140, 160, 180, 210, 250];
pub const ORDINARY_LETTERS: u32 = 3;

/// Chapters whose pages one [`Request::Known`] tells.
pub const KNOWN: usize = 6;

/// What [`Request::Known`] says of a chapter that ended a helper: it has one page, which cannot be shown.
pub const LOST: u32 = u32::MAX;

/// Bytes of text in one frame, after the word that says how many of them count.
const PIECE_BYTES: usize = FRAME - 8;

/// A piece of a password, an address or another text: at least one byte, at most [`PIECE_BYTES`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    len: u8,
    bytes: [u8; PIECE_BYTES],
}

impl fmt::Debug for Piece {
    /// Without the bytes: a fault that quotes a frame ends up on a terminal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Piece({} bytes)", self.len)
    }
}

impl Piece {
    /// The pieces of the first `most` bytes of `text`, in the order to send them.
    pub fn all(text: &[u8], most: usize) -> impl Iterator<Item = Self> + '_ {
        let counted = text.get(..most).unwrap_or(text);
        counted.chunks(PIECE_BYTES).filter_map(Self::first)
    }

    /// The first piece of `text`: `None` if that is empty.
    #[must_use]
    pub fn first(text: &[u8]) -> Option<Self> {
        let len = text.len().min(PIECE_BYTES);
        let mut bytes = [0; PIECE_BYTES];
        for (slot, byte) in bytes.iter_mut().zip(text) {
            *slot = *byte;
        }
        u8::try_from(len).ok().filter(|len| *len > 0).map(|len| Self { len, bytes })
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or_default()
    }

    fn encode(&self, kind: u8) -> Frame {
        let mut out = frame(kind, [u32::from(self.len), 0, 0, 0, 0, 0, 0]);
        for (slot, byte) in out.iter_mut().skip(8).zip(self.bytes()) {
            *slot = *byte;
        }
        out
    }

    /// The piece in a frame of the right kind: what is past its length must be zero.
    fn decode(f: &Frame, len: u32) -> Result<Self, Error> {
        let len = u8::try_from(len).map_err(|_e| Error::BadField)?;
        if len == 0 || usize::from(len) > PIECE_BYTES {
            return Err(Error::BadField);
        }
        let mut bytes = [0; PIECE_BYTES];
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
    /// Which link lies at a point of `page`, in thousandths of a point from the top left of the
    /// page as shown, and where it leads.
    LinkAt { page: u32, x_milli: u32, y_milli: u32 },
    /// The address of `link` of `page` (as [`Reply::ToAddress`] numbered it), from byte `from` on.
    Address { page: u32, link: u32, from: u32 },
    /// Entry `entry` of the document's outline, from 0.
    Entry { entry: u32 },
    /// The title of entry `entry`, from byte `from` on.
    Title { entry: u32, from: u32 },
    /// Line `line` of the list of the document's layers, from 0.
    Layer { line: u32 },
    /// The name on that line, from byte `from` on.
    LayerName { line: u32, from: u32 },
    /// Has the layer on that line shown from now on, or not. It is answered as `Layer` is, as things are then:
    /// others may have changed with it.
    Switch { line: u32, shown: bool },
    /// What the text says between two places of `page`, each in thousandths of a point from the top left
    /// of the page as shown.
    Select { page: u32, from: Spot, to: Spot, unit: Unit },
    /// A piece of what is to be found, before `Find`: the pieces are one after another.
    Needle(Piece),
    /// Where on `page` that is.
    Find { page: u32 },
    /// The place found on `page` with this number, from 0.
    Match { page: u32, index: u32 },
    /// Box `index` of what the last `Select` or `Match` was answered with.
    Box { index: u32 },
    /// Its text, from byte `from` on.
    Selected { from: u32 },
    /// How many pages chapter `chapter` has, in a document that says at first how many only the first has: one after another.
    Count { chapter: u32 },
    /// What another helper counted before: the pages of chapter `first` and of those behind it. 0 stands behind the last, [`LOST`] for one
    /// that is not to be read. It is answered as `Count` is, for the last of them.
    Known { first: u32, pages: [u32; KNOWN] },
    /// What stands at the top of `page`, by which it is found again when its number is another.
    PlaceOf { page: u32 },
    /// The number of the page on which that is now.
    PageWith { chapter: u32, at: u32 },
    /// Has everything in a book shown larger or smaller, by steps of [`LETTERS`]. All pages are others then, and are to be counted
    /// again from the first chapter on. It has no answer.
    Letters { step: u32 },
    /// Has the pages of a book painted light on dark from now on, or not. It has no answer.
    Dark { is_dark: bool },
    /// Exit.
    Quit,
}

/// A place on a page, in thousandths of a point from its top left as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub x_milli: u32,
    pub y_milli: u32,
}

/// What a selection is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Letters,
    Words,
    Lines,
}

impl Unit {
    fn code(self) -> u32 {
        match self {
            Self::Letters => 1,
            Self::Words => 2,
            Self::Lines => 3,
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        match code {
            1 => Ok(Self::Letters),
            2 => Ok(Self::Words),
            3 => Ok(Self::Lines),
            _ => Err(Error::BadField),
        }
    }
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
    /// The page is not as its format has it, or would take more work than a page may: of a format whose pages are drawn
    /// whole or not at all.
    Unreadable,
}

/// Why the document could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The bytes are of another format, by their beginning or by what a file of its kind has to hold.
    NotThisFormat,
    /// No document structure could be found, even by repair.
    Unreadable,
    /// The document has no pages.
    NoPages,
    /// It is encrypted, and needs a password.
    Locked,
    /// It is encrypted in a way the helper does not know.
    UnknownEncryption,
    /// It says two things, or breaks a rule by which others could read it as another document.
    Ambiguous,
    /// It is a book (EPUB), and the viewer for those has to show it.
    Book,
}

/// A place in the document: a page, and how many thousandths of a point down it as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub page: u32,
    pub top_milli: u32,
}

/// What stands on a line of the list of layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerState {
    /// Words above the lines that follow, and no layer.
    Heading,
    /// A layer; one that is locked cannot be switched.
    Layer { shown: bool, locked: bool },
}

impl LayerState {
    fn code(self) -> u32 {
        match self {
            Self::Heading => 0,
            Self::Layer { shown, locked } => {
                LAYER | if shown { SHOWN } else { 0 } | if locked { LOCKED } else { 0 }
            }
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        if code == 0 {
            return Ok(Self::Heading);
        }
        if code & LAYER == 0 || code & !(LAYER | SHOWN | LOCKED) != 0 {
            return Err(Error::BadField);
        }
        Ok(Self::Layer { shown: code & SHOWN != 0, locked: code & LOCKED != 0 })
    }
}

/// What the helper answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Locked down; `fds` has bit n set for each open descriptor n below 32.
    Ready { fds: u32 },
    /// The document opened. If it `grows`, these are its chapters, whose pages are to be counted.
    /// If it has `letters`, those can be made larger.
    Opened { pages: u32, repaired: bool, encrypted: bool, grows: bool, letters: bool },
    /// The document could not be opened.
    Refused(Refusal),
    /// A page's size as shown, in thousandths of a point.
    Geometry { page: u32, width_milli: u32, height_milli: u32 },
    /// Render `id` is in the framebuffer: `width × height` pixels. `features` names what the
    /// page used that is not drawn yet ([`FEATURES`]); `work` is the budget it spent.
    Rendered { id: u32, width: u32, height: u32, features: u32, work: u64 },
    /// No link lies at that point of `page`.
    NoLink { page: u32 },
    /// Link `link` of `page` leads to page `to` of this document, `top_milli` thousandths of a point
    /// down it as shown.
    ToPage { page: u32, link: u32, to: u32, top_milli: u32 },
    /// Link `link` of `page` leads to an address of `len` bytes: 1 to [`MAX_ADDRESS`].
    ToAddress { page: u32, link: u32, len: u32 },
    /// Link `link` of `page` leads to something no viewer follows.
    Elsewhere { page: u32, link: u32 },
    /// Entry `entry` of the outline: how deep it lies, the bytes of its title (at most
    /// [`MAX_TITLE`]), and where it leads.
    Entry { entry: u32, depth: u32, len: u32, place: Option<Place> },
    /// The outline has no entry `entry`, and none after it.
    NoEntry { entry: u32 },
    /// Line `line` of the list of layers: how deep it lies, the bytes of its name (at most [`MAX_NAME`]), and
    /// what it is.
    Layer { line: u32, depth: u32, len: u32, state: LayerState },
    /// The list of layers has no line `line`, and none after it.
    NoLayer { line: u32 },
    /// A part of `page`'s text: the boxes that show it (at most [`MAX_BOXES`]), and the bytes of its
    /// text (at most [`MAX_SELECTED`]).
    Part { page: u32, boxes: u32, len: u32 },
    /// How many places were found on `page`: at most [`MAX_FOUND`].
    Found { page: u32, count: u32 },
    /// Box `index`: its top left and its bottom right.
    Box { index: u32, from: Spot, to: Spot },
    /// Chapter `chapter` has `pages` pages, 1 to [`MAX_CHAPTER_PAGES`]; and whether it is the last.
    Counted { chapter: u32, pages: u32, is_last: bool },
    /// What stands at the top of a page: which chapter, and a number that means something to the helper only.
    PlaceIs { chapter: u32, at: u32 },
    /// The place asked about is on page `page`.
    PageIs { page: u32 },
    /// A piece of an address, a title or a selection.
    Text(Piece),
    /// Request `id` (a render) or the request about page `id` failed.
    Failed { id: u32, why: Failure },
}

/// What a page may use that is not drawn yet, by bit number in [`Reply::Rendered`]'s
/// `features`. The helper maps the interpreter's names onto these; a test there checks that
/// every name the interpreter has appears here.
pub const FEATURES: [&str; 15] = [
    "text",
    "image",
    "inline-image",
    "special-colour",
    "annotations",
    "damaged",
    "exhausted",
    "font-substituted",
    "font-missing",
    "jpeg-xr",
    "image-missing",
    "text-missing",
    "formulas",
    "other-versions",
    "letters-missing",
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

/// `count` is no more than `most`.
fn at_most(count: u32, most: usize) -> Result<(), Error> {
    if usize::try_from(count).is_ok_and(|c| c <= most) { Ok(()) } else { Err(Error::BadField) }
}

// Kind bytes. Requests and replies have their own spaces; 0 is never a kind, so an all-zero
// frame (a reader that got nothing) is refused.
const GO: u8 = 1;
const GEOMETRY: u8 = 2;
const RENDER: u8 = 3;
const QUIT: u8 = 4;
const PASSWORD: u8 = 5;
const LINK_AT: u8 = 6;
const ADDRESS: u8 = 7;
const ENTRY: u8 = 8;
const TITLE: u8 = 9;
const SELECT: u8 = 10;
const NEEDLE: u8 = 11;
const FIND: u8 = 12;
const MATCH: u8 = 13;
const BOX: u8 = 14;
const SELECTED: u8 = 15;
const LAYER_AT: u8 = 16;
const LAYER_NAME: u8 = 17;
const SWITCH: u8 = 18;
const COUNT: u8 = 19;
const KNOWN_PAGES: u8 = 20;
const PLACE_OF: u8 = 21;
const PAGE_WITH: u8 = 22;
const LETTERS_OF: u8 = 23;
const DARK: u8 = 24;

// Reply kinds, numbered on their own from 1.
const READY: u8 = 1;
const OPENED: u8 = 2;
const REFUSED: u8 = 3;
const GEOMETRY_REPLY: u8 = 4;
const RENDERED: u8 = 5;
const FAILED: u8 = 6;
const NO_LINK: u8 = 7;
const TO_PAGE: u8 = 8;
const TO_ADDRESS: u8 = 9;
const ELSEWHERE: u8 = 10;
const TEXT: u8 = 11;
const ENTRY_REPLY: u8 = 12;
const NO_ENTRY: u8 = 13;
const PART: u8 = 14;
const FOUND: u8 = 15;
const BOX_REPLY: u8 = 16;
const LAYER_REPLY: u8 = 17;
const NO_LAYER: u8 = 18;
const COUNTED: u8 = 19;
const PLACE_IS: u8 = 20;
const PAGE_IS: u8 = 21;

// Flag bits of `Reply::Opened`.
const REPAIRED: u32 = 1;
const ENCRYPTED: u32 = 2;
const GROWS: u32 = 4;
const HAS_LETTERS: u32 = 8;

// Bits of a `LayerState`: that it is a layer, and how it is.
const LAYER: u32 = 1;
const SHOWN: u32 = 2;
const LOCKED: u32 = 4;

impl Request {
    /// For a request that has a page read or drawn and builds on none before it: what [`Reply::Failed`] calls it. A helper
    /// that ran out of memory may be asked this again after it was replaced.
    #[must_use]
    pub fn alone(&self) -> Option<u32> {
        match self {
            Self::Render { id, .. } => Some(*id),
            Self::LinkAt { page, .. } | Self::Select { page, .. } | Self::Find { page } => {
                Some(*page)
            }
            Self::Count { chapter } => Some(*chapter),
            Self::Password(_)
            | Self::Go
            | Self::Geometry { .. }
            | Self::Address { .. }
            | Self::Entry { .. }
            | Self::Title { .. }
            | Self::Layer { .. }
            | Self::LayerName { .. }
            | Self::Switch { .. }
            | Self::Needle(_)
            | Self::Match { .. }
            | Self::Box { .. }
            | Self::Selected { .. }
            | Self::Known { .. }
            | Self::PlaceOf { .. }
            | Self::PageWith { .. }
            | Self::Letters { .. }
            | Self::Dark { .. }
            | Self::Quit => None,
        }
    }

    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Password(piece) => piece.encode(PASSWORD),
            Self::Go => frame(GO, [0; WORDS]),
            Self::Geometry { page } => frame(GEOMETRY, [page, 0, 0, 0, 0, 0, 0]),
            Self::Render { id, page, dpi_milli, x, y, width, height } => {
                frame(RENDER, [id, page, dpi_milli, x, y, width, height])
            }
            Self::LinkAt { page, x_milli, y_milli } => {
                frame(LINK_AT, [page, x_milli, y_milli, 0, 0, 0, 0])
            }
            Self::Address { page, link, from } => frame(ADDRESS, [page, link, from, 0, 0, 0, 0]),
            Self::Select { page, from, to, unit } => frame(
                SELECT,
                [page, from.x_milli, from.y_milli, to.x_milli, to.y_milli, unit.code(), 0],
            ),
            Self::Needle(piece) => piece.encode(NEEDLE),
            Self::Find { page } => frame(FIND, [page, 0, 0, 0, 0, 0, 0]),
            Self::Match { page, index } => frame(MATCH, [page, index, 0, 0, 0, 0, 0]),
            Self::Box { index } => frame(BOX, [index, 0, 0, 0, 0, 0, 0]),
            Self::Selected { from } => frame(SELECTED, [from, 0, 0, 0, 0, 0, 0]),
            Self::Entry { entry } => frame(ENTRY, [entry, 0, 0, 0, 0, 0, 0]),
            Self::Title { entry, from } => frame(TITLE, [entry, from, 0, 0, 0, 0, 0]),
            Self::Layer { line } => frame(LAYER_AT, [line, 0, 0, 0, 0, 0, 0]),
            Self::LayerName { line, from } => frame(LAYER_NAME, [line, from, 0, 0, 0, 0, 0]),
            Self::Switch { line, shown } => frame(SWITCH, [line, u32::from(shown), 0, 0, 0, 0, 0]),
            Self::Count { chapter } => frame(COUNT, [chapter, 0, 0, 0, 0, 0, 0]),
            Self::Known { first, pages } => {
                let mut words = [first; WORDS];
                for (slot, said) in words.iter_mut().skip(1).zip(pages) {
                    *slot = said;
                }
                frame(KNOWN_PAGES, words)
            }
            Self::PlaceOf { page } => frame(PLACE_OF, [page, 0, 0, 0, 0, 0, 0]),
            Self::PageWith { chapter, at } => frame(PAGE_WITH, [chapter, at, 0, 0, 0, 0, 0]),
            Self::Letters { step } => frame(LETTERS_OF, [step, 0, 0, 0, 0, 0, 0]),
            Self::Dark { is_dark } => frame(DARK, [u32::from(is_dark), 0, 0, 0, 0, 0, 0]),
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
            SELECT => {
                spare_zero(&w, 6)?;
                let (from, to) =
                    (Spot { x_milli: w1, y_milli: w2 }, Spot { x_milli: w3, y_milli: w4 });
                Ok(Self::Select { page: w0, from, to, unit: Unit::from_code(w5)? })
            }
            NEEDLE => Piece::decode(f, w0).map(Self::Needle),
            FIND => spare_zero(&w, 1).map(|()| Self::Find { page: w0 }),
            MATCH => spare_zero(&w, 2).map(|()| Self::Match { page: w0, index: w1 }),
            BOX => spare_zero(&w, 1).map(|()| Self::Box { index: w0 }),
            SELECTED => spare_zero(&w, 1).map(|()| Self::Selected { from: w0 }),
            ENTRY => spare_zero(&w, 1).map(|()| Self::Entry { entry: w0 }),
            TITLE => spare_zero(&w, 2).map(|()| Self::Title { entry: w0, from: w1 }),
            LAYER_AT => spare_zero(&w, 1).map(|()| Self::Layer { line: w0 }),
            LAYER_NAME => spare_zero(&w, 2).map(|()| Self::LayerName { line: w0, from: w1 }),
            SWITCH => {
                spare_zero(&w, 2)?;
                let shown = match w1 {
                    0 => false,
                    1 => true,
                    _ => return Err(Error::BadField),
                };
                Ok(Self::Switch { line: w0, shown })
            }
            COUNT => spare_zero(&w, 1).map(|()| Self::Count { chapter: w0 }),
            PLACE_OF => spare_zero(&w, 1).map(|()| Self::PlaceOf { page: w0 }),
            PAGE_WITH => spare_zero(&w, 2).map(|()| Self::PageWith { chapter: w0, at: w1 }),
            DARK => {
                spare_zero(&w, 1)?;
                at_most(w0, 1)?;
                Ok(Self::Dark { is_dark: w0 == 1 })
            }
            LETTERS_OF => {
                spare_zero(&w, 1)?;
                // (Steps count from 0.)
                at_most(w0.saturating_add(1), LETTERS.len())?;
                Ok(Self::Letters { step: w0 })
            }
            KNOWN_PAGES => {
                let pages = [w1, w2, w3, w4, w5, w6];
                let said = pages.iter().take_while(|pages| **pages != 0).count();
                let is_right = |pages: &u32| *pages <= MAX_CHAPTER_PAGES || *pages == LOST;
                // None is told of without any, and nothing stands behind the last.
                if said == 0
                    || !pages.iter().all(is_right)
                    || pages.iter().skip(said).any(|pages| *pages != 0)
                {
                    return Err(Error::BadField);
                }
                Ok(Self::Known { first: w0, pages })
            }
            LINK_AT => {
                spare_zero(&w, 3)?;
                Ok(Self::LinkAt { page: w0, x_milli: w1, y_milli: w2 })
            }
            ADDRESS => {
                spare_zero(&w, 3)?;
                Ok(Self::Address { page: w0, link: w1, from: w2 })
            }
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
            Self::Unreadable => 5,
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        match code {
            1 => Ok(Self::NoSuchPage),
            2 => Ok(Self::TooLarge),
            3 => Ok(Self::OutOfMemory),
            4 => Ok(Self::BadRequest),
            5 => Ok(Self::Unreadable),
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
            Self::Ambiguous => 6,
            Self::Book => 7,
        }
    }

    fn from_code(code: u32) -> Result<Self, Error> {
        match code {
            1 => Ok(Self::NotThisFormat),
            2 => Ok(Self::Unreadable),
            3 => Ok(Self::NoPages),
            4 => Ok(Self::Locked),
            5 => Ok(Self::UnknownEncryption),
            6 => Ok(Self::Ambiguous),
            7 => Ok(Self::Book),
            _ => Err(Error::BadField),
        }
    }
}

impl Reply {
    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Ready { fds } => frame(READY, [fds, 0, 0, 0, 0, 0, 0]),
            Self::Opened { pages, repaired, encrypted, grows, letters } => {
                let flag = |is: bool, bit: u32| if is { bit } else { 0 };
                let flags = flag(repaired, REPAIRED)
                    | flag(encrypted, ENCRYPTED)
                    | flag(grows, GROWS)
                    | flag(letters, HAS_LETTERS);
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
            Self::NoLink { page } => frame(NO_LINK, [page, 0, 0, 0, 0, 0, 0]),
            Self::ToPage { page, link, to, top_milli } => {
                frame(TO_PAGE, [page, link, to, top_milli, 0, 0, 0])
            }
            Self::ToAddress { page, link, len } => frame(TO_ADDRESS, [page, link, len, 0, 0, 0, 0]),
            Self::Elsewhere { page, link } => frame(ELSEWHERE, [page, link, 0, 0, 0, 0, 0]),
            Self::Entry { entry, depth, len, place } => {
                let (there, Place { page, top_milli }) = match place {
                    Some(place) => (1, place),
                    None => (0, Place { page: 0, top_milli: 0 }),
                };
                frame(ENTRY_REPLY, [entry, depth, len, there, page, top_milli, 0])
            }
            Self::Part { page, boxes, len } => frame(PART, [page, boxes, len, 0, 0, 0, 0]),
            Self::Found { page, count } => frame(FOUND, [page, count, 0, 0, 0, 0, 0]),
            Self::Box { index, from, to } => {
                frame(BOX_REPLY, [index, from.x_milli, from.y_milli, to.x_milli, to.y_milli, 0, 0])
            }
            Self::Layer { line, depth, len, state } => {
                frame(LAYER_REPLY, [line, depth, len, state.code(), 0, 0, 0])
            }
            Self::NoLayer { line } => frame(NO_LAYER, [line, 0, 0, 0, 0, 0, 0]),
            Self::NoEntry { entry } => frame(NO_ENTRY, [entry, 0, 0, 0, 0, 0, 0]),
            Self::Counted { chapter, pages, is_last } => {
                frame(COUNTED, [chapter, pages, u32::from(is_last), 0, 0, 0, 0])
            }
            Self::PlaceIs { chapter, at } => frame(PLACE_IS, [chapter, at, 0, 0, 0, 0, 0]),
            Self::PageIs { page } => frame(PAGE_IS, [page, 0, 0, 0, 0, 0, 0]),
            Self::Text(piece) => piece.encode(TEXT),
            Self::Failed { id, why } => frame(FAILED, [id, why.code(), 0, 0, 0, 0, 0]),
        }
    }

    /// The document opened, and what its flags say of it.
    fn opened(pages: u32, flags: u32) -> Result<Self, Error> {
        if flags & !(REPAIRED | ENCRYPTED | GROWS | HAS_LETTERS) != 0 {
            return Err(Error::BadField);
        }
        let is = |bit: u32| flags & bit != 0;
        let (repaired, encrypted) = (is(REPAIRED), is(ENCRYPTED));
        Ok(Self::Opened { pages, repaired, encrypted, grows: is(GROWS), letters: is(HAS_LETTERS) })
    }

    /// # Errors
    /// [`Error`] if the frame is not exactly the encoding of a reply.
    pub fn decode(f: &Frame) -> Result<Self, Error> {
        let (kind, w) = split(f)?;
        let [w0, w1, w2, w3, w4, w5, _] = w;
        match kind {
            READY => spare_zero(&w, 1).map(|()| Self::Ready { fds: w0 }),
            OPENED => spare_zero(&w, 2).and_then(|()| Self::opened(w0, w1)),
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
            NO_LINK => spare_zero(&w, 1).map(|()| Self::NoLink { page: w0 }),
            TO_PAGE => {
                spare_zero(&w, 4)?;
                Ok(Self::ToPage { page: w0, link: w1, to: w2, top_milli: w3 })
            }
            TO_ADDRESS => {
                spare_zero(&w, 3)?;
                let longest = u32::try_from(MAX_ADDRESS).unwrap_or(0);
                if !(1..=longest).contains(&w2) {
                    return Err(Error::BadField);
                }
                Ok(Self::ToAddress { page: w0, link: w1, len: w2 })
            }
            ELSEWHERE => spare_zero(&w, 2).map(|()| Self::Elsewhere { page: w0, link: w1 }),
            ENTRY_REPLY => {
                spare_zero(&w, 6)?;
                let place = match (w3, w4, w5) {
                    (0, 0, 0) => None,
                    (1, page, top_milli) => Some(Place { page, top_milli }),
                    _ => return Err(Error::BadField),
                };
                at_most(w2, MAX_TITLE)?;
                Ok(Self::Entry { entry: w0, depth: w1, len: w2, place })
            }
            PART => {
                spare_zero(&w, 3)?;
                at_most(w1, MAX_BOXES)?;
                at_most(w2, MAX_SELECTED)?;
                Ok(Self::Part { page: w0, boxes: w1, len: w2 })
            }
            FOUND => {
                spare_zero(&w, 2)?;
                at_most(w1, MAX_FOUND)?;
                Ok(Self::Found { page: w0, count: w1 })
            }
            BOX_REPLY => {
                spare_zero(&w, 5)?;
                let (from, to) =
                    (Spot { x_milli: w1, y_milli: w2 }, Spot { x_milli: w3, y_milli: w4 });
                if w1 > w3 || w2 > w4 {
                    return Err(Error::BadField);
                }
                Ok(Self::Box { index: w0, from, to })
            }
            LAYER_REPLY => {
                spare_zero(&w, 4)?;
                at_most(w2, MAX_NAME)?;
                let state = LayerState::from_code(w3)?;
                Ok(Self::Layer { line: w0, depth: w1, len: w2, state })
            }
            NO_LAYER => spare_zero(&w, 1).map(|()| Self::NoLayer { line: w0 }),
            NO_ENTRY => spare_zero(&w, 1).map(|()| Self::NoEntry { entry: w0 }),
            COUNTED => {
                spare_zero(&w, 3)?;
                if !(1..=MAX_CHAPTER_PAGES).contains(&w1) || w2 > 1 {
                    return Err(Error::BadField);
                }
                Ok(Self::Counted { chapter: w0, pages: w1, is_last: w2 == 1 })
            }
            PLACE_IS => spare_zero(&w, 2).map(|()| Self::PlaceIs { chapter: w0, at: w1 }),
            PAGE_IS => spare_zero(&w, 1).map(|()| Self::PageIs { page: w0 }),
            TEXT => Piece::decode(f, w0).map(Self::Text),
            other => Err(Error::UnknownKind(other)),
        }
    }
}
