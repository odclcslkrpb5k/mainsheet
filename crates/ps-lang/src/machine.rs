//! The machine that runs a program (PostScript Language Reference, §3.5): one loop over a stack of what is under way.
//! It never calls itself, so it can stop at any step and go on later, and no program can overflow the stack of
//! the process.
#![expect(
    clippy::wildcard_enum_match_arm,
    reason = "an operator takes one or two of the kinds of objects; every other is a typecheck"
)]

use std::rc::Rc;

use mainsheet_ps_page::{Counted, Paper, Sheet, Turn};
use mainsheet_raster::Transform;

use crate::error::Error;
use crate::files::{DOCUMENT, Files, More};
use crate::fonts::Fonts;
use crate::graphics::{Finished, Graphics};
use crate::held::{Held, Shelf};
use crate::lexer::{self, Ahead, Word};
use crate::memory::Memory;
use crate::number;
use crate::object::{DictId, FileId, NameId, Object, OpId, Part};
use crate::ops::image::{Imaging, Inking};
use crate::ops::show::Showing;
use crate::ops::transfer::Curving;
use crate::ops::{self, State};

/// The most operands, dictionaries open, things under way, and braces in braces (docs/plan-postscript.md §5).
const MAX_OPERANDS: usize = 100_000;
const MAX_DICTS: usize = 1_000;
const MAX_FRAMES: usize = 10_000;
const MAX_BRACES: usize = 1_000;

/// Items of a procedure that is being read between one look at how many all have and the next.
const NOTED: usize = 1_024;

/// Units for a step, whatever it does: some tens of nanoseconds (`tests/meter.rs`).
const STEP: u64 = 24;

/// Units one page may cost the program, and decoding its images; and the whole document (docs/plan-postscript.md §5).
const PAGE_WORK: u64 = 1 << 31;
const PAGE_DECODING: u64 = 1 << 31;
pub const DOCUMENT_WORK: u64 = 1 << 36;

/// Why an operator did not do its work, or not yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Halt {
    Error(Error),
    /// `stop`.
    Stop,
    /// It needs what this procedure gives, for this file, and is to be called again then.
    Ask(FileId, Object),
    /// `quit`, or an allowance that is used up.
    End(End),
}

impl From<Error> for Halt {
    fn from(why: Error) -> Self {
        Self::Error(why)
    }
}

pub(crate) type Done = Result<(), Halt>;

/// Why a program came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It ran to its end, or said `quit`.
    Finished,
    /// An error that it did not catch.
    Error(Error),
    /// The allowance for one page, for decoding or for the document is used up.
    PageWork,
    Decoding,
    DocumentWork,
    /// A page has become too large for the paper.
    PageFull,
}

/// How a slice ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// There is more to do.
    NotYet,
    /// A page is on the paper, until the program goes on.
    Page(Finished),
    End(End),
}

/// What a page is before the program says anything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setup {
    pub sheet: Sheet,
    /// The size is the document's own, as an EPS file's, and not the program's to set.
    pub is_fixed: bool,
}

impl Default for Setup {
    /// US Letter.
    fn default() -> Self {
        let sheet = Sheet { area: [0.0, 0.0, 612.0, 792.0], turn: Turn::None };
        Self { sheet, is_fixed: false }
    }
}

/// Paper that takes everything and keeps nothing, for programs of which only the operands matter.
#[derive(Debug)]
struct Nowhere;

impl Paper for Nowhere {
    fn put(&mut self, _: &[u8]) -> bool {
        true
    }
    fn room(&self) -> u64 {
        u64::MAX
    }
    fn cut(&mut self, _: u64) {}
}

