//! The runner, from the viewer's side (docs/plan-postscript.md §4): the confined program that runs a document slice by
//! slice, and the pages it has made so far. Each is a PDF of one page, copied out of the memory the runner writes it
//! into without being looked at, and drawn by the render helper like any other PDF.

use std::os::fd::{AsFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use std::path::Path;

use mainsheet_ipc::Frame;
use mainsheet_ipc::run::{Allowance, Answer, End, Order};
use mainsheet_sandbox::memfd;

use crate::clock::{self, Instant};
use crate::helper::{Deadlines, Fault};
use crate::process::Process;

/// The memory a page is written into: the largest page there can be (docs/plan-postscript.md §5).
const PAPER: usize = 256 << 20;

/// The runner's heap, in MiB: the program's objects 256, and as much for all else (docs/plan-postscript.md §5).
const ARENA_MIB: u64 = 512;

/// What finished pages may take together, and how many there may be. Each is counted in whole pages of memory, and with
/// one on top for the space that keeping it costs.
const MAX_HELD: usize = 1 << 30;
const MAX_PAGES: usize = 10_000;
const MEMORY_PAGE: usize = 4096;

/// A document that is being run, and what came of it so far.
#[derive(Debug)]
pub(crate) struct Making {
    /// The process, until the program has ended.
    process: Option<Process>,
    paper: OwnedFd,
    deadlines: Deadlines,
    /// When the slice that is being run has to be done; `None` while the runner waits.
    due: Option<Instant>,
    pages: Vec<Vec<u8>>,
    held: usize,
    /// The first page's size in points, as the document's comments promise it.
    promised: (f64, f64),
    /// How many pages are wanted: the runner is told to go on until there are as many.
    wanted: usize,
    /// Why there will be no more, but for a program that simply came to its end.
    trouble: Option<String>,
}

/// What `fault` of the runner is to the reader: the words are a helper's.
fn told(fault: &Fault) -> String {
    fault.to_string().replace("the render helper", "the program's runner")
}

/// The answer in a frame.
fn decoded(frame: &Frame) -> Result<Answer, Fault> {
    Answer::decode(frame).map_err(|e| Fault::Protocol(e.to_string()))
}

impl Making {
    /// Starts `program` on the sealed `document`. Returns at once: it locks itself down meanwhile.
    ///
    /// # Errors
    /// Why it cannot be started.
    pub(crate) fn start(
        program: &Path,
        document: &OwnedFd,
        deadlines: Deadlines,
    ) -> Result<Self, Fault> {
        let paper = memfd::create_framebuffer(b"mainsheet-paper\0", PAPER)
            .map_err(|e| Fault::Spawn(e.to_string()))?;
        let process = Process::spawn(program, ARENA_MIB, document.as_fd(), paper.as_fd())?;
        Ok(Self {
            process: Some(process),
            paper,
            deadlines,
            due: None,
            pages: Vec::new(),
            held: 0,
            promised: (0.0, 0.0),
            wanted: 1,
            trouble: None,
        })
    }

    /// Checks the lockdown, says GO, and hears how large the first page will be.
    ///
    /// # Errors
    /// The [`Fault`]; the runner has been ended.
    pub(crate) fn begin(&mut self, allowance: Allowance) -> Result<(), Fault> {
        let Some(process) = self.process.as_mut() else { return Ok(()) };
        let ready = clock::after(self.deadlines.ready);
        let size = process
            .wait(ready)
            .and_then(|frame| match decoded(&frame)? {
                Answer::Ready { fds } => process.check(fds),
                other @ (Answer::Size { .. }
                | Answer::NotYet
                | Answer::Page { .. }
                | Answer::End(_)) => Err(Fault::Protocol(format!("{other:?} before READY"))),
            })
            .and_then(|()| process.send(&Order::Go(allowance).encode()))
            .and_then(|()| process.wait(clock::after(self.deadlines.slice)))
            .and_then(|frame| match decoded(&frame)? {
                Answer::Size { width_milli, height_milli } => Ok((width_milli, height_milli)),
                other @ (Answer::Ready { .. }
                | Answer::NotYet
                | Answer::Page { .. }
                | Answer::End(_)) => Err(Fault::Protocol(format!("{other:?} instead of SIZE"))),
            });
        match size {
            Ok((width, height)) => {
                self.promised = (f64::from(width) / 1000.0, f64::from(height) / 1000.0);
                Ok(())
            }
            Err(fault) => {
                let fault = process.kill(fault);
                self.process = None;
                Err(fault)
            }
        }
    }

    pub(crate) fn pages(&self) -> &[Vec<u8>] {
        &self.pages
    }

    pub(crate) fn promised(&self) -> (f64, f64) {
        self.promised
    }

    /// Whether there may be more pages.
    pub(crate) fn is_growing(&self) -> bool {
        self.process.is_some()
    }

    pub(crate) fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Has the program run on until there are `pages`, or to its end if there never are.
    pub(crate) fn want(&mut self, pages: usize) {
        self.wanted = pages;
    }

    /// Where answers come from while a slice is being run: below zero otherwise, which `poll` passes over.
    pub(crate) fn fd(&self) -> RawFd {
        let running = self.process.as_ref().filter(|_| self.due.is_some());
        running.map_or(-1, Process::fd)
    }

    /// How long the slice that is being run may still take, in milliseconds as `poll` takes them; below zero if none is.
    pub(crate) fn patience(&self) -> i32 {
        self.due.map_or(-1, |due| clock::remaining_ms(due).unwrap_or(0))
    }

    /// Takes the answers there are, and has the runner go on if more is wanted; never waits. Whether there is a new page,
    /// or the end.
    pub(crate) fn advance(&mut self) -> bool {
        let before = (self.pages.len(), self.is_growing());
        loop {
            let is_late = self.patience() == 0;
            let Some(process) = self.process.as_mut() else { break };
            let heard = if self.due.is_some() {
                process.read().and_then(|frame| match frame {
                    Some(frame) => decoded(&frame).map(Some),
                    None if is_late => Err(Fault::Deadline),
                    None => Ok(None),
                })
            } else if self.pages.len() >= self.wanted {
                break;
            } else {
                self.due = Some(clock::after(self.deadlines.slice));
                process.send(&Order::On.encode()).map(|()| None)
            };
            match heard {
                Ok(None) => break,
                Ok(Some(answer)) => {
                    self.due = None;
                    self.take(answer);
                }
                Err(fault) => {
                    let fault = process.kill(fault);
                    self.stop(Some(told(&fault)));
                }
            }
        }
        (self.pages.len(), self.is_growing()) != before
    }

    /// Lets the program run until there are as many pages as are wanted, or until `by`.
    pub(crate) fn wait(&mut self, by: Option<Instant>) {
        use mainsheet_sandbox::sys::{self, POLLIN, PollFd};
        loop {
            self.advance();
            let left = by.map_or(Some(i32::MAX), clock::remaining_ms);
            let (true, Some(left)) = (self.due.is_some(), left) else { return };
            let mut fds = [PollFd { fd: self.fd(), events: POLLIN, revents: 0 }];
            // Whatever comes of it is found out above.
            let _ignored = sys::poll(&mut fds, left.min(self.patience()));
        }
    }

    fn take(&mut self, answer: Answer) {
        match answer {
            Answer::NotYet => {}
            Answer::Page { length } => {
                if let Err(why) = self.keep(length) {
                    self.stop(Some(why));
                }
            }
            Answer::End(End::Finished) => self.stop(None),
            Answer::End(why) => self.stop(Some(why.to_string())),
            other @ (Answer::Ready { .. } | Answer::Size { .. }) => {
                self.stop(Some(told(&Fault::Protocol(format!("{other:?} for a slice")))));
            }
        }
    }

    /// Copies the page out with `pread`: the viewer never maps memory the runner can still write.
    fn keep(&mut self, length: u32) -> Result<(), String> {
        let length = usize::try_from(length).ok().filter(|l| (1..=PAPER).contains(l));
        let length = length.ok_or_else(|| {
            told(&Fault::Protocol("a page of no size, or larger than the paper".to_owned()))
        })?;
        let cost = length.div_ceil(MEMORY_PAGE).saturating_add(1).saturating_mul(MEMORY_PAGE);
        let held = self.held.saturating_add(cost);
        if held > MAX_HELD || self.pages.len() >= MAX_PAGES {
            return Err("the document has more pages than this viewer keeps".to_owned());
        }
        let file = self.paper.try_clone().map(std::fs::File::from).map_err(|e| e.to_string())?;
        let mut page = Vec::new();
        page.try_reserve_exact(length).map_err(|e| e.to_string())?;
        page.resize(length, 0);
        file.read_exact_at(&mut page, 0).map_err(|e| e.to_string())?;
        self.pages.push(page);
        self.held = held;
        Ok(())
    }

    fn stop(&mut self, trouble: Option<String>) {
        self.trouble = trouble;
        self.due = None;
        if let Some(process) = self.process.take() {
            process.quit(&Order::Quit.encode());
        }
    }
}
