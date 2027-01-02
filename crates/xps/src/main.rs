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
//! `mainsheet-xps`: the XPS viewer (docs/plan-xps.md §4). The shared viewer with the confined program that reads and
//! draws XPS documents; it links no parser code (tools/check-structure).

use mainsheet_viewer::{Format, is_xps};

/// The helper's heap, the same on every machine: what a page may need is fixed (docs/plan-xps.md §5), and a file must show
/// the same everywhere. What is not touched costs nothing.
const HEAP_MIB: u64 = 2048;

fn main() -> std::process::ExitCode {
    mainsheet_viewer::main(Format {
        name: "XPS",
        program: "mainsheet-xps",
        is_one: is_xps,
        books: Some("mainsheet-epub"),
        runner: None,
        helper: "mainsheet-xps-render",
        heap_mib: Some(HEAP_MIB),
    })
}
