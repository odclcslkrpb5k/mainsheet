//! The document's outline in a window of its own: `mainsheet-ask --outline`, started when the user asks for
//! it. It is told the entries, and says which one was chosen, as often as one is; the viewer goes there.

use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use crate::document::Entry;

/// Bytes read at a time: some choices, each a number and a line's end.
const CHUNK: usize = 64;

/// The most digits a choice has: more is no answer of `mainsheet-ask`'s.
const MAX_DIGITS: usize = 9;

/// The open window.
#[derive(Debug)]
pub(crate) struct Contents {
    child: Child,
    answers: ChildStdout,
    /// The start of an answer whose end is still to come.
    begun: String,
    places: Vec<Option<(u32, f64)>>,
}

/// What the window said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Said {
    /// This place was chosen last, or nothing new was.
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
        let failed = |e: std::io::Error| format!("{}: {e}", program.display());
        let mut child = Command::new(program)
            .args(["--outline", "--parent", &std::process::id().to_string(), "--name", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let mut lines = String::new();
        for Entry { depth, title, place } in entries {
            let page = place.map_or_else(String::new, |(p, _)| p.saturating_add(1).to_string());
            // Writing to a string cannot fail.
            let _ignored = writeln!(lines, "{depth}\t{page}\t{title}");
        }
        let (Some(mut told), Some(answers)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(format!("{}: no pipes", program.display()));
        };
        // On the side: a pipe holds less than a long outline. If the window goes, so does the need.
        std::thread::spawn(move || told.write_all(lines.as_bytes()));
        let places = entries.iter().map(|e| e.place).collect();
        Ok(Self { child, answers, begun: String::new(), places })
    }

    /// What to wait on for [`Contents::hear`].
    pub(crate) fn fd(&self) -> RawFd {
        self.answers.as_raw_fd()
    }

    /// Reads what the window has said, once there is something to read.
    pub(crate) fn hear(&mut self) -> Said {
        let mut chunk = [0; CHUNK];
        let read = self.answers.read(&mut chunk).unwrap_or(0);
        if read == 0 {
            return Said::Closed;
        }
        let mut place = None;
        for &byte in chunk.get(..read).unwrap_or_default() {
            if byte == b'\n' {
                let entry = self.begun.parse::<usize>().ok();
                place = entry.and_then(|e| self.places.get(e).copied()).flatten().or(place);
                self.begun.clear();
            } else if byte.is_ascii_digit() && self.begun.len() < MAX_DIGITS {
                self.begun.push(char::from(byte));
            } else {
                return Said::Closed;
            }
        }
        Said::Place(place)
    }
}

impl Drop for Contents {
    /// The window goes with this.
    fn drop(&mut self) {
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}
