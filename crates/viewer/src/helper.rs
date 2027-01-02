//! The render helper, from the viewer's side (docs/plan.md §4): what is asked of it and answered, over a
//! [`Process`]. Whatever it sends is decoded whole and checked against what was asked.

use std::os::fd::{BorrowedFd, RawFd};
use std::path::PathBuf;
use std::time::Duration;

use mainsheet_ipc::{Frame, MAX_PASSWORD, Piece, Refusal, Reply, Request};

use crate::clock::Instant;
use crate::process::Process;

/// What to start.
#[derive(Debug, Clone)]
pub struct Spec {
    /// The name of the format: "PDF".
    pub format: &'static str,
    /// The helper program.
    pub program: PathBuf,
    /// The program that runs a document and makes the pages for the helper, for a format that needs one.
    pub runner: Option<PathBuf>,
    /// Its heap, in MiB.
    pub arena_mib: u64,
    /// How long it may take for each step.
    pub deadlines: Deadlines,
}

/// How long a helper may take. The viewer owns these; a helper past one is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadlines {
    /// To lock itself down and say READY.
    pub ready: Duration,
    /// To open the document once it may read it: repairing a large damaged file scans it all.
    pub open: Duration,
    /// To render a page. The page's budget bounds a render to a few seconds of work; one still
    /// running at this deadline is a helper the budget failed to stop.
    pub render: Duration,
    /// To report a page's size: it reads one page dictionary.
    pub geometry: Duration,
    /// To run one slice of a program, which should take 20 milliseconds, and 150 at worst.
    pub slice: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            ready: Duration::from_secs(5),
            open: Duration::from_secs(30),
            render: Duration::from_secs(20),
            geometry: Duration::from_secs(5),
            slice: Duration::from_secs(5),
        }
    }
}

/// Why a helper was ended. Each is shown to the user as the page's (or document's) reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It could not be started.
    Spawn(String),
    /// It did not lock itself down: wrong descriptors, or not under its seccomp filter.
    NotConfined(String),
    /// It sent something that is not a frame, or not the answer to what was asked.
    Protocol(String),
    /// It took longer than its deadline.
    Deadline,
    /// It exited or was killed: the exit code or signal, and the first line it wrote.
    Died { code: Option<i32>, signal: Option<i32>, said: String },
}

impl Fault {
    /// Whether it ended for want of memory: what the runtime says then. (That it says so itself is no matter: it is asked
    /// once more at most.)
    pub(crate) fn is_memory(&self) -> bool {
        matches!(self, Self::Died { said, .. } if said.contains("memory allocation of "))
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "the render helper could not start: {e}"),
            Self::NotConfined(e) => write!(f, "the render helper was not confined: {e}"),
            Self::Protocol(e) => write!(f, "the render helper broke the protocol: {e}"),
            Self::Deadline => f.write_str("the render helper took too long"),
            Self::Died { code, signal, said } => {
                match (code, signal) {
                    (_, Some(31)) => f.write_str("the render helper was stopped by its sandbox")?,
                    (_, Some(s)) => write!(f, "the render helper was killed (signal {s})")?,
                    (Some(c), None) => write!(f, "the render helper exited ({c})")?,
                    (None, None) => f.write_str("the render helper ended")?,
                }
                if said.is_empty() { Ok(()) } else { write!(f, ": {said}") }
            }
        }
    }
}

/// A helper that is running.
#[derive(Debug)]
pub(crate) struct Helper {
    process: Process,
    /// It has read or drawn a page.
    is_used: bool,
}

/// How starting a helper ended.
#[derive(Debug)]
pub(crate) enum Started {
    Opened {
        helper: Helper,
        pages: u32,
        repaired: bool,
        encrypted: bool,
        grows: bool,
        letters: bool,
    },
    /// The helper ran as it should and says the document cannot be opened.
    Refused(Refusal),
}

/// Keeps only what is safe to show: no control characters, no bidirectional overrides, at most
/// `max` characters.
#[must_use]
pub fn sanitize(text: &str, max: usize) -> String {
    // Direction overrides and marks, and the other invisible format characters (zero-width
    // spaces and joiners, line and paragraph separators, word joiners, the byte-order mark).
    let bidi = |c: char| matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    text.chars().filter(|&c| !c.is_control() && !bidi(c)).take(max).collect()
}

