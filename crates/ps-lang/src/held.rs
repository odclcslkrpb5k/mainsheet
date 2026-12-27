//! What is held beside the program's memory while something is under way: the text that is being shown, samples that came
//! too early, a procedure that is being read. Thousands of those can be in one another, so a limit for each would bound
//! nothing: they have one together.

use std::cell::Cell;
use std::rc::Rc;

use crate::error::Error;

/// Bytes of all of them: a text as long as a string can be, with a place for every character, and some more.
const MOST: usize = 64 << 20;

/// The count that all share.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shelf(Rc<Cell<usize>>);

/// A share of it, given back when it goes.
#[derive(Debug, Default)]
pub(crate) struct Held {
    shelf: Shelf,
    bytes: usize,
}

impl Shelf {
    /// A share of nothing yet.
    pub(crate) fn share(&self) -> Held {
        Held { shelf: self.clone(), bytes: 0 }
    }
}

impl Held {
    /// The share is `bytes` now.
    pub(crate) fn set(&mut self, bytes: usize) -> Result<(), Error> {
        let others = self.shelf.0.get().saturating_sub(self.bytes);
        let grows = bytes > self.bytes;
        self.bytes = bytes;
        self.shelf.0.set(others.saturating_add(bytes));
        if grows && self.shelf.0.get() > MOST { Err(Error::LimitCheck) } else { Ok(()) }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.shelf.0.set(self.shelf.0.get().saturating_sub(self.bytes));
    }
}
