//! The document's meter (docs/plan.md §5): every path that does work for a document draws on it,
//! so no document can make the parser do work or hold memory out of proportion to its size.
//!
//! - **Work:** every byte the lexer reads, every byte a filter stage reads or writes, every
//!   cross-reference entry and every page-tree node. The allowance is
//!   `work_floor + work_per_byte × file size`.
//! - **Decoded:** bytes of decoded stream data, including copies of unfiltered data and what the
//!   object-stream cache keeps ([`crate::Limits::max_total_decoded`]).
//!
//! A path that finds the meter empty stops with [`crate::Error::TooLarge`] (or a decode problem),
//! and the document goes on with what was read so far.

use std::cell::Cell;

/// What the document may still spend.
#[derive(Debug)]
pub(crate) struct Meter {
    work: Cell<usize>,
    decoded: Cell<usize>,
    /// Work the filters metered themselves, ever: only counted, for whoever else must pay it.
    filtered: Cell<u64>,
}

impl Meter {
    pub(crate) fn new(work: usize, decoded: usize) -> Self {
        Self { work: Cell::new(work), decoded: Cell::new(decoded), filtered: Cell::new(0) }
    }

    /// Draws `units` of work: `false` if the allowance cannot cover them, which also empties it
    /// (a path that overspent once stops for good).
    pub(crate) fn work(&self, units: usize) -> bool {
        if let Some(left) = self.work.get().checked_sub(units) {
            self.work.set(left);
            true
        } else {
            self.work.set(0);
            false
        }
    }

    /// Counts `units` a filter metered, besides what they draw from the allowance.
    pub(crate) fn count_filtered(&self, units: u64) {
        self.filtered.set(self.filtered.get().saturating_add(units));
    }

    pub(crate) fn filtered(&self) -> u64 {
        self.filtered.get()
    }

    /// Sets both allowances afresh.
    pub(crate) fn renew(&self, work: usize, decoded: usize) {
        self.work.set(work);
        self.decoded.set(decoded);
    }

    /// Work still allowed.
    pub(crate) fn work_remaining(&self) -> usize {
        self.work.get()
    }

    /// Decoded bytes still allowed.
    pub(crate) fn decoded_remaining(&self) -> usize {
        self.decoded.get()
    }

    /// Draws `bytes` of decoded data; the remainder never goes below zero.
    pub(crate) fn spend_decoded(&self, bytes: usize) {
        self.decoded.set(self.decoded.get().saturating_sub(bytes));
    }
}
