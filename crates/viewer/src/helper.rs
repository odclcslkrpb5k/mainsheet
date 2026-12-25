//! One render helper process, from the viewer's side (docs/plan.md §4, §5): spawn it with the
//! document and the framebuffer, check its lockdown before it may read a byte, and exchange
//! frames with it under deadlines. The helper is untrusted from the go-ahead on: whatever it
//! sends is decoded whole and checked against what was asked, and any fault (a bad frame, a
//! late answer, an exit) ends it, killed and reaped.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use mainsheet_ipc::{FRAME, Frame, MAX_PASSWORD, Piece, Refusal, Reply, Request};
use mainsheet_sandbox::lockdown;
use mainsheet_sandbox::sys::{self, POLLIN, PollFd};

use crate::clock::{Instant, remaining_ms};

/// The descriptor the helper expects the framebuffer on.
const FRAMEBUFFER_FD: i32 = 3;

/// The descriptors a locked-down helper holds, as the bit set it reports: 0, 1 and 2.
const STANDARD_FDS: u32 = 0b111;

/// How much of a dead helper's stderr is kept for the reason shown to the user.
const STDERR_KEPT: usize = 512;

/// What to start.
#[derive(Debug, Clone)]
pub struct Spec {
    /// The helper program.
    pub program: PathBuf,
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
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            ready: Duration::from_secs(5),
            open: Duration::from_secs(30),
            render: Duration::from_secs(20),
            geometry: Duration::from_secs(5),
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
    child: Child,
    socket: UnixStream,
    /// Bytes of a frame read so far.
    partial: Vec<u8>,
}