/// Something under way.
#[derive(Debug)]
pub(crate) enum Frame {
    /// A procedure, from this item on.
    Procedure {
        part: Part,
        next: u32,
    },
    /// A file whose words are executed; and the braces that are open in it.
    File {
        id: FileId,
        building: Option<Box<Building>>,
    },
    /// One object to be executed.
    One(Object),
    /// Where `stopped` was said.
    Stopped,
    Repeat {
        left: u32,
        body: Part,
    },
    Loop {
        body: Part,
    },
    CountInt {
        next: i64,
        step: i64,
        limit: i64,
        body: Part,
    },
    CountReal {
        next: f32,
        step: f32,
        limit: f32,
        body: Part,
    },
    /// `forall`, from this item on.
    Each {
        of: Object,
        next: u32,
        body: Part,
    },
    /// `pathforall`.
    Walk(Box<Walk>),
    /// `show`, `stringwidth` and their like.
    Show(Box<Showing>),
    /// The end of a font's own procedure for a glyph; and how many `save`s there were at its beginning.
    Built {
        saves: usize,
    },
    /// The end of drawing the cell of the pattern with that number; and the same.
    Tile {
        saves: usize,
        number: usize,
    },
    /// An image whose samples are coming.
    Image(Box<Imaging>),
    /// The colours of an ink, for an image that is to come.
    Ink(Box<Inking>),
    /// A transfer function that is being worked out.
    Curve(Box<Curving>),
    /// An operator to be called once more, with what it asked for.
    Again(OpId),
    /// The string on the stack is for this file.
    Give(FileId),
}

/// A path that `pathforall` goes through.
#[derive(Debug)]
pub(crate) struct Walk {
    pub(crate) path: Rc<Counted>,
    /// To user space, as it was when it began.
    pub(crate) back: Transform,
    pub(crate) next: usize,
    /// For a move, a line, a curve and an end.
    pub(crate) procedures: [Part; 4],
}

impl Frame {
    /// The composite objects that it goes through or runs.
    pub(crate) fn holds(&self) -> Vec<Object> {
        let one = match self {
            Self::Walk(walk) => return walk.procedures.map(Object::array).to_vec(),
            Self::Show(showing) => return showing.holds(),
            Self::Image(imaging) => return imaging.holds(),
            Self::Ink(inking) => return inking.holds(),
            Self::Curve(curving) => return curving.holds(),
            Self::Procedure { part, .. } => Some(Object::array(*part)),
            Self::Repeat { body, .. }
            | Self::Loop { body }
            | Self::CountInt { body, .. }
            | Self::CountReal { body, .. } => Some(Object::array(*body)),
            Self::Each { of, .. } => Some(*of),
            Self::One(object) => Some(*object),
            Self::File { .. }
            | Self::Stopped
            | Self::Built { .. }
            | Self::Tile { .. }
            | Self::Again(_)
            | Self::Give(_) => None,
        };
        one.into_iter().collect()
    }

    /// How many `save`s there were when the drawing of a glyph or a cell began, if this is its end.
    pub(crate) fn began_with(&self) -> Option<usize> {
        if let Self::Built { saves } | Self::Tile { saves, .. } = self {
            Some(*saves)
        } else {
            None
        }
    }

    pub(crate) fn file(&self) -> Option<FileId> {
        match self {
            Self::File { id, .. } | Self::Give(id) => Some(*id),
            Self::Procedure { .. }
            | Self::Repeat { .. }
            | Self::Loop { .. }
            | Self::CountInt { .. }
            | Self::CountReal { .. }
            | Self::Each { .. }
            | Self::Walk(_)
            | Self::Show(_)
            | Self::Built { .. }
            | Self::Tile { .. }
            | Self::Image(_)
            | Self::Ink(_)
            | Self::Curve(_)
            | Self::One(_)
            | Self::Stopped
            | Self::Again(_) => None,
        }
    }
}

/// Procedures that are being read: their items, one after another, and where each begins.
#[derive(Debug, Default)]
pub(crate) struct Building {
    items: Vec<Object>,
    starts: Vec<usize>,
    held: Held,
}

/// The operand stack. What is popped stays where it was until something is pushed over it, so that an operator
/// that fails leaves its operands as they were (§3.11.1).
#[derive(Debug, Default)]
pub(crate) struct Operands {
    cells: Vec<Object>,
    depth: usize,
}

impl Operands {
    pub(crate) fn len(&self) -> usize {
        self.depth
    }

