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
//! XPS documents as they are written (docs/plan-xps.md §5; ECMA-388): the package and its parts, the markup of
//! a page as a tree, and the values in it.
//!
//! The picture *is* the document, so nothing is guessed: what says a thing twice, or is not as the
//! standard's schema has it, is an error. [`Package::open`] fails for the whole file, [`Package::page`] for one
//! page. Markup compatibility (`AlternateContent` and its kind) is applied while the markup is read, so nothing
//! behind it sees any.

mod markup;
mod names;
mod navigate;
mod package;
mod schema;
pub mod values;

pub use mainsheet_zip::{Error as ZipError, Meter};
pub use markup::{NodeId, Tree, Value};
pub use names::resolve;
pub use navigate::{Bookmark, Places, Target};
pub use package::{Kind, Package, Page, PartId, is_book};
pub use schema::{Attribute, Element};

use std::borrow::Cow;
use std::fmt;

/// The most bytes of one part. The largest seen has 5.5 MB.
pub const MAX_PART: usize = 128 << 20;

/// The two forms of XPS, which differ in the names of things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// Microsoft's, of 2006: `.xps`.
    Microsoft,
    /// ECMA-388's, of 2009: `.oxps`.
    Open,
}

impl Dialect {
    /// The namespace of all its elements, and what its relationships' names begin with.
    pub(crate) fn namespace(self) -> &'static str {
        match self {
            Self::Microsoft => "http://schemas.microsoft.com/xps/2005/06",
            Self::Open => "http://schemas.openxps.org/oxps/v1.0",
        }
    }
}

/// Why a document, or a page of it, is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A zip file perhaps, but none with an XPS document in it.
    NotXps,
    /// The zip file, or an entry of it.
    Zip(mainsheet_zip::Error),
    /// The XML of a part.
    Xml(paranoid_xml::Error),
    /// Against the rule named: it says two things, or something the standard does not know.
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
            Self::NotXps => f.write_str("not an XPS document"),
            Self::Zip(e) => e.fmt(f),
            Self::Xml(e) => e.fmt(f),
            Self::Refused(rule) => write!(f, "refused: {rule}"),
            Self::Missing(what) => write!(f, "missing: {what}"),
            Self::Limit(what) => write!(f, "over the limit: {what}"),
            Self::WorkLimit => f.write_str("the document takes too much work"),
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

/// Units of work for so many things at `each`.
pub(crate) fn units(count: usize, each: u64) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(each)
}

/// The text of a part of markup, which is in UTF-8 or UTF-16 (ECMA-388 §9.3.1).
pub(crate) fn text(data: &[u8]) -> Result<Cow<'_, str>, Error> {
    let text = paranoid_xml::text(data)?;
    if let Some(problem) = text.problem {
        return Err(problem.into());
    }
    // The XML reader takes one more encoding, which it has to convert as it does UTF-16.
    let is_utf16 = matches!(data, [0xFE, 0xFF, ..] | [0xFF, 0xFE, ..] | [0, ..] | [_, 0, ..]);
    if matches!(text.text, Cow::Owned(_)) && !is_utf16 {
        return Err(Error::Refused("markup that is neither UTF-8 nor UTF-16"));
    }
    Ok(text.text)
}
