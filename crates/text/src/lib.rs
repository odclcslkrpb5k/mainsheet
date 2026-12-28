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
//! The text of a page, whatever format it is in: letters and their places become words and lines ([`Reader`]), of which a part
//! is selected and words are found ([`PageText`]); and what a helper remembers to answer its viewer about them ([`Reading`]).

mod asked;
mod letters;
mod page;

pub use asked::{Reading, milli, points, unit_of};
pub use letters::{Letter, Reader, apart, is_ideograph};
pub use page::{Bounds, PageText, Unit};
