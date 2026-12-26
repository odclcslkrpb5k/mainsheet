//! The places that were left by a leap, to go back to: by a link, the outline, a search, or to the document's
//! first or last page. Turning and scrolling pages leaves nothing behind.

use std::collections::VecDeque;

use crate::view::Place;

/// Places kept: more than anybody goes back through one by one.
const MOST: usize = 100;

/// How a leap was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leap {
    /// By itself: a link, a key.
    Single,
    /// One of a row, as an outline or a search is gone through: they count as one, from where the first began,
    /// for as long as nothing else is done between them.
    OneOfARow,
}

/// What was left, behind and ahead.
#[derive(Debug, Clone, Default)]
pub struct Trail {
    behind: VecDeque<Place>,
    ahead: Vec<Place>,
    /// Where the last leap of a row led.
    row: Option<Place>,
}

impl Trail {
    /// A leap was made from one place to another.
    pub fn leapt(&mut self, from: Place, to: Place, leap: Leap) {
        if from == to {
            return;
        }
        let goes_on = leap == Leap::OneOfARow && self.row == Some(from);
        if !goes_on {
            self.behind.push_back(from);
            if self.behind.len() > MOST {
                self.behind.pop_front();
            }
        }
        self.ahead.clear();
        self.row = (leap == Leap::OneOfARow).then_some(to);
    }

    /// Where the last leap was made from; `now` is then ahead.
    pub fn back(&mut self, now: Place) -> Option<Place> {
        let place = self.behind.pop_back()?;
        self.ahead.push(now);
        self.row = None;
        Some(place)
    }

    /// Where [`Trail::back`] was last gone from; `now` is then behind.
    pub fn forward(&mut self, now: Place) -> Option<Place> {
        let place = self.ahead.pop()?;
        self.behind.push_back(now);
        self.row = None;
        Some(place)
    }
}
