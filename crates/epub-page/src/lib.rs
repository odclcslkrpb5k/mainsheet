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
//! [`Styled`] says what each element looks like, and [`Boxes`] what stands below what and what stands in lines. (Lines and
//! pages come next.)

mod boxes;
mod counting;
mod drawing;
mod ends;
mod flow;
mod fonts;
mod formula;
mod hints;
mod inline;
mod pages;
mod paint;
mod paragraph;
mod places;
mod reader;
mod saying;
mod sheets;
mod shelf;
mod styled;
mod walk;

use std::fmt;

pub use mainsheet_epub_syntax::{Error as SyntaxError, ZipError};

pub use boxes::{Block, BoxId, Boxes, Cell, Group, Inside, Item, Picture, Row, Table};
pub use ends::line_ends;
pub use flow::{
    Area, Down, Flow, Fragment, FragmentId, Head, Line, Mark, PictureSize, Placed, Room, Shift,
    Span, Stretch,
};
pub use fonts::{FontFiles, FontId, Fonts, FontsId, Heights, KeptFonts, Used};
pub use pages::{Cuts, Page};
pub use paint::{Outlines, Painter, Pictures};
pub use reader::{Features, Heading, Reader, Rendered, Target, Trouble, Viewport};
pub use saying::Said;
pub use styled::{Looks, StyleId, Styled};
pub use walk::Look;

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

/// Charges work before it is done.
pub(crate) fn spend(meter: &mut mainsheet_css::Meter, units: u64) -> Result<(), Error> {
    meter.spend(units).map_err(|_e| Error::Styles(mainsheet_css::Error::WorkLimit))
}

/// [`Vec::push`] that says when there is no memory.
pub(crate) fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), Error> {
    list.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
    list.push(item);
    Ok(())
}