/// The reply in a frame.
fn decoded(frame: &Frame) -> Result<Reply, Fault> {
    Reply::decode(frame).map_err(|e| Fault::Protocol(e.to_string()))
}

impl Helper {
    /// Starts the helper with `document` (a sealed memfd) and `framebuffer`. Returns at once: it locks itself down while
    /// the caller does other work (connecting to X); [`Helper::open`] continues.
    ///
    /// # Errors
    /// [`Fault::Spawn`].
    pub(crate) fn spawn(
        spec: &Spec,
        document: BorrowedFd<'_>,
        framebuffer: BorrowedFd<'_>,
    ) -> Result<Self, Fault> {
        let process = Process::spawn(&spec.program, spec.arena_mib, document, framebuffer)?;
        Ok(Self { process, is_used: false })
    }

    /// Waits for READY, checks the lockdown, gives the password (if it is not empty) and GO, and waits
    /// for the document to open.
    ///
    /// # Errors
    /// The [`Fault`]; the helper has been ended.
    pub(crate) fn open(
        mut self,
        password: &[u8],
        ready: Duration,
        open: Duration,
    ) -> Result<Started, Fault> {
        let confined = match self.wait(crate::clock::after(ready)) {
            Ok(Reply::Ready { fds }) => self.process.check(fds),
            Ok(other) => Err(Fault::Protocol(format!("{other:?} before READY"))),
            Err(fault) => Err(fault),
        };
        if let Err(fault) = confined {
            return Err(self.process.end(fault));
        }
        // Only a helper that proved its confinement hears it.
        for request in
            Piece::all(password, MAX_PASSWORD).map(Request::Password).chain([Request::Go])
        {
            if let Err(fault) = self.process.send(&request.encode()) {
                return Err(self.process.end(fault));
            }
        }
        // The open deadline starts at GO: locking down does not use up the time to open.
        match self.wait(crate::clock::after(open)) {
            Ok(Reply::Opened { pages, repaired, encrypted, grows, letters }) => {
                Ok(Started::Opened { helper: self, pages, repaired, encrypted, grows, letters })
            }
            Ok(Reply::Refused(why)) => {
                self.quit();
                Ok(Started::Refused(why))
            }
            Ok(other) => {
                Err(self.process.end(Fault::Protocol(format!("{other:?} instead of OPENED"))))
            }
            Err(fault) => Err(self.process.end(fault)),
        }
    }

    /// Sends `request` and waits for its answer until `by`. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn ask(&mut self, request: Request, by: Instant) -> Result<Reply, Fault> {
        self.is_used |= request.alone().is_some();
        let answer = self.process.send(&request.encode()).and_then(|()| self.wait(by));
        answer.map_err(|fault| self.process.kill(fault))
    }

    /// Sends `request`, whose answer is taken later by [`Helper::hear`]. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn begin(&mut self, request: Request) -> Result<(), Fault> {
        self.is_used |= request.alone().is_some();
        self.tell(request)
    }

    /// The answer to what was begun, if it is there; or waits for it until `by`. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn hear(&mut self, by: Option<Instant>) -> Result<Option<Reply>, Fault> {
        let frame = match by {
            Some(by) => self.process.wait(by).map(Some),
            None => self.process.read(),
        };
        let reply = frame.and_then(|frame| frame.map(|frame| decoded(&frame)).transpose());
        reply.map_err(|fault| self.process.kill(fault))
    }

    /// Where its answers come from.
    pub(crate) fn fd(&self) -> RawFd {
        self.process.fd()
    }

    /// Ends it for an answer that is none.
    pub(crate) fn kill(&mut self, fault: Fault) -> Fault {
        self.process.kill(fault)
    }

    /// Whether it has read or drawn a page, which takes memory that it may not have in one piece again.
    pub(crate) fn is_used(&self) -> bool {
        self.is_used
    }

    /// Sends `request`, which has no answer. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn tell(&mut self, request: Request) -> Result<(), Fault> {
        self.process.send(&request.encode()).map_err(|fault| self.process.kill(fault))
    }

    fn wait(&mut self, by: Instant) -> Result<Reply, Fault> {
        self.process.wait(by).and_then(|frame| decoded(&frame))
    }

    /// Asks the helper to exit, and makes sure it has.
    pub(crate) fn quit(self) {
        self.process.quit(&Request::Quit.encode());
    }
}
