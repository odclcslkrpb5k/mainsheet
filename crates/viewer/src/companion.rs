//! A window beside the viewer's own: a `mainsheet-ask` that stays open while the viewer goes on. Each says
//! things to the other a line at a time, over the pipes the viewer gave it.

use std::io::{Read, Write as _};
use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;

/// Bytes read at a time.
const CHUNK: usize = 1024;

/// The longest line a window says: what is to be found, and a word before it.
const MAX_LINE: usize = 4096;

/// The open window.
#[derive(Debug)]
pub(crate) struct Companion {
    child: Child,
    /// What it is told goes this way; gone for one that is told all at once.
    told: Option<mpsc::Sender<String>>,
    says: ChildStdout,
    /// The start of a line whose end is still to come.
    begun: Vec<u8>,
}

impl Companion {
    /// Opens the window `kind` (an argument of `program`'s) for the document `name`.
    ///
    /// # Errors
    /// Why there is none.
    pub(crate) fn open(program: &Path, kind: &str, name: &str) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("{}: {e}", program.display());
        let mut child = Command::new(program)
            .args([kind, "--parent", &std::process::id().to_string(), "--name", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        // On the side: a pipe holds less than a long outline, and the viewer waits for nobody. If the window
        // goes, so does the need.
        let told = child.stdin.take().map(|mut stdin| {
            let (told, lines) = mpsc::channel::<String>();
            std::thread::spawn(move || {
                lines.iter().try_for_each(|lines| stdin.write_all(lines.as_bytes()))
            });
            told
        });
        let says = child.stdout.take().ok_or_else(|| format!("{}: no pipe", program.display()))?;
        Ok(Self { child, told, says, begun: Vec::new() })
    }

    /// Tells it `lines`, and that this is all.
    pub(crate) fn tell_all(&mut self, lines: String) {
        self.tell(lines);
        self.told = None;
    }

    /// Tells it `lines`, each with its end.
    pub(crate) fn tell(&mut self, lines: String) {
        if let Some(told) = &self.told {
            // One that has gone is found out when it is next listened to.
            let _ignored = told.send(lines);
        }
    }

    /// What to wait on for [`Companion::hear`].
    pub(crate) fn fd(&self) -> RawFd {
        self.says.as_raw_fd()
    }

    /// The lines it has said, once there is something to read; `None` when it is closed.
    pub(crate) fn hear(&mut self) -> Option<Vec<String>> {
        let mut chunk = [0; CHUNK];
        let read = self.says.read(&mut chunk).ok().filter(|read| *read > 0)?;
        self.begun.extend_from_slice(chunk.get(..read)?);
        let mut lines = Vec::new();
        while let Some(end) = self.begun.iter().position(|b| *b == b'\n') {
            let rest = self.begun.split_off(end.saturating_add(1));
            let line = std::mem::replace(&mut self.begun, rest);
            lines.push(String::from_utf8_lossy(line.trim_ascii_end()).into_owned());
        }
        // One that never ends its line is not `mainsheet-ask`.
        (self.begun.len() <= MAX_LINE).then_some(lines)
    }
}

impl Drop for Companion {
    /// The window goes with this.
    fn drop(&mut self) {
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}
