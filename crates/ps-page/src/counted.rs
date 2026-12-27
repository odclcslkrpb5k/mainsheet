//! Paths that are counted while they are held. A program can keep as many as it likes, in saved graphics states and in
//! clips, so a limit for each would bound nothing: they have one together.

use std::cell::Cell;
use std::rc::Rc;

use mainsheet_raster::Path;

use crate::Full;

/// The segments all paths may have together, that share this count.
#[derive(Debug, Clone)]
pub struct Ledger {
    used: Rc<Cell<usize>>,
    most: usize,
}

impl Ledger {
    #[must_use]
    pub fn new(most: usize) -> Self {
        Self { used: Rc::default(), most }
    }

    #[must_use]
    pub fn used(&self) -> usize {
        self.used.get()
    }
}

/// A path that is on a [`Ledger`] until it is let go.
#[derive(Debug)]
pub struct Counted {
    path: Path,
    ledger: Ledger,
    /// What it is down for.
    segments: usize,
}

impl Counted {
    /// # Errors
    /// [`Full`] if all paths together would have too many segments.
    pub fn new(path: Path, ledger: &Ledger) -> Result<Self, Full> {
        let mut counted = Self { path, ledger: ledger.clone(), segments: 0 };
        counted.settle()?;
        Ok(counted)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Changes the path.
    ///
    /// # Errors
    /// As [`Counted::new`]; it is changed all the same.
    pub fn change(&mut self, with: impl FnOnce(&mut Path)) -> Result<(), Full> {
        with(&mut self.path);
        self.settle()
    }

    fn settle(&mut self) -> Result<(), Full> {
        let others = self.ledger.used().saturating_sub(self.segments);
        let before = std::mem::replace(&mut self.segments, self.path.len());
        let used = others.saturating_add(self.segments);
        self.ledger.used.set(used);
        // Letting go of something is never refused, or a program that came to the limit could not go on.
        if used > self.ledger.most && self.segments > before { Err(Full) } else { Ok(()) }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.ledger.used.set(self.ledger.used().saturating_sub(self.segments));
    }
}
