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
//! Style sheets (docs/plan-epub.md §6; CSS 2.1, CSS Syntax 3, Selectors 3): what a book's rules are, and which an element
//! fulfils.
//!
//! Sheets are read by CSS's own rules for mistakes: what cannot be made out is left out, a declaration or a rule at a time,
//! and all readers leave out the same. A rule with a selector that is not known here is dropped whole.
//!
//! Selectors are matched **from the root down** ([`Walk`]). Each open element carries which beginnings of selectors it and
//! those around it fulfil, so nothing is ever looked for backwards, and no selector costs more than its parts.

mod fonts;
mod matching;
#[expect(clippy::unreadable_literal, reason = "a colour is read as its six digits")]
mod names;
mod property;
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any token but those wanted is wrong, whichever it is"
)]
mod reading;
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any token but those wanted is wrong, whichever it is"
)]
mod selector;
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any token but those wanted is wrong, whichever it is"
)]
mod sheet;
mod style;
mod token;
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any token but those wanted is wrong, whichever it is"
)]
mod value;

pub use fonts::FontFace;
pub use matching::{Element, Found, MAX_SELECTORS, Place, Rules, Walk};
pub use property::Said;
pub use selector::Pseudo;
pub use sheet::{Declaration, Import, Sheet, is_for_page};
pub use style::{
    Align, BackgroundSize, Base, BorderStyle, CaptionSide, Clear, Content, ContentPart, Decoration,
    Direction, Display, Family, Float, FontSize, FontWeight, LineHeight, ListStyle, PageBreak,
    Position, Quotes, Set, Spacing, Style, Styler, TextAlign, TextTransform, Turned, WhiteSpace,
    Wide,
};
pub use value::{Address, Colour, Em, Length, Paint, Px, Size, Unit, Written, colour};

use std::fmt;

pub use mainsheet_zip::Meter;

/// Why styles cannot be used. A chapter without all of its styles is not shown: the rest could show what they hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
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
            Self::Limit(what) => write!(f, "over the limit: {what}"),
            Self::WorkLimit => f.write_str("the styles take too much work"),
            Self::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}

/// Takes work off the meter.
pub(crate) fn spend(meter: &mut Meter, units: u64) -> Result<(), Error> {
    meter.spend(units).map_err(|_e| Error::WorkLimit)
}

/// Units of work for so many things at `each`.
pub(crate) fn units(count: usize, each: u64) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(each)
}

/// [`Vec::push`] that says when there is no memory.
pub(crate) fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), Error> {
    list.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
    list.push(item);
    Ok(())
}

pub(crate) fn owned(text: &str) -> Result<String, Error> {
    let mut out = String::new();
    out.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
    out.push_str(text);
    Ok(out)
}
