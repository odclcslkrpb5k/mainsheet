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
//! The PostScript language (docs/plan-postscript.md §3, §5): a program is run by one loop over a stack of its own,
//! which can stop at any operator and go on later. Every step is counted before it is taken.

pub mod decode;
pub mod error;
mod faces;
mod files;
mod fonts;
mod graphics;
mod held;
pub mod lexer;
mod machine;
pub mod memory;
pub mod number;
pub mod object;
mod ops;
mod outlines;
mod standard;

pub use graphics::Finished;
pub use machine::{DOCUMENT_WORK, End, Machine, Progress, Setup};
pub use ops::names;
