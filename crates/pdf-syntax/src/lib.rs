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
//! PDF file structure for untrusted input (docs/plan.md §4, M1): the lexer, objects, the
//! cross-reference chain (tables, streams, hybrids, `/Prev`), repair by scanning, object
//! streams, stream filters, the page tree, and the tokens of content streams.
//!
//! Every limit in [`Limits`] is explicit: nesting depth, container sizes, object and page
//! counts, cross-reference sections, and decoded stream bytes. Nothing here recurses without a
//! depth count or loops without a bound.

use std::fmt;

mod budget;
mod content;
mod document;
mod lexer;
mod object;
mod pages;
mod parser;
mod security;
mod xref;

pub use content::{Content, ContentMeter, Operation};
pub use document::{Document, ImageCodec, ImageData};
pub use mainsheet_filters::{Decoded, Error as FilterError};
pub use object::{Dict, Name, Object, Ref, Stream, int_to_real, whole_real};
pub use pages::{Page, Rect};
pub use xref::Entry;

/// Bounds on everything a document can make the parser do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Nesting of arrays and dictionaries, chains of references, and page-tree depth.
    pub max_depth: usize,
    /// Elements in one array or dictionary.
    pub max_container_len: usize,
    /// Objects in the cross-reference table, or in one object stream.
    pub max_objects: usize,
    /// Sections in the `/Prev` chain.
    pub max_xref_sections: usize,
    /// Pages in the document.
    pub max_pages: usize,
    /// Bytes of one decoded stream.
    pub max_stream_bytes: usize,
    /// Bytes decoded for the whole document, every stream and every filter stage together,
    /// including the object-stream cache: nested compression bombs spread over many streams
    /// stop here.
    pub max_total_decoded: usize,
    /// Work allowed whatever the file's size (units: about one byte read or written).
    pub work_floor: usize,
    /// Work allowed per byte of the file, on top of the floor. Total work is therefore linear
    /// in the file's size, whatever the document asks for.
    pub work_per_byte: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 64,
            max_container_len: 1 << 20,
            max_objects: 1 << 22,
            max_xref_sections: 256,
            max_pages: 1 << 20,
            max_stream_bytes: 256 << 20,
            max_total_decoded: 1 << 30,
            work_floor: 256 << 20,
            work_per_byte: 64,
        }
    }
}

/// Why something could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input ended inside a token or object.
    UnexpectedEnd,
    /// A structural keyword (`obj`, `endobj`, `stream`, ...) where an object should be.
    Unexpected,
    /// Nesting or a reference chain deeper than [`Limits::max_depth`].
    TooDeep,
    /// More elements, objects, sections or pages than the limits allow.
    TooLarge,
    /// No `n g obj` at the offset the table gives.
    NotAnObject,
    /// The table points at a different object than the one asked for.
    WrongObject,
    /// The cross-reference data could not be read.
    BadXref,
    /// An object stream that could not be read.
    BadObjectStream,
    /// Reading an object needed that same object (a `/Length` that refers to its own stream).
    Cycle,
    /// No document catalog (`/Root`), even after repair.
    NoCatalog,
    /// The catalog has no page tree.
    NoPages,
    /// Encrypted, and the password given (none, unless one was) does not open it.
    Locked,
    /// Encrypted in a way this reader does not know: with a certificate, or by a handler of its own.
    UnknownEncryption,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnexpectedEnd => "the file ended inside an object",
            Self::Unexpected => "a structural keyword where an object should be",
            Self::TooDeep => "nesting deeper than the limit",
            Self::TooLarge => "more than the limit allows",
            Self::NotAnObject => "no object at the offset the table gives",
            Self::WrongObject => "the table points at another object",
            Self::BadXref => "unreadable cross-reference data",
            Self::BadObjectStream => "an unreadable object stream",
            Self::Cycle => "an object that needs itself to be read",
            Self::NoCatalog => "no document catalog",
            Self::NoPages => "no page tree",
            Self::Locked => "encrypted: it needs a password",
            Self::UnknownEncryption => "encrypted in a way this reader does not know",
        })
    }
}

impl std::error::Error for Error {}
