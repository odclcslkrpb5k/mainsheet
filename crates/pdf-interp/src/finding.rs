//! The text of a page of a PDF, for selecting and searching.

use mainsheet_pdf_syntax::{Document, Page};
use mainsheet_text::PageText;

use crate::layers::Switched;

/// Reads `page`, at the cost of no more than a page drawn at the default resolution.
#[must_use]
pub fn page_text(doc: &Document<'_>, page: &Page) -> PageText {
    page_text_switched(doc, page, &Switched::default())
}

/// The same, with the layers that were `switched` as they are now.
#[must_use]
pub fn page_text_switched(doc: &Document<'_>, page: &Page, switched: &Switched) -> PageText {
    PageText::new(crate::interp::read_page(doc, page, switched))
}
