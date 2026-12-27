//! Searching the document: what is to be found comes from a window of its own (`mainsheet-ask --find`),
//! which is told how it goes. Pages are searched one at a time, from the one that shows, so that the viewer
//! goes on answering in between.

use std::os::fd::RawFd;
use std::path::Path;

use crate::companion::Companion;
use crate::document::{Bounds, Document};

/// Places on a page that are marked: more would leave nothing unmarked.
const MAX_MARKED: u32 = 1000;

/// Pages searched between two words about how far it is.
const WORD_EVERY: u32 = 100;

/// A search under way: the page to look at next, how many are left, and which way it goes.
#[derive(Debug, Clone, Copy)]
struct Scan {
    page: u32,
    /// No more than there are pages, but how many that is may not be known yet.
    left: u32,
    back: bool,
}

#[derive(Debug)]
pub(crate) struct Finder {
    window: Companion,
    wanted: String,
    /// The page where something was found last, the places on it, and the one that was gone to.
    page: u32,
    places: Vec<Vec<Bounds>>,
    current: usize,
    scan: Option<Scan>,
}

/// What a step of the search came to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    /// Nothing to be shown.
    Nothing,
    /// What is marked has changed.
    Marks,
    /// Go to this place.
    Go(u32, Bounds),
}

impl Finder {
    /// # Errors
    /// Why there is no window.
    pub(crate) fn open(program: &Path, name: &str) -> Result<Self, String> {
        let window = Companion::open(program, "--find", name)?;
        let (wanted, places) = (String::new(), Vec::new());
        Ok(Self { window, wanted, page: 0, places, current: 0, scan: None })
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.window.fd()
    }

    /// Whether pages wait to be searched.
    pub(crate) fn is_searching(&self) -> bool {
        self.scan.is_some()
    }

    /// Reads what the window has said, once there is something to read, with page `showing` on the screen;
    /// `None` when it is closed.
    pub(crate) fn hear(&mut self, showing: u32, pages: u32) -> Option<Step> {
        let mut step = Step::Nothing;
        for line in self.window.hear()? {
            step = match line.split_once(' ').unwrap_or((&line, "")) {
                ("find", wanted) => {
                    wanted.clone_into(&mut self.wanted);
                    self.places.clear();
                    self.scan = Some(Scan { page: showing, left: u32::MAX, back: false });
                    Step::Marks
                }
                ("next", _) => self.next(false, showing, pages),
                ("previous", _) => self.next(true, showing, pages),
                _ => return None,
            };
        }
        Some(step)
    }

    /// Goes on to the next place, or `back` to the one before.
    pub(crate) fn next(&mut self, back: bool, showing: u32, pages: u32) -> Step {
        if self.wanted.is_empty() || self.scan.is_some() {
            return Step::Nothing;
        }
        // From the page that shows, if the reader has gone elsewhere.
        let on_page = !self.places.is_empty() && self.page == showing;
        let next = if back { self.current.checked_sub(1) } else { self.current.checked_add(1) };
        if let Some(next) = next.filter(|n| on_page && *n < self.places.len()) {
            return self.go(next);
        }
        let page = if on_page { beside(showing, back, pages) } else { showing };
        self.scan = Some(Scan { page, left: u32::MAX, back });
        Step::Nothing
    }

    fn go(&mut self, to: usize) -> Step {
        self.current = to;
        let (at, all) = (to.saturating_add(1), self.places.len());
        self.window.tell(format!("{at} of {all} on page {}\n", self.page.saturating_add(1)));
        let first = self.places.get(to).and_then(|boxes| boxes.first()).copied();
        first.map_or(Step::Marks, |place| Step::Go(self.page, place))
    }

    /// Searches one more page, if one waits.
    pub(crate) fn step(&mut self, doc: &mut Document) -> Step {
        // Around the ends of the document only once it has an end.
        if doc.is_growing() {
            return Step::Nothing;
        }
        let Some(Scan { page, left, back }) = self.scan.take() else { return Step::Nothing };
        let left = left.min(doc.pages());
        if left == 0 {
            self.places.clear();
            self.window.tell("not found\n".to_owned());
            return Step::Marks;
        }
        let count = doc.find(page, &self.wanted).min(MAX_MARKED);
        if count == 0 {
            if left.is_multiple_of(WORD_EVERY) {
                self.window.tell(format!("page {} …\n", page.saturating_add(1)));
            }
            let page = beside(page, back, doc.pages());
            self.scan = Some(Scan { page, left: left.saturating_sub(1), back });
            return Step::Nothing;
        }
        self.page = page;
        self.places = (0..count).map(|index| doc.found(page, index)).collect();
        self.go(if back { self.places.len().saturating_sub(1) } else { 0 })
    }

    /// Forgets where it was found: what the pages say has changed.
    pub(crate) fn forget(&mut self) {
        self.places.clear();
    }

    /// The places to mark on `page`: the current one's boxes, and the others'.
    pub(crate) fn marks(&self, page: u32) -> (Vec<Bounds>, Vec<Bounds>) {
        if page != self.page {
            return (Vec::new(), Vec::new());
        }
        let current = self.places.get(self.current).cloned().unwrap_or_default();
        let others = self.places.iter().enumerate().filter(|(i, _)| *i != self.current);
        (current, others.flat_map(|(_, boxes)| boxes).copied().collect())
    }
}

/// The page after `page`, or `back` the one before, around the ends of the document.
fn beside(page: u32, back: bool, pages: u32) -> u32 {
    let last = pages.saturating_sub(1);
    if back {
        page.checked_sub(1).unwrap_or(last)
    } else if page >= last {
        0
    } else {
        page.saturating_add(1)
    }
}
