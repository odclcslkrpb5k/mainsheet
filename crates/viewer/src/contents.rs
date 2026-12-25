//! The document's outline in a window of its own: `mainsheet-ask --outline`. It is told the entries, and
//! says the number of one that is chosen, as often as one is; the viewer goes there.

use std::fmt::Write as _;
use std::os::fd::RawFd;
use std::path::Path;

use crate::companion::Companion;
use crate::document::Entry;

#[derive(Debug)]
pub(crate) struct Contents {
    window: Companion,
    places: Vec<Option<(u32, f64)>>,
}

/// What the window said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Said {
    /// This place was chosen last, or nothing that leads anywhere.
    Place(Option<(u32, f64)>),
    /// It is closed.
    Closed,
}

impl Contents {
    /// Opens the window for the document `name`.
    ///
    /// # Errors
    /// Why there is none.
    pub(crate) fn open(program: &Path, name: &str, entries: &[Entry]) -> Result<Self, String> {
        let mut window = Companion::open(program, "--outline", name)?;
        let mut lines = String::new();
        for Entry { depth, title, place } in entries {
            let page = place.map_or_else(String::new, |(p, _)| p.saturating_add(1).to_string());
            // Writing to a string cannot fail.
            let _ignored = writeln!(lines, "{depth}\t{page}\t{title}");
        }
        window.tell_all(lines);
        Ok(Self { window, places: entries.iter().map(|e| e.place).collect() })
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.window.fd()
    }

    /// Reads what the window has said, once there is something to read.
    pub(crate) fn hear(&mut self) -> Said {
        let Some(lines) = self.window.hear() else { return Said::Closed };
        let place = |line: &String| self.places.get(line.parse::<usize>().ok()?).copied()?;
        Said::Place(lines.iter().rev().find_map(place))
    }
}
