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
//! EPUB books as they are written (docs/plan-epub.md §5; EPUB 3.3): which files a book is made of, and in what order they
//! are read.
//!
//! [`Book::open`] fails for the whole book: its container, its package or its order cannot be made out, or say two
//! things. What a single chapter is like is not looked at there; one that is missing is told by [`Book::chapters`].
//! [`Tree::read`] reads one.

mod contents;
mod entities;
mod names;
mod package;
mod scramble;
mod tree;

pub use contents::Heading;
pub use mainsheet_zip::{Error as ZipError, Meter};
pub use names::resolve;
pub use package::{Book, Chapter, Contents, Kind, PartId};
pub use tree::{Cut, Language, MAX_CHAPTER, Node, NodeId, Tree};

use std::fmt;

/// The most bytes of one part. The largest seen, a picture, has 22 MB.
pub const MAX_PART: usize = 128 << 20;

/// Why a book is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A zip file perhaps, but none with a book in it.
    NotEpub,
    /// It is locked: parts of it are encrypted, and not only fonts scrambled.
    Locked,
    /// The zip file, or an entry of it.
    Zip(mainsheet_zip::Error),
    /// The XML of a part.
    Xml(paranoid_xml::Error),
    /// Against the rule named: it says two things, or not what it must.
    Refused(&'static str),
    /// A part that must be there is not.
    Missing(&'static str),
    /// More of something than the limits allow.
    Limit(&'static str),
    /// More work than the caller allows.
    WorkLimit,
    /// Memory could not be reserved.
    OutOfMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEpub => f.write_str("not an EPUB book"),
            Self::Locked => f.write_str("the book is locked"),
            Self::Zip(e) => e.fmt(f),
            Self::Xml(e) => e.fmt(f),
            Self::Refused(rule) => write!(f, "refused: {rule}"),
            Self::Missing(what) => write!(f, "missing: {what}"),
            Self::Limit(what) => write!(f, "over the limit: {what}"),
            Self::WorkLimit => f.write_str("the book takes too much work"),
            Self::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}

impl From<mainsheet_zip::Error> for Error {
    fn from(e: mainsheet_zip::Error) -> Self {
        match e {
            mainsheet_zip::Error::WorkLimit => Self::WorkLimit,
            mainsheet_zip::Error::OutOfMemory => Self::OutOfMemory,
            mainsheet_zip::Error::NotAZip
            | mainsheet_zip::Error::Refused(_)
            | mainsheet_zip::Error::Damaged(_)
            | mainsheet_zip::Error::Limit(_) => Self::Zip(e),
        }
    }
}

impl From<paranoid_xml::Error> for Error {
    fn from(e: paranoid_xml::Error) -> Self {
        match e {
            paranoid_xml::Error::WorkLimit => Self::WorkLimit,
            paranoid_xml::Error::OutOfMemory => Self::OutOfMemory,
            paranoid_xml::Error::Syntax { .. }
            | paranoid_xml::Error::Unfinished
            | paranoid_xml::Error::UnknownEntity { .. }
            | paranoid_xml::Error::Unsupported(_)
            | paranoid_xml::Error::Limit { .. } => Self::Xml(e),
        }
    }
}

/// [`Vec::push`] that says when there is no memory.
pub(crate) fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), Error> {
    list.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
    list.push(item);
    Ok(())
}

/// [`String::push`], likewise.
pub(crate) fn add(text: &mut String, c: char) -> Result<(), Error> {
    text.try_reserve(c.len_utf8()).map_err(|_e| Error::OutOfMemory)?;
    text.push(c);
    Ok(())
}

pub(crate) fn owned(text: &str) -> Result<String, Error> {
    let mut out = String::new();
    out.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
    out.push_str(text);
    Ok(out)
}

/// Units of work for so many things at `each`.
pub(crate) fn units(count: usize, each: u64) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(each)
}

/// Whether the document type that begins at a byte of a text brings rules of its own, in `[` and `]`. (The reader found it
/// to be right.)
pub(crate) fn has_own_rules(text: &str, at: usize) -> bool {
    let mut quote = None;
    for c in text.get(at..).unwrap_or_default().chars() {
        match (quote, c) {
            (None, '[') => return true,
            (None, '>') => return false,
            (None, '"' | '\'') => quote = Some(c),
            (Some(end), c) if c == end => quote = None,
            _ => {}
        }
    }
    false
}
