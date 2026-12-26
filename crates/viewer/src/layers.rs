//! The document's layers in a window of its own: `mainsheet-ask --layers`. It is told what they are and how they
//! are, says the number of one that is to be switched, and is told how all of them are then.

use std::fmt::Write as _;
use std::os::fd::RawFd;
use std::path::Path;

use mainsheet_ipc::LayerState;

use crate::companion::Companion;
use crate::document::Layer;

#[derive(Debug)]
pub(crate) struct Layers {
    window: Companion,
    layers: Vec<Layer>,
}

impl Layers {
    /// Opens the window for the document `name`.
    ///
    /// # Errors
    /// Why there is none.
    pub(crate) fn open(program: &Path, name: &str, layers: Vec<Layer>) -> Result<Self, String> {
        let window = Companion::open(program, "--layers", name)?;
        let mut opened = Self { window, layers: Vec::new() };
        opened.now(layers);
        Ok(opened)
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.window.fd()
    }

    /// Tells it how the layers are: a line each, and one with a dot at the end.
    pub(crate) fn now(&mut self, layers: Vec<Layer>) {
        let mut lines = String::new();
        for Layer { depth, name, state } in &layers {
            let state = match state {
                LayerState::Heading => "",
                LayerState::Layer { shown: true, locked: false } => "shown",
                LayerState::Layer { shown: false, locked: false } => "hidden",
                LayerState::Layer { shown: true, locked: true } => "always shown",
                LayerState::Layer { shown: false, locked: true } => "always hidden",
            };
            // Writing to a string cannot fail.
            let _ignored = writeln!(lines, "{depth}\t{state}\t{name}");
        }
        lines.push_str(".\n");
        self.window.tell(lines);
        self.layers = layers;
    }

    /// Reads what the window has said, once there is something to read: the lines of the layers to switch, and
    /// whether each is to show. `None` when it is closed.
    pub(crate) fn hear(&mut self) -> Option<Vec<(u32, bool)>> {
        let mut wishes: Vec<(u32, bool)> = Vec::new();
        for said in self.window.hear()? {
            let Ok(line) = said.parse::<u32>() else { continue };
            // Said twice before it was done once: the second time undoes the first.
            let earlier = wishes.iter().rev().find(|(l, _)| *l == line).map(|(_, shown)| *shown);
            let layer = usize::try_from(line).ok().and_then(|line| self.layers.get(line));
            if let Some(LayerState::Layer { shown, locked: false }) = layer.map(|l| l.state) {
                wishes.push((line, !earlier.unwrap_or(shown)));
            }
        }
        Some(wishes)
    }
}