/// How starting a helper ended.
#[derive(Debug)]
pub(crate) enum Started {
    Opened {
        helper: Helper,
        pages: u32,
        repaired: bool,
        encrypted: bool,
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

impl Helper {
    /// Starts the helper with `document` (a sealed memfd) as its stdin and `framebuffer` as its
    /// descriptor 3. Returns at once: the helper locks itself down while the caller does other
    /// work (connecting to X); [`Helper::open`] continues.
    ///
    /// # Errors
    /// [`Fault::Spawn`].
    pub(crate) fn spawn(
        spec: &Spec,
        document: BorrowedFd<'_>,
        framebuffer: BorrowedFd<'_>,
    ) -> Result<Self, Fault> {
        let spawn = |e: std::io::Error| Fault::Spawn(e.to_string());
        let document: OwnedFd = document.try_clone_to_owned().map_err(spawn)?;
        let (ours, theirs) = UnixStream::pair().map_err(spawn)?;
        ours.set_nonblocking(true).map_err(spawn)?;
        let mut command = Command::new(&spec.program);
        command
            .args(["--parent", &std::process::id().to_string()])
            .args(["--arena-mib", &spec.arena_mib.to_string()])
            .env_clear()
            .stdin(Stdio::from(document))
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(Stdio::piped());
        sys::give_descriptor(&mut command, framebuffer, FRAMEBUFFER_FD);
        let child = command.spawn().map_err(spawn)?;
        // The command still holds the child's ends; without this the socket never reports the
        // helper's exit.
        drop(command);
        Ok(Self { child, socket: ours, partial: Vec::with_capacity(FRAME) })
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
        match self.wait(crate::clock::after(ready)) {
            Ok(Reply::Ready { fds }) if fds == STANDARD_FDS => {}
            Ok(Reply::Ready { fds }) => {
                return Err(self.end(Fault::NotConfined(format!("descriptors {fds:#b}"))));
            }
            Ok(other) => return Err(self.end(Fault::Protocol(format!("{other:?} before READY")))),
            Err(fault) => return Err(self.end(fault)),
        }
        if !lockdown::is_confined(self.child.id()) {
            return Err(self.end(Fault::NotConfined("no seccomp filter of its own".to_owned())));
        }
        // Only a helper that proved its confinement hears it.
        for request in
            Piece::all(password, MAX_PASSWORD).map(Request::Password).chain([Request::Go])
        {
            if let Err(fault) = self.send(request) {
                return Err(self.end(fault));
            }
        }
        // The open deadline starts at GO: locking down does not use up the time to open.
        match self.wait(crate::clock::after(open)) {
            Ok(Reply::Opened { pages, repaired, encrypted }) => {
                Ok(Started::Opened { helper: self, pages, repaired, encrypted })
            }
            Ok(Reply::Refused(why)) => {
                self.quit();
                Ok(Started::Refused(why))
            }
            Ok(other) => Err(self.end(Fault::Protocol(format!("{other:?} instead of OPENED")))),
            Err(fault) => Err(self.end(fault)),
        }
    }

    /// Sends `request` and waits for its answer until `by`. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn ask(&mut self, request: Request, by: Instant) -> Result<Reply, Fault> {
        let answer = self.send(request).and_then(|()| self.wait(by));
        answer.map_err(|fault| self.kill(fault))
    }

    /// Sends `request`, which has no answer. A fault ends the helper.
    ///
    /// # Errors
    /// The [`Fault`].
    pub(crate) fn tell(&mut self, request: Request) -> Result<(), Fault> {
        self.send(request).map_err(|fault| self.kill(fault))
    }

    fn send(&mut self, request: Request) -> Result<(), Fault> {
        // One frame at a time, each answered before the next but the few pieces of a password or a search: the
        // socket's buffer always has room, so a non-blocking write of one frame is whole or the helper is gone.
        match self.socket.write(&request.encode()) {
            Ok(FRAME) => Ok(()),
            Ok(_) => Err(Fault::Protocol("a partial write".to_owned())),
            Err(e) if e.kind() == ErrorKind::BrokenPipe => Err(self.died()),
            Err(e) => Err(Fault::Protocol(e.to_string())),
        }
    }

    /// Reads one whole frame by `by`.
    fn wait(&mut self, by: Instant) -> Result<Reply, Fault> {
        loop {
            let mut chunk = [0u8; FRAME];
            let want = FRAME.saturating_sub(self.partial.len());
            match self.socket.read(chunk.get_mut(..want).unwrap_or_default()) {
                Ok(0) => return Err(self.died()),
                Ok(n) => {
                    self.partial.extend_from_slice(chunk.get(..n).unwrap_or_default());
                    if self.partial.len() == FRAME {
                        let frame = Frame::try_from(self.partial.as_slice()).map_err(|_e| {
                            Fault::Protocol("a frame of the wrong size".to_owned())
                        })?;
                        self.partial.clear();
                        return Reply::decode(&frame).map_err(|e| Fault::Protocol(e.to_string()));
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    let Some(ms) = remaining_ms(by) else { return Err(Fault::Deadline) };
                    let mut fds =
                        [PollFd { fd: self.socket.as_raw_fd(), events: POLLIN, revents: 0 }];
                    match sys::poll(&mut fds, ms) {
                        Ok(_) | Err(sys::Errno::EINTR) => {}
                        Err(e) => return Err(Fault::Protocol(e.to_string())),
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(Fault::Protocol(e.to_string())),
            }
        }
    }

    /// The helper exited: collects how, and what it said.
    fn died(&mut self) -> Fault {
        let _ignored = self.child.kill();
        let status = self.child.wait().ok();
        let mut said = Vec::new();
        if let Some(stderr) = self.child.stderr.take() {
            let _ignored =
                stderr.take(u64::try_from(STDERR_KEPT).unwrap_or(0)).read_to_end(&mut said);
        }
        let said = String::from_utf8_lossy(&said);
        Fault::Died {
            code: status.and_then(|s| s.code()),
            signal: status.and_then(|s| s.signal()),
            said: sanitize(said.lines().next().unwrap_or(""), 120),
        }
    }

    /// Ends the helper for `fault`, and returns the fault (or, if it had already died, how).
    fn end(mut self, fault: Fault) -> Fault {
        self.kill(fault)
    }

    fn kill(&mut self, fault: Fault) -> Fault {
        if let Ok(Some(_)) = self.child.try_wait() {
            return match fault {
                Fault::Died { .. } => fault,
                Fault::Spawn(_) | Fault::NotConfined(_) | Fault::Protocol(_) | Fault::Deadline => {
                    self.died()
                }
            };
        }
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
        fault
    }

    /// Asks the helper to exit, and makes sure it has.
    pub(crate) fn quit(mut self) {
        let _ignored = self.socket.write(&Request::Quit.encode());
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // However the viewer lets go of a helper, the process does not outlive it.
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}
