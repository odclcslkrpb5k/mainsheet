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
//! `mainsheet-epub`: the EPUB viewer (docs/plan-epub.md §4). The shared viewer with the confined program that lays out and
//! paints books; it links no parser code (tools/check-structure).

use mainsheet_viewer::{Format, is_epub};

/// The helper's heap, the same on every machine: what a page may need is fixed (docs/plan-epub.md §5), and a file must show
/// the same everywhere. What is not touched costs nothing.
const HEAP_MIB: u64 = 2048;

fn main() -> std::process::ExitCode {
    mainsheet_viewer::main(Format {
        name: "EPUB",
        program: "mainsheet-epub",
        is_one: is_epub,
        books: None,
        runner: None,
        helper: "mainsheet-epub-render",
        heap_mib: Some(HEAP_MIB),
    })
}