    pub(crate) fn push(&mut self, object: Object) -> Result<(), Error> {
        if self.depth >= MAX_OPERANDS {
            return Err(Error::StackOverflow);
        }
        match self.cells.get_mut(self.depth) {
            Some(cell) => *cell = object,
            None => self.cells.push(object),
        }
        self.depth = self.depth.saturating_add(1);
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Result<Object, Error> {
        let below = self.depth.checked_sub(1).ok_or(Error::StackUnderflow)?;
        self.depth = below;
        self.cells.get(below).copied().ok_or(Error::StackUnderflow)
    }

    /// The operand `down` below the top.
    pub(crate) fn peek(&self, down: usize) -> Result<Object, Error> {
        let at = self.depth.checked_sub(down).and_then(|v| v.checked_sub(1));
        at.and_then(|at| self.cells.get(at)).copied().ok_or(Error::StackUnderflow)
    }

    pub(crate) fn all(&self) -> &[Object] {
        self.cells.get(..self.depth).unwrap_or_default()
    }

    /// The top `count` operands, the last one last.
    pub(crate) fn top(&mut self, count: usize) -> Result<&mut [Object], Error> {
        let from = self.depth.checked_sub(count).ok_or(Error::StackUnderflow)?;
        self.cells.get_mut(from..self.depth).ok_or(Error::StackUnderflow)
    }

    pub(crate) fn drop(&mut self, count: usize) {
        self.depth = self.depth.saturating_sub(count);
    }

    /// Puts back what was popped since there were `depth`.
    fn undo(&mut self, depth: usize) {
        self.depth = depth.min(self.cells.len());
    }
}

/// See the module.
#[derive(Debug)]
pub struct Machine<'d> {
    pub(crate) memory: Memory,
    pub(crate) files: Files<'d>,
    pub(crate) operands: Operands,
    pub(crate) dicts: Vec<DictId>,
    pub(crate) frames: Vec<Frame>,
    pub(crate) state: State,
    pub(crate) graphics: Graphics<'d>,
    pub(crate) fonts: Fonts,
    /// What the frames hold beside the memory.
    pub(crate) shelf: Shelf,
    /// Units spent on this page, on decoding for it, and on everything before.
    page_work: u64,
    page_decoding: u64,
    before: u64,
    allowance: u64,
    /// The last error that was reported to the program.
    last_error: Option<Error>,
    /// A page to be told of after this step.
    finished: Option<Finished>,
    /// The program has come to its end; only its last page was still to be told of.
    ended: Option<End>,
}

impl<'d> Machine<'d> {
    /// A machine about to run `document`, which may cost `allowance` units in all.
    ///
    /// # Errors
    /// [`Error::Memory`] if there is too little.
    pub fn new(document: &'d [u8], allowance: u64) -> Result<Self, Error> {
        Self::with_memory(document, allowance, 0, Setup::default(), Box::new(Nowhere))
    }

    /// The same, drawing on `paper`.
    ///
    /// # Errors
    /// As [`Machine::new`].
    pub fn on_paper(
        document: &'d [u8],
        allowance: u64,
        setup: Setup,
        paper: Box<dyn Paper + 'd>,
    ) -> Result<Self, Error> {
        Self::with_memory(document, allowance, 0, setup, paper)
    }

    /// The same with a 64th of the memory, for fuzzing, where one is made for every input.
    ///
    /// # Errors
    /// As [`Machine::new`].
    pub fn small(
        document: &'d [u8],
        allowance: u64,
        paper: Box<dyn Paper + 'd>,
    ) -> Result<Self, Error> {
        Self::with_memory(document, allowance, 6, Setup::default(), paper)
    }

    fn with_memory(
        document: &'d [u8],
        allowance: u64,
        less: u32,
        setup: Setup,
        paper: Box<dyn Paper + 'd>,
    ) -> Result<Self, Error> {
        let files = Files::new(document);
        let mut memory = Memory::new(less)?;
        let (state, dicts) = State::new(&mut memory)?;
        let [left, bottom, right, top] = setup.sheet.area;
        let (device, kept) = ops::drawing(&mut memory, right - left, top - bottom)?;
        let graphics = Graphics::new(paper, setup.sheet, setup.is_fixed, device, kept)?;
        Ok(Self {
            memory,
            files,
            operands: Operands::default(),
            dicts,
            frames: vec![Frame::File { id: DOCUMENT, building: None }],
            state,
            graphics,
            fonts: Fonts::default(),
            shelf: Shelf::default(),
            page_work: 0,
            page_decoding: 0,
            before: 0,
            allowance,
            last_error: None,
            finished: None,
            ended: None,
        })
    }

