//! What can go wrong in a program (PostScript Language Reference, §3.11), as it is told to the program by name
//! and to the viewer by number.

/// An error the program may catch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    DictFull,
    DictStackOverflow,
    DictStackUnderflow,
    ExecStackOverflow,
    InvalidAccess,
    InvalidExit,
    InvalidFileAccess,
    InvalidFont,
    InvalidRestore,
    Io,
    LimitCheck,
    NoCurrentPoint,
    RangeCheck,
    StackOverflow,
    StackUnderflow,
    Syntax,
    TypeCheck,
    Undefined,
    UndefinedFileName,
    UndefinedResource,
    UndefinedResult,
    UnmatchedMark,
    /// `VMerror`: the memory is used up.
    Memory,
}

impl Error {
    /// All of them, in the order of the numbers the viewer is told.
    pub const ALL: [Self; 23] = [
        Self::DictFull,
        Self::DictStackOverflow,
        Self::DictStackUnderflow,
        Self::ExecStackOverflow,
        Self::InvalidAccess,
        Self::InvalidExit,
        Self::InvalidFileAccess,
        Self::InvalidFont,
        Self::InvalidRestore,
        Self::Io,
        Self::LimitCheck,
        Self::NoCurrentPoint,
        Self::RangeCheck,
        Self::StackOverflow,
        Self::StackUnderflow,
        Self::Syntax,
        Self::TypeCheck,
        Self::Undefined,
        Self::UndefinedFileName,
        Self::UndefinedResource,
        Self::UndefinedResult,
        Self::UnmatchedMark,
        Self::Memory,
    ];

    /// The name the program knows it by.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::DictFull => "dictfull",
            Self::DictStackOverflow => "dictstackoverflow",
            Self::DictStackUnderflow => "dictstackunderflow",
            Self::ExecStackOverflow => "execstackoverflow",
            Self::InvalidAccess => "invalidaccess",
            Self::InvalidExit => "invalidexit",
            Self::InvalidFileAccess => "invalidfileaccess",
            Self::InvalidFont => "invalidfont",
            Self::InvalidRestore => "invalidrestore",
            Self::Io => "ioerror",
            Self::LimitCheck => "limitcheck",
            Self::NoCurrentPoint => "nocurrentpoint",
            Self::RangeCheck => "rangecheck",
            Self::StackOverflow => "stackoverflow",
            Self::StackUnderflow => "stackunderflow",
            Self::Syntax => "syntaxerror",
            Self::TypeCheck => "typecheck",
            Self::Undefined => "undefined",
            Self::UndefinedFileName => "undefinedfilename",
            Self::UndefinedResource => "undefinedresource",
            Self::UndefinedResult => "undefinedresult",
            Self::UnmatchedMark => "unmatchedmark",
            Self::Memory => "VMerror",
        }
    }

    /// Its number: its place in [`Error::ALL`], from 1.
    #[must_use]
    pub fn number(self) -> u32 {
        let place = Self::ALL.iter().position(|e| *e == self);
        place.and_then(|p| u32::try_from(p).ok()).map_or(0, |p| p.saturating_add(1))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::error::Error for Error {}
