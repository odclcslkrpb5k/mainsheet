//! A confined program, from the viewer's side (docs/plan.md §4, §5): starting it with the document and the memory it
//! shares, checking its lockdown before it may read a byte, and exchanging frames with it under deadlines. What the
//! frames say is [`crate::helper`]'s and [`crate::runner`]'s. The program is untrusted from the go-ahead on: any fault
//! (a late answer, an exit) ends it, killed and reaped.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use mainsheet_ipc::{FRAME, Frame};
use mainsheet_sandbox::lockdown;
use mainsheet_sandbox::sys::{self, POLLIN, PollFd};

use crate::clock::{Instant, remaining_ms};
use crate::helper::{Fault, sanitize};

/// The descriptor on which a confined program expects the memory it shares with the viewer.
const SHARED_FD: i32 = 3;

/// The descriptors a locked-down program holds, as the bit set it reports: 0, 1 and 2.
const STANDARD_FDS: u32 = 0b111;

/// How much of a dead program's stderr is kept for the reason shown to the user.
const STDERR_KEPT: usize = 512;

#[derive(Debug)]
pub(crate) struct Process {
    child: Child,
    socket: UnixStream,
    /// Bytes of a frame read so far.
    partial: Vec<u8>,
}

impl Process {
    /// Starts `program` with `document` (a sealed memfd) as its stdin and `shared` as its descriptor 3. Returns at once:
    /// it locks itself down while the caller does other work (connecting to X).
    ///
    /// # Errors
    /// [`Fault::Spawn`].
    pub(crate) fn spawn(
        program: &Path,
        arena_mib: u64,
        document: BorrowedFd<'_>,
        shared: BorrowedFd<'_>,
    ) -> Result<Self, Fault> {
        let spawn = |e: std::io::Error| Fault::Spawn(e.to_string());
        let document: OwnedFd = document.try_clone_to_owned().map_err(spawn)?;
        let (ours, theirs) = UnixStream::pair().map_err(spawn)?;
        ours.set_nonblocking(true).map_err(spawn)?;
        let mut command = Command::new(program);
        command
            .args(["--parent", &std::process::id().to_string()])
            .args(["--arena-mib", &arena_mib.to_string()])
            .env_clear()
            .stdin(Stdio::from(document))
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(Stdio::piped());
        sys::give_descriptor(&mut command, shared, SHARED_FD);
        let child = command.spawn().map_err(spawn)?;
        // The command still holds the child's ends; without this the socket never reports the
        // program's exit.
        drop(command);
        Ok(Self { child, socket: ours, partial: Vec::with_capacity(FRAME) })
    }

    /// Whether the program, which reports the descriptors `fds`, is confined.
    ///
    /// # Errors
    /// [`Fault::NotConfined`].
    pub(crate) fn check(&self, fds: u32) -> Result<(), Fault> {
        if fds != STANDARD_FDS {
            return Err(Fault::NotConfined(format!("descriptors {fds:#b}")));
        }
        if lockdown::is_confined(self.child.id()) {
            Ok(())
        } else {
            Err(Fault::NotConfined("no seccomp filter of its own".to_owned()))
        }
    }

    /// Where its answers come from, to be waited on.
    pub(crate) fn fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }

    pub(crate) fn send(&mut self, frame: &Frame) -> Result<(), Fault> {
        // One frame at a time, each answered before the next but the few pieces of a password or a search: the
        // socket's buffer always has room, so a non-blocking write of one frame is whole or the program is gone.
        match self.socket.write(frame) {
            Ok(FRAME) => Ok(()),
            Ok(_) => Err(Fault::Protocol("a partial write".to_owned())),
            Err(e) if e.kind() == ErrorKind::BrokenPipe => Err(self.died()),
            Err(e) => Err(Fault::Protocol(e.to_string())),
        }
    }

    /// Reads one whole frame by `by`.
    pub(crate) fn wait(&mut self, by: Instant) -> Result<Frame, Fault> {
        loop {
            if let Some(frame) = self.read()? {
                return Ok(frame);
            }
            let Some(ms) = remaining_ms(by) else { return Err(Fault::Deadline) };
            let mut fds = [PollFd { fd: self.fd(), events: POLLIN, revents: 0 }];
            match sys::poll(&mut fds, ms) {
                Ok(_) | Err(sys::Errno::EINTR) => {}
                Err(e) => return Err(Fault::Protocol(e.to_string())),
            }
        }
    }

    /// Reads what is there: a frame once it is whole.
    pub(crate) fn read(&mut self) -> Result<Option<Frame>, Fault> {
        loop {
            let mut chunk = [0u8; FRAME];
            let want = FRAME.saturating_sub(self.partial.len());
            match self.socket.read(chunk.get_mut(..want).unwrap_or_default()) {
                Ok(0) => return Err(self.died()),
                Ok(n) => {
                    self.partial.extend_from_slice(chunk.get(..n).unwrap_or_default());
                    if self.partial.len() == FRAME {
                        let frame = Frame::try_from(self.partial.as_slice());
                        self.partial.clear();
                        let wrong = |_e| Fault::Protocol("a frame of the wrong size".to_owned());
                        return frame.map(Some).map_err(wrong);
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(Fault::Protocol(e.to_string())),
            }
        }
    }

    /// The program exited: collects how, and what it said.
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

    /// Ends the program for `fault`, and returns the fault (or, if it had already died, how).
    pub(crate) fn end(mut self, fault: Fault) -> Fault {
        self.kill(fault)
    }

    pub(crate) fn kill(&mut self, fault: Fault) -> Fault {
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

    /// Asks the program to exit, with the frame that says so, and makes sure it has.
    pub(crate) fn quit(mut self, frame: &Frame) {
        let _ignored = self.socket.write(frame);
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // However the viewer lets go of it, the process does not outlive it.
        let _ignored = self.child.kill();
        let _ignored = self.child.wait();
    }
}