    /// Units spent so far.
    #[must_use]
    pub fn work(&self) -> u64 {
        self.before.saturating_add(self.page_work).saturating_add(self.page_decoding)
    }

    /// The operands, the last one last: for tests.
    #[must_use]
    pub fn operands(&self) -> &[Object] {
        self.operands.all()
    }

    /// `object` as text that tells its kind and what it holds, for tests: `[1 (two) /three four {5}]`.
    #[must_use]
    pub fn shown(&self, object: Object) -> String {
        ops::shown(self, object, 0)
    }

    /// Whether `systemdict` has `name`: for tests.
    pub fn knows(&mut self, name: &str) -> bool {
        let name = self.memory.name(name.as_bytes());
        name.is_ok_and(|name| self.memory.get(self.state.system, Object::name(name)).is_some())
    }

    #[must_use]
    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Runs until `slice` units are spent, or something is to be said.
    pub fn run(&mut self, slice: u64) -> Progress {
        self.graphics.go_on();
        if let Some(end) = self.ended {
            return Progress::End(end);
        }
        let end = self.work().saturating_add(slice);
        loop {
            if self.work() >= self.allowance {
                return self.end(End::DocumentWork);
            }
            if self.page_work >= PAGE_WORK {
                return self.end(End::PageWork);
            }
            if self.page_decoding >= PAGE_DECODING {
                return self.end(End::Decoding);
            }
            if self.frames.is_empty() {
                return self.end(End::Finished);
            }
            if self.work() >= end {
                return Progress::NotYet;
            }
            if let Err(why) = self.step()
                && let Some(end) = self.halted(why)
            {
                return self.end(end);
            }
            self.settle_work();
            if let Some(page) = self.finished.take() {
                self.before = self.work();
                self.page_work = 0;
                self.page_decoding = 0;
                return Progress::Page(page);
            }
        }
    }

    /// The program is over: what was drawn since the last page is one more, for many files have no `showpage`.
    fn end(&mut self, end: End) -> Progress {
        self.frames.clear();
        self.ended = Some(end);
        if self.graphics.page.has_marks()
            && let Ok(page) = self.graphics.finish(false)
        {
            return Progress::Page(page);
        }
        Progress::End(end)
    }

    /// Which allowance it is that is used up.
    pub(crate) fn used_up(&self) -> End {
        if self.work() >= self.allowance { End::DocumentWork } else { End::PageWork }
    }

    /// Units that may still be spent on this page.
    pub(crate) fn work_left(&self) -> u64 {
        let document = self.allowance.saturating_sub(self.work());
        PAGE_WORK.saturating_sub(self.page_work).min(document)
    }

    fn settle_work(&mut self) {
        let work = self.memory.take_work().saturating_add(std::mem::take(&mut self.files.work));
        self.page_work = self.page_work.saturating_add(work).saturating_add(STEP);
        // Samples that never came are written all the same.
        let padded = self.graphics.page.take_padded() / 8;
        self.page_work = self.page_work.saturating_add(padded);
        let decoding = std::mem::take(&mut self.files.decoding);
        self.page_decoding = self.page_decoding.saturating_add(decoding);
    }

    /// Notes `units` that were spent, where nothing can be refused any more.
    pub(crate) fn owe(&mut self, units: usize) {
        self.page_work = self.page_work.saturating_add(u64::try_from(units).unwrap_or(u64::MAX));
    }

    /// Charges `units` before they are spent.
    pub(crate) fn charge(&mut self, units: u64) -> Done {
        self.page_work = self.page_work.saturating_add(units);
        if self.work_left() == 0 { Err(Halt::End(self.used_up())) } else { Ok(()) }
    }

    /// Makes a page of what was drawn, which goes on on the next if it `stays`: the run stops after this step.
    pub(crate) fn page_ready(&mut self, stays: bool) -> Done {
        let page = self.graphics.finish(stays).map_err(|_full| Halt::End(End::PageFull))?;
        self.finished = Some(page);
        Ok(())
    }

    // --- one step ---

