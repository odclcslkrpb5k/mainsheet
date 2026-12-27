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
//! Character maps of composite fonts: how a string's bytes split into codes, and which glyph of a font's character
//! collection each code selects. The predefined ones of Chinese, Japanese and Korean text lie packed in the program.
//!
//! PDF reads a document's own from a stream ([`CMap::parse`]); PostScript runs a program that says what is in it
//! ([`CMap::build`]).

mod map;
mod predefined;

pub use map::{CMap, MAX_CODE_LEN, Space, ToUnicode, number};
pub use predefined::{Characters, Width, ordering};
