//! Pages that are counted one chapter after another, in a document that has none of its own (docs/plan-epub.md §4): the helper lays a
//! chapter out and says how many pages came of it. The viewer keeps the numbers, and tells them to a helper that takes over.

use mainsheet_ipc::{KNOWN, LOST, Reply, Request};

use crate::clock::{self, Instant};

/// The most pages of a document that are counted: what lies beyond is not shown.
const MAX_PAGES: u32 = 100_000;

/// What is said of one that has more.
const TOO_MANY: &str = "the document has more pages than this viewer shows";

#[derive(Debug)]
pub(crate) struct Counting {
    /// The pages of each chapter; [`LOST`] for one that ended a helper, which counts as one.
    chapters: Vec<u32>,
    pages: u32,
    /// When the answer about the next chapter has to be there, if it was asked about.
    due: Option<Instant>,
    is_done: bool,
    /// The next chapter was asked about before, and there was too little memory.
    is_retried: bool,
    trouble: Option<String>,
}

impl Counting {
    /// Of a document whose first chapter has so many pages.
    pub(crate) fn new(pages: u32) -> Self {
        Self {
            chapters: vec![pages],
            pages,
            due: None,
            is_done: false,
            is_retried: false,
            trouble: None,
        }
    }

    /// Of one whose first chapter is counted; `is_last` if there is no other.
    pub(crate) fn begun(pages: u32, is_last: bool) -> Self {
        Self { is_done: is_last, ..Self::new(pages) }
    }

    pub(crate) fn pages(&self) -> u32 {
        self.pages
    }

    /// The pages of the first chapter.
    pub(crate) fn first(&self) -> u32 {
        self.chapters.first().copied().unwrap_or(0)
    }

    pub(crate) fn is_growing(&self) -> bool {
        !self.is_done
    }

    pub(crate) fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// When the answer that is awaited has to be there.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.due
    }

    /// How long that is from now, in milliseconds as `poll` takes them; below zero if none is awaited.
    pub(crate) fn patience(&self) -> i32 {
        self.due.map_or(-1, |due| clock::remaining_ms(due).unwrap_or(0))
    }

    /// The number of the chapter to be counted next.
    pub(crate) fn next(&self) -> u32 {
        u32::try_from(self.chapters.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn asked(&mut self, due: Instant) {
        self.due = Some(due);
    }

    /// Nothing is awaited any more.
    pub(crate) fn forget(&mut self) {
        self.due = None;
    }

    /// Takes an answer; `false` if it is none to what was asked.
    pub(crate) fn take(&mut self, reply: Reply) -> bool {
        let Reply::Counted { chapter, pages, is_last } = reply else { return false };
        if self.due.take().is_none() || chapter != self.next() {
            return false;
        }
        self.add(pages, pages);
        self.is_done |= is_last;
        true
    }

    /// The chapter is to be asked about once more, of a fresh helper: `false` if that was done before.
    pub(crate) fn retry(&mut self) -> bool {
        self.due = None;
        !std::mem::replace(&mut self.is_retried, true)
    }

    fn add(&mut self, said: u32, pages: u32) {
        self.is_retried = false;
        self.chapters.push(said);
        self.pages = self.pages.saturating_add(pages);
        if self.pages >= MAX_PAGES {
            self.pages = MAX_PAGES;
            self.stop(Some(TOO_MANY.to_owned()));
        }
    }

    /// The chapter that was asked about ended the helper: it has one page, whose number this is.
    pub(crate) fn lose(&mut self) -> u32 {
        self.due = None;
        let page = self.pages;
        self.add(LOST, 1);
        page
    }

    pub(crate) fn stop(&mut self, trouble: Option<String>) {
        self.due = None;
        self.is_done = true;
        self.trouble = trouble;
    }

    /// What a helper that takes over is to know, and the number of the last chapter that each tells of. (The first it has counted
    /// itself.)
    pub(crate) fn known(&self) -> Vec<(Request, u32)> {
        let rest = self.chapters.get(1..).unwrap_or_default();
        let firsts = (1u32..).step_by(KNOWN);
        let tell = |(chapters, first): (&[u32], u32)| {
            let mut pages = [0; KNOWN];
            for (slot, said) in pages.iter_mut().zip(chapters) {
                *slot = *said;
            }
            let count = u32::try_from(chapters.len()).unwrap_or(0);
            let last = first.saturating_add(count).saturating_sub(1);
            (Request::Known { first, pages }, last)
        };
        rest.chunks(KNOWN).zip(firsts).map(tell).collect()
    }

    /// Takes the answer to what was told last: whether there are chapters behind that.
    pub(crate) fn told(&mut self, is_last: bool) {
        self.is_done |= is_last;
    }
}