    fn step(&mut self) -> Done {
        let Some(frame) = self.frames.last_mut() else { return Ok(()) };
        match frame {
            Frame::Procedure { part, next } => {
                let (part, at) = (*part, *next);
                *next = at.saturating_add(1);
                let Some(object) = self.memory.item(part, at) else {
                    self.frames.pop();
                    return Ok(());
                };
                // The last item takes the procedure's place, so that one may end by calling itself for ever.
                if at.saturating_add(1) >= part.len() {
                    self.frames.pop();
                }
                self.meet(object)
            }
            Frame::File { .. } => self.read_word(),
            Frame::One(object) => {
                let object = *object;
                self.frames.pop();
                self.execute(object)
            }
            Frame::Stopped => {
                self.frames.pop();
                Ok(self.operands.push(Object::Bool(false))?)
            }
            Frame::Again(op) => {
                let op = *op;
                self.frames.pop();
                self.operate(op)
            }
            Frame::Show(_) => match self.frames.pop() {
                Some(Frame::Show(showing)) => ops::show::step(self, showing),
                _ => Ok(()),
            },
            Frame::Curve(_) => match self.frames.pop() {
                Some(Frame::Curve(curving)) => ops::transfer::step(self, curving),
                _ => Ok(()),
            },
            Frame::Ink(_) => match self.frames.pop() {
                Some(Frame::Ink(inking)) => ops::image::ink(self, inking),
                _ => Ok(()),
            },
            Frame::Image(_) => {
                let Some(Frame::Image(imaging)) = self.frames.pop() else { return Ok(()) };
                match ops::image::step(self, imaging) {
                    Err(Halt::Ask(file, procedure)) => self.ask(file, procedure),
                    outcome => outcome,
                }
            }
            Frame::Built { .. } => {
                self.frames.pop();
                ops::show::built(self)
            }
            Frame::Tile { number, .. } => {
                let number = *number;
                self.frames.pop();
                ops::colour::end_pattern(self, number)
            }
            Frame::Give(id) => {
                let id = *id;
                self.frames.pop();
                self.give(id)
            }
            Frame::Repeat { .. }
            | Frame::Loop { .. }
            | Frame::CountInt { .. }
            | Frame::CountReal { .. }
            | Frame::Walk(_)
            | Frame::Each { .. } => self.go_round(),
        }
    }

    /// The next turn of the loop on top, or its end.
    fn go_round(&mut self) -> Done {
        let Some(frame) = self.frames.last_mut() else { return Ok(()) };
        let (body, first) = match frame {
            Frame::Repeat { left: 0, .. } => {
                self.frames.pop();
                return Ok(());
            }
            Frame::Repeat { left, body } => {
                *left = left.saturating_sub(1);
                (*body, None)
            }
            Frame::Loop { body } => (*body, None),
            Frame::CountInt { next, step, limit, body } => {
                let past = if *step >= 0 { *next > *limit } else { *next < *limit };
                if past {
                    self.frames.pop();
                    return Ok(());
                }
                let value = Object::Int(i32::try_from(*next).unwrap_or(i32::MAX));
                *next = next.saturating_add(*step);
                (*body, Some(value))
            }
            Frame::CountReal { next, step, limit, body } => {
                let past = if *step >= 0.0 { *next > *limit } else { *next < *limit };
                if past || next.is_nan() {
                    self.frames.pop();
                    return Ok(());
                }
                let value = Object::Real(*next);
                *next += *step;
                (*body, Some(value))
            }
            Frame::Each { .. } => return self.next_each(),
            Frame::Walk(walk) => {
                let Some((points, body)) = ops::path::next_piece(walk) else {
                    self.frames.pop();
                    return Ok(());
                };
                for v in points {
                    self.operands.push(v)?;
                }
                (body, None)
            }
            _ => return Ok(()),
        };
        if let Some(first) = first {
            self.operands.push(first)?;
        }
        self.enter(body)
    }

    /// The next item of a `forall`.
    fn next_each(&mut self) -> Done {
        let Some(Frame::Each { of, next, body }) = self.frames.last_mut() else { return Ok(()) };
        let (of, at, body) = (*of, *next, *body);
        *next = at.saturating_add(1);
        let item = match of {
            Object::Array { part, .. } => self.memory.item(part, at).map(|v| (None, v)),
            Object::String { part, .. } => {
                let byte = part.part(at, 1).and_then(|one| self.memory.bytes(one).first());
                byte.map(|b| (None, Object::Int(i32::from(*b))))
            }
            Object::Dict { id, .. } => match self.memory.entry(id, at) {
                // An empty slot: a step without a turn.
                Some(None) => return Ok(()),
                Some(Some((key, value))) => Some((Some(key), value)),
                None => None,
            },
            _ => None,
        };
        let Some((key, value)) = item else {
            self.frames.pop();
            return Ok(());
        };
        if let Some(key) = key {
            self.operands.push(key)?;
        }
        self.operands.push(value)?;
        self.enter(body)
    }

