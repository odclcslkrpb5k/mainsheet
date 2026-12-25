//! The document outline (ISO 32000-2 §12.3.3): its entries in the order a reader shows them, how deep
//! each lies, what it says and where it leads.

use std::collections::BTreeSet;

use mainsheet_pdf_syntax::{Dict, Document, Object, Page};

use crate::links::{Places, Target};
use crate::strings::text;

/// Entries that are read: the longest books have some thousands.
const MAX_ENTRIES: usize = 1 << 14;

/// Levels below the first that are told apart; what lies deeper is left out.
const MAX_DEPTH: u32 = 32;

/// The characters of a title that are kept: more than a line of any window shows.
const MAX_TITLE: usize = 200;

/// One entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// 0 for those of the first level.
    pub depth: u32,
    /// As the document has it, its white space made single spaces: nothing else has been cleaned.
    pub title: String,
    /// The page it leads to, by its place in the document, and how far down that as shown, in points;
    /// `None` for a heading that leads nowhere, or not to a page.
    pub place: Option<(usize, f64)>,
}

/// The outline of `doc`, whose pages are `pages`; empty if it has none.
#[must_use]
pub fn outline(doc: &Document<'_>, pages: &[Page]) -> Vec<Entry> {
    let places = Places::new(doc, pages);
    let root = doc.catalog().ok().and_then(|c| doc.resolve(c.get(b"Outlines")?).ok());
    let first = root.as_ref().and_then(Object::as_dict).and_then(|r| r.get(b"First"));
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    // Entries whose turn is still to come, the next one last.
    let mut open: Vec<(Object, u32)> = first.map(|f| (f.clone(), 0)).into_iter().collect();
    while let Some((object, depth)) = open.pop() {
        if entries.len() >= MAX_ENTRIES {
            break;
        }
        // One that was here already leads round in a circle; one that is no object of its own cannot.
        if let Object::Ref(r) = object
            && !seen.insert(r)
        {
            continue;
        }
        let Ok(Object::Dict(item)) = doc.resolve(&object) else { continue };
        if let Some(next) = item.get(b"Next") {
            open.push((next.clone(), depth));
        }
        if let Some(first) = item.get(b"First").filter(|_| depth < MAX_DEPTH) {
            open.push((first.clone(), depth.saturating_add(1)));
        }
        entries.push(Entry { depth, title: title(doc, &item), place: place(&places, &item) });
    }
    entries
}

fn title(doc: &Document<'_>, item: &Dict) -> String {
    let written = item.get(b"Title").and_then(|t| doc.resolve(t).ok());
    let title = written.as_ref().and_then(Object::as_string).map_or_default(text);
    let words = title.split_whitespace().flat_map(|word| [" ", word]).skip(1);
    words.flat_map(str::chars).take(MAX_TITLE).collect()
}

fn place(places: &Places<'_, '_>, item: &Dict) -> Option<(usize, f64)> {
    match places.target(item)? {
        Target::Page { page, top } => Some((page, top)),
        Target::Address(_) | Target::Elsewhere => None,
    }
}
