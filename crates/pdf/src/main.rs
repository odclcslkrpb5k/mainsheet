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
//! `mainsheet-pdf`: the PDF viewer (docs/plan.md §4). The shared viewer with the PDF render
//! helper; it links no parser code (tools/check-structure).

use mainsheet_viewer::{Format, is_pdf};

fn main() -> std::process::ExitCode {
    mainsheet_viewer::main(Format {
        name: "PDF",
        program: "mainsheet-pdf",
        is_one: is_pdf,
        books: None,
        runner: None,
        helper: "mainsheet-pdf-render",
        heap_mib: None,
    })
}
