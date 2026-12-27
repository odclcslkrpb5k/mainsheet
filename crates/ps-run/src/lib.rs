#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! Runs a PostScript document for a viewer, a slice at a time (docs/plan-postscript.md §4). What a file is wrapped in
//! ([`program`]) and what its comments promise ([`comments::read`]) is found out here too, for the viewer links nothing
//! that reads documents. `src/main.rs` confines the process and passes the messages on.

pub mod comments;
mod wrapping;

use mainsheet_ipc::run::{Allowance, Answer, End};
use mainsheet_ps_lang::{DOCUMENT_WORK, End as Ended, Finished, Machine, Progress};
use mainsheet_ps_page::Paper;
pub use wrapping::program;

/// Units for one slice, some 20 ms: how long a viewer waits at most until the runner hears it (docs/plan-postscript.md
/// §5).
const SLICE: u64 = 1 << 24;

/// The share of the document's allowance that a check or a thumbnail gets.
const BRIEF_SHARE: u64 = 4;

/// The memory that pages are written into, shared with the viewer, which reads it only while the runner waits.
#[derive(Debug)]
struct Shared<'a> {
    bytes: &'a mut [u8],
    used: usize,
}

impl Paper for Shared<'_> {
    fn put(&mut self, bytes: &[u8]) -> bool {
        let end = self.used.saturating_add(bytes.len());
        let Some(place) = self.bytes.get_mut(self.used..end) else { return false };
        for (to, from) in place.iter_mut().zip(bytes) {
            *to = *from;
        }
        self.used = end;
        true
    }

    fn room(&self) -> u64 {
        u64::try_from(self.bytes.len().saturating_sub(self.used)).unwrap_or(0)
    }

    fn cut(&mut self, length: u64) {
        self.used = self.used.min(usize::try_from(length).unwrap_or(usize::MAX));
    }
}

/// A document being run.
#[derive(Debug)]
pub struct Run<'a> {
    machine: Option<Machine<'a>>,
    end: End,
    size: (f64, f64),
}

impl<'a> Run<'a> {
    /// Reads what `file` says about itself, and is ready to run it, with its pages going to `shared`.
    #[must_use]
    pub fn new(file: &'a [u8], shared: &'a mut [u8], allowance: Allowance) -> Self {
        let Some(program) = program(file) else {
            return Self { machine: None, end: End::NotThisFormat, size: (0.0, 0.0) };
        };
        let setup = comments::read(program);
        let work = match allowance {
            Allowance::Reading => DOCUMENT_WORK,
            Allowance::Brief => DOCUMENT_WORK / BRIEF_SHARE,
        };
        let paper = Shared { bytes: shared, used: 0 };
        let machine = Machine::on_paper(program, work, setup, Box::new(paper)).ok();
        Self { machine, end: End::NoMemory, size: setup.sheet.shown() }
    }

    /// What is said of the first page before anything is run.
    #[must_use]
    pub fn size(&self) -> Answer {
        let (width, height) = self.size;
        Answer::Size { width_milli: milli(width), height_milli: milli(height) }
    }

    /// Runs one slice.
    pub fn on(&mut self) -> Answer {
        let Some(machine) = self.machine.as_mut() else { return Answer::End(self.end) };
        match machine.run(SLICE) {
            Progress::NotYet => Answer::NotYet,
            Progress::Page(Finished { length, .. }) => {
                Answer::Page { length: u32::try_from(length).unwrap_or(u32::MAX) }
            }
            Progress::End(end) => Answer::End(match end {
                Ended::Finished => End::Finished,
                Ended::Error(error) => {
                    // The numbers begin at 1, the places in the list at 0.
                    End::Error(u8::try_from(error.number().saturating_sub(1)).unwrap_or(u8::MAX))
                }
                Ended::PageWork => End::PageWork,
                Ended::Decoding => End::Decoding,
                Ended::DocumentWork => End::DocumentWork,
                Ended::PageFull => End::PageFull,
            }),
        }
    }
}

/// Points as thousandths.
fn milli(points: f64) -> u32 {
    let scaled = (points * 1000.0).round().clamp(0.0, f64::from(u32::MAX));
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped above, and float-to-int `as` maps NaN to 0"
    )]
    let v = scaled as u32;
    v
}
