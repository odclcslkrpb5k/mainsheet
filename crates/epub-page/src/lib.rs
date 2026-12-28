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
//! The pages of a book (docs/plan-epub.md §6): a chapter and its style sheets go in.
//!
//! [`Styled`] says what each element looks like. (Boxes, lines and pages come next.)

mod hints;
mod sheets;
mod styled;

use std::fmt;

pub use styled::{Looks, Styled};

/// Why a chapter cannot be laid out. A placeholder stands in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A style sheet cannot be had to its end: the rest of the styles could show what it hides.
    Styles(mainsheet_css::Error),
    /// A style sheet that the book has cannot be read.
    Part(mainsheet_epub_syntax::Error),
    /// More of something than the limits allow.
    Limit(&'static str),
    OutOfMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Styles(error) => write!(f, "styles: {error}"),
            Self::Part(error) => write!(f, "a style sheet: {error}"),
            Self::Limit(what) => write!(f, "over the limit: {what}"),
            Self::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}

impl From<mainsheet_css::Error> for Error {
    fn from(error: mainsheet_css::Error) -> Self {
        Self::Styles(error)
    }
}

/// [`Vec::push`] that says when there is no memory.
pub(crate) fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), Error> {
    list.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
    list.push(item);
    Ok(())
}
