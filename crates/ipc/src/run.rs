//! The protocol between the PostScript viewer and its runner, the confined program that runs the document
//! (docs/plan-postscript.md §4). The frames are as in the crate's own protocol, but the messages are others: the
//! runner is asked nothing about pages, only to go on.
//!
//! The sequence: the runner locks itself down and sends [`Answer::Ready`]; the viewer checks the lockdown and sends
//! [`Order::Go`]; the runner sends [`Answer::Size`]. Then each [`Order::On`] has it run one slice, and it answers with
//! what came of it. After [`Answer::End`] there is nothing more to ask.

use crate::{Error, Frame, frame, spare_zero, split};

/// How much a program may do in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowance {
    /// While somebody is looking at it.
    Reading,
    /// For a check, an image file or a thumbnail: a quarter of that.
    Brief,
}

/// What the viewer tells the runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The lockdown checked out: read the document.
    Go(Allowance),
    /// Run on for one slice.
    On,
    /// Exit.
    Quit,
}

/// Why a program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It came to its end.
    Finished,
    /// An error of the language that it did not catch, by its place in [`ERRORS`].
    Error(u8),
    /// It has used up what one page may cost, what decoding for one page may cost, or what the document may.
    PageWork,
    Decoding,
    DocumentWork,
    /// A page has become too large.
    PageFull,
    /// There was not enough memory to begin.
    NoMemory,
    /// The file is not PostScript after all.
    NotThisFormat,
}

/// The errors of the language by name, in the order of the interpreter's own list (`mainsheet-ps-lang`, whose numbers
/// begin at 1): the viewer links nothing of that, and a test of the runner holds the two together.
pub const ERRORS: [&str; 23] = [
    "dictfull",
    "dictstackoverflow",
    "dictstackunderflow",
    "execstackoverflow",
    "invalidaccess",
    "invalidexit",
    "invalidfileaccess",
    "invalidfont",
    "invalidrestore",
    "ioerror",
    "limitcheck",
    "nocurrentpoint",
    "rangecheck",
    "stackoverflow",
    "stackunderflow",
    "syntaxerror",
    "typecheck",
    "undefined",
    "undefinedfilename",
    "undefinedresource",
    "undefinedresult",
    "unmatchedmark",
    "VMerror",
];

/// What the runner answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Locked down, holding these descriptors (a bit set).
    Ready {
        fds: u32,
    },
    /// How large the first page will be, as the document's comments promise it, in thousandths of a point.
    Size {
        width_milli: u32,
        height_milli: u32,
    },
    /// A slice was run, and there is more to do.
    NotYet,
    /// A page lies in the shared memory: this many bytes from its beginning, until the next order.
    Page {
        length: u32,
    },
    End(End),
}

// The kind bytes: one range for each direction, apart from those of the other protocol, so that a frame of one is none
// of the other.
const GO: u8 = 0x41;
const ON: u8 = 0x42;
const QUIT: u8 = 0x43;
const READY: u8 = 0xc1;
const SIZE: u8 = 0xc2;
const NOT_YET: u8 = 0xc3;
const PAGE: u8 = 0xc4;
const END: u8 = 0xc5;

impl Order {
    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Go(Allowance::Reading) => frame(GO, [0; 7]),
            Self::Go(Allowance::Brief) => frame(GO, [1, 0, 0, 0, 0, 0, 0]),
            Self::On => frame(ON, [0; 7]),
            Self::Quit => frame(QUIT, [0; 7]),
        }
    }

    /// # Errors
    /// [`Error`] if the frame is not exactly one of these messages.
    pub fn decode(f: &Frame) -> Result<Self, Error> {
        let (kind, w) = split(f)?;
        match kind {
            GO => {
                spare_zero(&w, 1)?;
                match w {
                    [0, ..] => Ok(Self::Go(Allowance::Reading)),
                    [1, ..] => Ok(Self::Go(Allowance::Brief)),
                    _ => Err(Error::BadField),
                }
            }
            ON => spare_zero(&w, 0).map(|()| Self::On),
            QUIT => spare_zero(&w, 0).map(|()| Self::Quit),
            other => Err(Error::UnknownKind(other)),
        }
    }
}

impl End {
    fn code(self) -> (u32, u32) {
        match self {
            Self::Finished => (0, 0),
            Self::Error(number) => (1, u32::from(number)),
            Self::PageWork => (2, 0),
            Self::Decoding => (3, 0),
            Self::DocumentWork => (4, 0),
            Self::PageFull => (5, 0),
            Self::NoMemory => (6, 0),
            Self::NotThisFormat => (7, 0),
        }
    }

    fn of(code: u32, number: u32) -> Option<Self> {
        let error = u8::try_from(number).ok().filter(|n| usize::from(*n) < ERRORS.len());
        match (code, number) {
            (0, 0) => Some(Self::Finished),
            (1, _) => error.map(Self::Error),
            (2, 0) => Some(Self::PageWork),
            (3, 0) => Some(Self::Decoding),
            (4, 0) => Some(Self::DocumentWork),
            (5, 0) => Some(Self::PageFull),
            (6, 0) => Some(Self::NoMemory),
            (7, 0) => Some(Self::NotThisFormat),
            _ => None,
        }
    }
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Finished => f.write_str("the program has ended"),
            Self::Error(number) => {
                let name = ERRORS.get(usize::from(*number)).copied().unwrap_or("unknown");
                write!(f, "the program stopped at an error: {name}")
            }
            Self::PageWork => f.write_str("the program was stopped: a page took too much work"),
            Self::Decoding => {
                f.write_str("the program was stopped: the images of a page took too much work")
            }
            Self::DocumentWork => {
                f.write_str("the program was stopped: the document took too much work")
            }
            Self::PageFull => f.write_str("the program was stopped: a page became too large"),
            Self::NoMemory => f.write_str("not enough memory to run the program"),
            Self::NotThisFormat => f.write_str("this is not a PostScript file"),
        }
    }
}

impl Answer {
    #[must_use]
    pub fn encode(&self) -> Frame {
        match *self {
            Self::Ready { fds } => frame(READY, [fds, 0, 0, 0, 0, 0, 0]),
            Self::Size { width_milli, height_milli } => {
                frame(SIZE, [width_milli, height_milli, 0, 0, 0, 0, 0])
            }
            Self::NotYet => frame(NOT_YET, [0; 7]),
            Self::Page { length } => frame(PAGE, [length, 0, 0, 0, 0, 0, 0]),
            Self::End(end) => {
                let (code, number) = end.code();
                frame(END, [code, number, 0, 0, 0, 0, 0])
            }
        }
    }

    /// # Errors
    /// [`Error`] if the frame is not exactly one of these messages.
    pub fn decode(f: &Frame) -> Result<Self, Error> {
        let (kind, w) = split(f)?;
        let [first, second, ..] = w;
        match kind {
            READY => spare_zero(&w, 1).map(|()| Self::Ready { fds: first }),
            SIZE => {
                spare_zero(&w, 2).map(|()| Self::Size { width_milli: first, height_milli: second })
            }
            NOT_YET => spare_zero(&w, 0).map(|()| Self::NotYet),
            PAGE => spare_zero(&w, 1).map(|()| Self::Page { length: first }),
            END => {
                spare_zero(&w, 2)?;
                End::of(first, second).map(Self::End).ok_or(Error::BadField)
            }
            other => Err(Error::UnknownKind(other)),
        }
    }
}