    /// Meets an object in a procedure or a file: another procedure there is only pushed.
    fn meet(&mut self, object: Object) -> Done {
        if matches!(object, Object::Array { .. }) {
            Ok(self.operands.push(object)?)
        } else {
            self.execute(object)
        }
    }

    /// Executes `object`, whatever it is.
    pub(crate) fn execute(&mut self, object: Object) -> Done {
        match object {
            Object::Name { id, exec: true } => {
                let value = self.look_up(id).ok_or_else(|| self.undefined(id))?;
                match value {
                    Object::Operator(op) => self.operate(op),
                    // Not at once, for a name may stand for itself.
                    Object::Name { exec: true, .. } => self.push_frame(Frame::One(value)),
                    _ => self.execute_value(value),
                }
            }
            _ => self.execute_value(object),
        }
    }

    fn execute_value(&mut self, object: Object) -> Done {
        match object {
            Object::Operator(op) => self.operate(op),
            Object::Array { part, exec: true, access, .. } => {
                if access == crate::object::Access::None {
                    return Err(Error::InvalidAccess.into());
                }
                self.enter(part)
            }
            Object::String { part, exec: true, .. } => {
                let bytes = self.memory.bytes(part).to_vec();
                let id = self.files.of_bytes(bytes)?;
                self.push_frame(Frame::File { id, building: None })
            }
            Object::File { id, exec: true } => self.push_frame(Frame::File { id, building: None }),
            _ => Ok(self.operands.push(object)?),
        }
    }

    fn undefined(&mut self, name: NameId) -> Error {
        self.state.missing = Some(name);
        Error::Undefined
    }

    /// Begins a procedure.
    pub(crate) fn enter(&mut self, part: Part) -> Done {
        if part.is_empty() { Ok(()) } else { self.push_frame(Frame::Procedure { part, next: 0 }) }
    }

    pub(crate) fn push_frame(&mut self, frame: Frame) -> Done {
        if self.frames.len() >= MAX_FRAMES {
            return Err(Error::ExecStackOverflow.into());
        }
        self.frames.push(frame);
        Ok(())
    }

    /// The value of a name in the dictionaries open, the last one first.
    pub(crate) fn look_up(&mut self, name: NameId) -> Option<Object> {
        let key = Object::name(name);
        self.dicts.iter().rev().find_map(|dict| self.memory.get(*dict, key))
    }

    pub(crate) fn open_dict(&mut self, dict: DictId) -> Done {
        if self.dicts.len() >= MAX_DICTS {
            return Err(Error::DictStackOverflow.into());
        }
        self.dicts.push(dict);
        Ok(())
    }

    /// Calls operator `op`; what it took comes back if it fails.
    fn operate(&mut self, op: OpId) -> Done {
        let depth = self.operands.len();
        let outcome = ops::act(op)(self);
        match outcome {
            Ok(()) => Ok(()),
            // What it took is gone for good, or there would be no telling it.
            Err(Halt::Stop) => Err(Halt::Stop),
            Err(why) => {
                self.operands.undo(depth);
                self.state.command = Some(Object::Operator(op));
                if let Halt::Ask(file, procedure) = why {
                    self.push_frame(Frame::Again(op))?;
                    return self.ask(file, procedure);
                }
                Err(why)
            }
        }
    }

    /// Has `procedure` run, whose string is for `file`.
    fn ask(&mut self, file: FileId, procedure: Object) -> Done {
        self.push_frame(Frame::Give(file))?;
        self.execute_value(procedure.with_exec(true))
    }

    fn give(&mut self, id: FileId) -> Done {
        let Object::String { part, .. } = self.operands.pop()? else {
            return Err(Error::TypeCheck.into());
        };
        self.charge(u64::from(part.len()) / 8)?;
        let bytes = self.memory.bytes(part).to_vec();
        Ok(self.files.give(id, &bytes)?)
    }

