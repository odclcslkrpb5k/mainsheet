//! What the helper remembers of the page whose text was asked about last: a selection grows with every move
//! of the pointer, and a search asks page after page.

use std::ops::Range;

use mainsheet_ipc::{MAX_BOXES, MAX_FOUND, MAX_NEEDLE, MAX_SELECTED, Piece, Reply, Spot, Unit};

use crate::page::{Bounds, PageText, Unit as Of};

#[derive(Debug, Default)]
pub struct Reading {
    page: Option<u32>,
    pub text: PageText,
    /// What is to be found, as far as it has come.
    needle: Vec<u8>,
    /// Where it was found on the page.
    pub found: Vec<Range<usize>>,
    /// The part asked about last: where it is, and what it says.
    boxes: Vec<Bounds>,
    selected: String,
}

/// A place in points.
#[must_use]
pub fn points(spot: Spot) -> (f64, f64) {
    (f64::from(spot.x_milli) / 1000.0, f64::from(spot.y_milli) / 1000.0)
}

#[must_use]
pub fn unit_of(unit: Unit) -> Of {
    match unit {
        Unit::Letters => Of::Letters,
        Unit::Words => Of::Words,
        Unit::Lines => Of::Lines,
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A length in points as thousandths, saturating.
#[must_use]
pub fn milli(points: f64) -> u32 {
    let scaled = (points * 1000.0).round();
    if scaled >= f64::from(u32::MAX) {
        u32::MAX
    } else if scaled > 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above to be positive and below u32::MAX"
        )]
        let v = scaled as u32;
        v
    } else {
        0
    }
}

impl Reading {
    /// Whether the text it has is that of `page`.
    #[must_use]
    pub fn is_of(&self, page: u32) -> bool {
        self.page == Some(page)
    }

    /// Has the text of `page` ready, which `read` reads.
    pub fn turn_to(&mut self, page: u32, read: impl FnOnce() -> PageText) {
        if self.page != Some(page) {
            let needle = std::mem::take(&mut self.needle);
            *self = Self { page: Some(page), text: read(), needle, ..Self::default() };
        }
    }

    /// Adds to what is to be found.
    pub fn needle(&mut self, piece: &[u8]) {
        let room = MAX_NEEDLE.saturating_sub(self.needle.len());
        self.needle.extend(piece.iter().take(room));
    }

    /// Finds what the pieces said, and forgets them.
    pub fn find(&mut self, page: u32) -> Reply {
        let needle = std::mem::take(&mut self.needle);
        self.found = self.text.find(&String::from_utf8_lossy(&needle));
        self.found.truncate(MAX_FOUND);
        Reply::Found { page, count: count(self.found.len()) }
    }

    /// Makes `part` of the text the one that is asked about.
    pub fn show(&mut self, page: u32, part: Range<usize>) -> Reply {
        self.boxes = self.text.bounds(part.clone());
        self.boxes.truncate(MAX_BOXES);
        let whole = self.text.text(part);
        let most = whole.floor_char_boundary(MAX_SELECTED);
        whole.get(..most).unwrap_or_default().clone_into(&mut self.selected);
        Reply::Part { page, boxes: count(self.boxes.len()), len: count(self.selected.len()) }
    }

    /// A piece of what that part says, from byte `from` on.
    #[must_use]
    pub fn said(&self, from: u32) -> Option<Piece> {
        Piece::first(self.selected.as_bytes().get(usize::try_from(from).ok()?..)?)
    }

    /// Box `index` of that part.
    #[must_use]
    pub fn shown(&self, index: u32) -> Option<Reply> {
        let [x0, y0, x1, y1] = *self.boxes.get(usize::try_from(index).ok()?)?;
        let spot = |x, y| Spot { x_milli: milli(x), y_milli: milli(y) };
        Some(Reply::Box { index, from: spot(x0, y0), to: spot(x1, y1) })
    }
}
