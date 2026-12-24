//! Two transparency groups, a soft mask and three graphics states of any kind, on a small page and
//! budget (about 4 M units, tens of milliseconds: an input that runs long is doing
//! work the budget never charged).
//!
//! The documents come from `mainsheet_pdf_interp::exercise_transparency`; the committed seeds are also
//! replayed as a test.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_pdf_interp::{Options, exercise_transparency, render_page};
use mainsheet_pdf_syntax::{Document, Limits};

fuzz_target!(|data: &[u8]| {
    let file = exercise_transparency(data);
    let doc = Document::open(&file, Limits::default()).expect("the document opens");
    let pages = doc.pages().expect("it has pages");
    let options = Options { budget: 1 << 22, budget_per_pixel: 0, ..Options::default() };
    render_page(&doc, &pages[0], &options).expect("the page is drawn");
});