    // --- words ---

    /// Reads the next word of the file on top, and executes what it makes.
    fn read_word(&mut self) -> Done {
        let Some(Frame::File { id, building }) = self.frames.last_mut() else { return Ok(()) };
        let id = *id;
        let mut open = building.take();
        let outcome = self.next_object(id, &mut open);
        // Nothing was pushed since: the frame is still on top.
        if let Some(Frame::File { building, .. }) = self.frames.last_mut() {
            *building = open;
        }
        match outcome {
            Ok(Some(object)) => self.meet(object),
            Ok(None) => Ok(()),
            Err(Halt::Ask(file, procedure)) => self.ask(file, procedure),
            Err(why) => {
                if let Some(Frame::File { building, .. }) = self.frames.last_mut() {
                    *building = None;
                }
                Err(why)
            }
        }
    }

    /// One word further in `id`: the object it completes, if it does; at the end the frame goes.
    fn next_object(
        &mut self,
        id: FileId,
        open: &mut Option<Box<Building>>,
    ) -> Result<Option<Object>, Halt> {
        match self.scan(id, open, false)? {
            Scanned::Object(object) => Ok(Some(object)),
            Scanned::Part => Ok(None),
            Scanned::End if open.is_some() => Err(Error::Syntax.into()),
            Scanned::End => {
                self.files.close(id);
                self.frames.pop();
                Ok(None)
            }
        }
    }

    /// Reads one word of `id`; `open` holds the procedures it is within. The space behind it is read too, unless
    /// `keeps_space`.
    pub(crate) fn scan(
        &mut self,
        id: FileId,
        open: &mut Option<Box<Building>>,
        keeps_space: bool,
    ) -> Result<Scanned, Halt> {
        loop {
            let ended = self.files.has_ended(id);
            let (used, made) = match lexer::next(self.files.window(id), ended) {
                Ok(Ahead::Word(word, used)) => {
                    let global = self.state.global;
                    (used, Made::of(word, &mut self.memory, global)?)
                }
                Ok(Ahead::Nothing(_)) if ended => return Ok(Scanned::End),
                Ok(Ahead::Nothing(used) | Ahead::Cut(used)) => {
                    // A word that is cut is read again from its beginning when there is more of it, and that may be a byte.
                    let again = self.files.window(id).len().saturating_mul(4);
                    self.charge(u64::try_from(again).unwrap_or(u64::MAX))?;
                    self.files.consume(id, used);
                    match self.files.more(id)? {
                        // That may go on for long: it is a step of its own.
                        More::Some => return Ok(Scanned::Part),
                        More::None => continue,
                        More::Ask(file, procedure) => return Err(Halt::Ask(file, procedure)),
                    }
                }
                Err(why) => {
                    // Past the byte that cannot be read, or the program would meet it for ever.
                    self.files.consume(id, 1);
                    return Err(why.into());
                }
            };
            self.files.consume(id, used);
            if !keeps_space
                && let Made::Object(
                    Object::Name { exec: true, .. } | Object::Int(_) | Object::Real(_),
                ) = made
            {
                // One byte of space behind a word belongs to it, and both of a line's end (§3.2.2).
                let space = match self.files.window(id) {
                    [b'\r', b'\n', ..] => 2,
                    [b, ..] if lexer::is_space(*b) => 1,
                    _ => 0,
                };
                self.files.consume(id, space);
            }
            return self.build(&made, open);
        }
    }

