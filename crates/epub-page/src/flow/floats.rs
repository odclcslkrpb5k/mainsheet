//! What floats, and the room beside it (CSS 2.1 §9.5.1).

use super::{Down, add, less};
use crate::{Error, push, spend};
use mainsheet_css::{Clear, Meter, Px};

/// Units of work to look at one float.
const FLOAT_WORK: u64 = 4;
/// How many are told apart in one fragment. Each question looks at all of them.
const MAX_FLOATS: usize = 20_000;

#[derive(Debug, Clone, Copy)]
struct One {
    is_left: bool,
    /// The side that looks to the middle.
    edge: Px,
    top: Down,
    bottom: Down,
}

#[derive(Debug, Default)]
pub(super) struct Floats {
    all: Vec<One>,
}

impl Floats {
    /// Pays for a look at all of them.
    fn look(&self, meter: &mut Meter) -> Result<(), Error> {
        let count = u64::try_from(self.all.len()).unwrap_or(u64::MAX);
        spend(meter, count.saturating_mul(FLOAT_WORK))
    }

    /// Where the last of them ends.
    pub(super) fn bottom(&self, meter: &mut Meter) -> Result<Down, Error> {
        self.look(meter)?;
        Ok(self.all.iter().map(|one| one.bottom).max().unwrap_or(0))
    }

    /// Where those end that a box wants to be below of. `None` if there are none.
    pub(super) fn clear(&self, clear: Clear, meter: &mut Meter) -> Result<Option<Down>, Error> {
        if clear == Clear::None {
            return Ok(None);
        }
        self.look(meter)?;
        let is_meant = |one: &&One| match clear {
            Clear::None => false,
            Clear::Left => one.is_left,
            Clear::Right => !one.is_left,
            Clear::Both => true,
        };
        Ok(self.all.iter().filter(is_meant).map(|one| one.bottom).max())
    }

    /// What is free between floats at a height, of a room: from where to where. It may be less than nothing.
    pub(super) fn band(
        &self,
        (top, height): (Down, Down),
        (x, width): (Px, Px),
        meter: &mut Meter,
    ) -> Result<(Px, Px), Error> {
        self.look(meter)?;
        let (mut left, mut right) = (x, add(x, width));
        let bottom = top.saturating_add(height.max(1));
        for one in self.all.iter().filter(|one| one.top < bottom && one.bottom > top) {
            if one.is_left {
                left = left.max(one.edge);
            } else {
                right = right.min(one.edge);
            }
        }
        Ok((left, right))
    }

    /// The next place below `y` at which a float ends.
    pub(super) fn next(&self, y: Down, meter: &mut Meter) -> Result<Option<Down>, Error> {
        self.look(meter)?;
        Ok(self.all.iter().map(|one| one.bottom).filter(|bottom| *bottom > y).min())
    }

    /// Puts a float at the highest place where there is room for it: no higher than `y`, nor than any other before it. Where its left
    /// top corner is.
    pub(super) fn place(
        &mut self,
        is_left: bool,
        (width, height): (Px, Down),
        room: (Px, Px),
        y: Down,
        meter: &mut Meter,
    ) -> Result<(Px, Down), Error> {
        if self.all.len() >= MAX_FLOATS {
            // All there are become one that is as wide as any room: what comes next stands below them, and nothing is lost.
            let bottom = self.bottom(meter)?;
            let top = self.all.iter().map(|one| one.top).min().unwrap_or(bottom);
            self.all = vec![One { is_left: true, edge: Px::MOST, top, bottom }];
        }
        self.look(meter)?;
        let mut y = self.all.iter().map(|one| one.top).max().map_or(y, |top| top.max(y));
        let whole = (room.0, add(room.0, room.1));
        let (left, right) = loop {
            let band = self.band((y, 0), room, meter)?;
            if width <= less(band.1, band.0) || (band.0 <= whole.0 && band.1 >= whole.1) {
                break band;
            }
            // (Where the last one ends there is all the room.)
            let Some(next) = self.next(y, meter)? else { break band };
            y = next;
        };
        let x = if is_left { left } else { less(right, width) };
        let edge = if is_left { add(x, width) } else { x };
        let bottom = y.saturating_add(height.max(0));
        push(&mut self.all, One { is_left, edge, top: y, bottom })?;
        Ok((x, y))
    }
}
