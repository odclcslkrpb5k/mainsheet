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
//! `mainsheet-ps`: the PostScript viewer (docs/plan-postscript.md §4). The shared viewer with the confined program that
//! runs a document and the PDF render helper that draws each page it makes; it links no parser code
//! (tools/check-structure).

use mainsheet_viewer::{Format, is_postscript};

fn main() -> std::process::ExitCode {
    mainsheet_viewer::main(Format {
        name: "PostScript",
        program: "mainsheet-ps",
        is_one: is_postscript,
        books: None,
        runner: Some("mainsheet-ps-run"),
        helper: "mainsheet-pdf-render",
        heap_mib: None,
    })
}