    fn build(&mut self, made: &Made, open: &mut Option<Box<Building>>) -> Result<Scanned, Halt> {
        let object = match made {
            Made::Open => {
                let all = &self.shelf;
                let building = open.get_or_insert_with(|| {
                    Box::new(Building { held: all.share(), ..Building::default() })
                });
                if building.starts.len() >= MAX_BRACES {
                    return Err(Error::LimitCheck.into());
                }
                building.starts.push(building.items.len());
                return Ok(Scanned::Part);
            }
            Made::Close => {
                let building = open.as_mut().ok_or(Error::Syntax)?;
                let start = building.starts.pop().ok_or(Error::Syntax)?;
                let items = building.items.get(start..).unwrap_or_default();
                let part = self.memory.array(items, self.state.global)?;
                building.items.truncate(start);
                let packed = self.state.packing;
                if building.starts.is_empty() {
                    *open = None;
                }
                Object::procedure(part).packed(packed)
            }
            Made::Immediate(name) => self.look_up(*name).ok_or_else(|| self.undefined(*name))?,
            Made::Object(object) => *object,
        };
        match open {
            Some(building) => {
                if building.items.len() >= MAX_OPERANDS.saturating_mul(10) {
                    return Err(Error::LimitCheck.into());
                }
                // Every so often it is noted how much they are.
                if building.items.len().is_multiple_of(NOTED) {
                    let items = building.items.len().saturating_add(NOTED);
                    building.held.set(items.saturating_mul(size_of::<Object>()))?;
                }
                building.items.push(object);
                Ok(Scanned::Part)
            }
            None => Ok(Scanned::Object(object)),
        }
    }

    // --- errors ---

    /// Tells the program what went wrong; or why it ends, if nobody there listens.
    fn halted(&mut self, why: Halt) -> Option<End> {
        match why {
            Halt::End(end) => Some(end),
            Halt::Stop => self.stop(),
            // Only `operate` and `read_word` meet it, and see to it.
            Halt::Ask(..) => None,
            Halt::Error(error) => match self.report(error) {
                Ok(()) => None,
                // Not even that could be done: as if the handler had said `stop`.
                Err(Halt::End(end)) => Some(end),
                Err(_) => self.stop(),
            },
        }
    }

    /// Notes `error` in `$error`, and calls its procedure in `errordict` (§3.11.2).
    fn report(&mut self, error: Error) -> Done {
        self.last_error = Some(error);
        if error == Error::StackOverflow {
            // Room for what follows.
            self.operands.drop(MAX_OPERANDS / 2);
        }
        let command = self
            .state
            .command
            .take()
            .or(self.state.missing.map(Object::name))
            .unwrap_or(Object::Null);
        self.state.missing = None;
        let name = Object::name(self.memory.name(error.name().as_bytes())?);
        for (key, value) in
            [("newerror", Object::Bool(true)), ("errorname", name), ("command", command)]
        {
            let key = Object::name(self.memory.name(key.as_bytes())?);
            self.memory.put(self.state.error_info, key, value)?;
        }
        self.operands.push(command)?;
        let handler = self.memory.get(self.state.error_dict, name).ok_or(Halt::Stop)?;
        self.execute_value(handler)
    }

    /// Goes back to the last `stopped`; the end, if there is none.
    fn stop(&mut self) -> Option<End> {
        while let Some(frame) = self.frames.pop() {
            if matches!(frame, Frame::Built { .. }) {
                self.graphics.abandon();
            }
            if matches!(frame, Frame::Curve(_)) {
                self.graphics.curve_asked = false;
            }
            if matches!(frame, Frame::Tile { .. }) {
                self.graphics.page.end_glyph();
                self.graphics.restore();
            }
            if matches!(frame, Frame::Image(_)) {
                self.graphics.page.end_image();
            }
            if matches!(frame, Frame::Stopped) {
                return match self.operands.push(Object::Bool(true)) {
                    Ok(()) => None,
                    Err(why) => Some(End::Error(why)),
                };
            }
        }
        Some(self.last_error.map_or(End::Finished, End::Error))
    }
}

/// What a word makes.
enum Made {
    Object(Object),
    Immediate(NameId),
    Open,
    Close,
}

impl Made {
    fn of(word: Word<'_>, memory: &mut Memory, global: bool) -> Result<Self, Error> {
        Ok(match word {
            Word::Open => Self::Open,
            Word::Close => Self::Close,
            Word::Immediate(name) => Self::Immediate(memory.name(name)?),
            Word::Literal(name) => Self::Object(Object::name(memory.name(name)?)),
            Word::String(text) => Self::Object(Object::string(memory.string(&text, global)?)),
            Word::Plain(text) => Self::Object(match number::parse(text) {
                Some(number) => number,
                None => Object::Name { id: memory.name(text)?, exec: true },
            }),
        })
    }
}

/// How a word was read.
pub(crate) enum Scanned {
    /// It is an object, or completes one.
    Object(Object),
    /// It belongs to a procedure that is not complete yet.
    Part,
    End,
}
