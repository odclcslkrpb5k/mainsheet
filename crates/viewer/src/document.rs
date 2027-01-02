//! A document as the viewer holds it: its sealed bytes, the framebuffer, and the helper that
//! renders it, started again after a fault, a few times at most. A page whose render ended a
//! helper is poisoned: it is never asked for again, and shows a placeholder.
//!
//! A document that is a program is run by a second one, [`Making`], which makes its pages one after another, each a
//! document of one page for the helper: it is started anew for the page that is asked about, and there is never more
//! than one, for all draw into the same framebuffer.

use std::collections::BTreeMap;
use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use mainsheet_ipc::run::Allowance;
use mainsheet_ipc::{
    Failure, LETTERS, LayerState, MAX_NEEDLE, MAX_SELECTED, ORDINARY_LETTERS, Piece, Refusal,
    Reply, Request, Spot, Unit, feature_names,
};
use paranoid_sandbox::memfd;

use crate::ask::Password;
use crate::clock;
use crate::counting::Counting;
use crate::helper::{Deadlines, Fault, Helper, Spec, Started, sanitize};
use crate::runner::Making;
use crate::view::FRAMEBUFFER_SIDE;

/// Helpers started after the first, per document. Each fault poisons the page that caused it,
/// so a document gets this many before every page left is shown as a placeholder.
const MAX_RESPAWNS: u32 = 3;

/// What a page says after that.
const TOO_OFTEN: &str = "the render helper failed too often";

/// Bytes per framebuffer pixel (BGRX).
const BYTES_PER_PIXEL: usize = 4;

/// A Letter page in points: the size shown for a page whose size cannot be had.
const FALLBACK_PAGE: (f64, f64) = (612.0, 792.0);

/// And that of a book, before its first is there (docs/plan-epub.md D1).
const BOOK_PAGE: (f64, f64) = (432.0, 648.0);

/// Why the document could not be shown at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The helper ran as it should and refused the document.
    Refused(Refusal),
    /// It is no document of the format of this name.
    Another(&'static str),
    /// The helper failed while opening it.
    Fault(Fault),
    /// The viewer could not set up (memory files).
    Setup(String),
    /// It needs a password, and the user was asked and gave none.
    NotGiven,
    /// It needs a password, and nobody could be asked for it.
    CannotAsk(String),
    /// The program that makes the pages ended before the first; why.
    NoPages(String),
}

/// Why there is nothing to show.
#[derive(Debug)]
pub(crate) enum Ended {
    /// It is a book, for the viewer for books.
    Book,
    /// What is said of it.
    Said(String),
}

impl From<String> for Ended {
    fn from(said: String) -> Self {
        Self::Said(said)
    }
}

impl Ended {
    /// Why a document could not be opened; its name stands before that, if it is given.
    pub(crate) fn of(why: &OpenError, name: Option<&str>) -> Self {
        match name {
            _ if *why == OpenError::Refused(Refusal::Book) => Self::Book,
            Some(name) => Self::Said(format!("{name}: {why}")),
            None => Self::Said(why.to_string()),
        }
    }
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Book => OpenError::Refused(Refusal::Book).fmt(f),
            Self::Said(said) => f.write_str(said),
        }
    }
}

/// What one more piece of an answer may take: all of them together have until `by`.
fn left(by: clock::Instant, most: Duration) -> Duration {
    let left = clock::remaining_ms(by).and_then(|left| u64::try_from(left).ok());
    Duration::from_millis(left.unwrap_or(0)).min(most)
}

/// The article before the name of a format, as it is spoken: "an XPS file", "a PDF file".
pub(crate) fn article(format: &str) -> &'static str {
    if format.starts_with(['E', 'X']) { "an" } else { "a" }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(Refusal::NotThisFormat) => f.write_str("this is another kind of file"),
            Self::Another(format) => write!(f, "this is not {} {format} file", article(format)),
            Self::Refused(Refusal::Ambiguous) => {
                f.write_str("the file could be read as another document too, and is not shown")
            }
            Self::Refused(Refusal::Book) => {
                f.write_str("this is a book (EPUB), which this version cannot show")
            }
            Self::Refused(Refusal::Unreadable) => f.write_str("the file is damaged beyond repair"),
            Self::Refused(Refusal::NoPages) => f.write_str("the document has no pages"),
            Self::Refused(Refusal::Locked) => f.write_str("the document needs a password"),
            Self::Refused(Refusal::UnknownEncryption) => {
                f.write_str("the document is encrypted in a way this viewer does not know")
            }
            Self::Fault(fault) => write!(f, "{fault}"),
            Self::Setup(e) => write!(f, "cannot set up: {e}"),
            Self::NotGiven => f.write_str("no password was given"),
            Self::CannotAsk(why) => write!(f, "the document needs a password; {why}"),
            Self::NoPages(why) => write!(f, "there is no page to show: {why}"),
        }
    }
}

/// How a page render ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// In the framebuffer: `width × height` pixels; `features` names what is not drawn yet.
    Rendered { width: u32, height: u32, features: Vec<&'static str> },
    /// The helper answered that it cannot render this.
    Failed(Failure),
    /// The page ended a helper (now or before); the reason.
    Poisoned(String),
    /// The program that makes the pages has not come to this one.
    NotYet,
}

/// Where a link leads.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// To a page of the document, and how far down it as shown, in points.
    Page { page: u32, top: f64 },
    /// To an address that may be opened, exactly as it would be ([`crate::address`]).
    Address(String),
    /// To something that is not followed.
    Elsewhere,
}

/// Entries of an outline that are asked for, and the levels they may have: as many as the helper reads.
const MAX_ENTRIES: u32 = 1 << 14;
const MAX_DEPTH: u32 = 32;

/// The characters of an entry's title that are shown.
const MAX_TITLE: usize = 200;

/// An entry of the document's outline.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// How deep it lies: 0 for the first level.
    pub depth: u32,
    /// Safe to show: see [`sanitize`].
    pub title: String,
    /// The page it leads to, and how far down that as shown, in points.
    pub place: Option<(u32, f64)>,
}

/// Lines of the list of layers that are asked for: as many as the helper lists.
const MAX_LAYERS: u32 = 1 << 12;

/// A line of the list of the document's layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    /// How deep it lies: 0 for the first level.
    pub depth: u32,
    /// Safe to show: see [`sanitize`].
    pub name: String,
    pub state: LayerState,
}

/// A part of a page: its least x and y, then its greatest, in points from the top left as shown.
pub type Bounds = [f64; 4];

/// A part of a page's text: where it is, and how many bytes it says.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub boxes: Vec<Bounds>,
    pub len: u32,
    /// What was selected, to be asked about again.
    from: (f64, f64),
    to: (f64, f64),
    unit: Unit,
}

/// A helper on its way up, while the viewer connects to the display.
#[derive(Debug)]
pub(crate) struct Pending {
    spec: Spec,
    sealed: OwnedFd,
    framebuffer: OwnedFd,
    reader: Reader,
}

/// Who reads the document: the render helper, or the program that makes pages for it.
#[derive(Debug)]
enum Reader {
    Helper(Helper),
    Runner(Making),
}

/// An open document.
#[derive(Debug)]
pub struct Document {
    spec: Spec,
    /// What opened it, for a helper that has to start over.
    password: Password,
    /// The file as it was opened.
    original: OwnedFd,
    /// For a document that is run: the page that the helper has, a document of its own.
    drawn: Option<OwnedFd>,
    framebuffer: OwnedFd,
    helper: Option<Helper>,
    /// For a document that is run: its pages, and the one the helper has.
    making: Option<Making>,
    /// For a document whose pages are counted: how many there are so far.
    counting: Option<Counting>,
    /// Of a book: how large its letters are shown, by steps of [`LETTERS`], and whether its pages are light on dark.
    look: Option<(u32, bool)>,
    loaded: Option<u32>,
    respawns: u32,
    /// The last helper was ended for want of memory: the next one is not counted among those.
    is_replaced: bool,
    /// What was last to be found.
    needle: Vec<u8>,
    pages: u32,
    pub repaired: bool,
    pub encrypted: bool,
    poisoned: BTreeMap<u32, String>,
    sizes: BTreeMap<u32, (f64, f64)>,
    /// The layers that were switched, one after another, by their line and whether they show: a helper that
    /// has to start over is told again.
    switched: Vec<(u32, bool)>,
    /// The address last asked for, by its page and link: a pointer moving over a link asks often.
    address: Option<((u32, u32), Link)>,
    next_id: u32,
}

/// A length in points as thousandths, within what a message can say.
fn milli(points: f64) -> u32 {
    let scaled = (points * 1000.0).round().clamp(0.0, f64::from(u32::MAX));
    if scaled.is_nan() {
        return 0;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped above to 0..=u32::MAX"
    )]
    let v = scaled as u32;
    v
}

/// The framebuffer's size in bytes.
#[must_use]
pub(crate) fn framebuffer_len() -> usize {
    let side = usize::try_from(FRAMEBUFFER_SIDE).unwrap_or(0);
    side.saturating_mul(side).saturating_mul(BYTES_PER_PIXEL)
}

/// Seals `bytes` into a memfd, makes the framebuffer, and starts a helper.
///
/// # Errors
/// [`OpenError::Setup`] or [`OpenError::Fault`].
pub(crate) fn start(spec: Spec, bytes: &[u8]) -> Result<Pending, OpenError> {
    let setup = |e: memfd::Error| OpenError::Setup(e.to_string());
    let document = memfd::create_sealed(b"mainsheet-document\0", bytes).map_err(setup)?;
    let framebuffer =
        memfd::create_framebuffer(b"mainsheet-framebuffer\0", framebuffer_len()).map_err(setup)?;
    let reader = match &spec.runner {
        Some(runner) => Making::start(runner, &document, spec.deadlines).map(Reader::Runner),
        None => Helper::spawn(&spec, document.as_fd(), framebuffer.as_fd()).map(Reader::Helper),
    };
    let reader = reader.map_err(OpenError::Fault)?;
    Ok(Pending { spec, sealed: document, framebuffer, reader })
}

/// Asks the user for a password: told whether one was tried already, gives one, or `None` when the
/// user would rather not.
pub(crate) type Asking<'a> = &'a mut dyn FnMut(bool) -> Result<Option<Password>, String>;

impl Pending {
    /// Waits for the helper to lock down and open the document. One that needs a password is refused.
    ///
    /// # Errors
    /// [`OpenError::Refused`] or [`OpenError::Fault`].
    pub(crate) fn finish(self) -> Result<Document, OpenError> {
        self.finish_with(None)
    }

    /// [`Pending::finish`], but `ask` is asked for a password as often as the document needs one, and a
    /// new helper started with each: one that has read the document is not told anything more.
    ///
    /// # Errors
    /// As [`Pending::finish`], and [`OpenError::NotGiven`] or [`OpenError::CannotAsk`].
    pub(crate) fn finish_with(self, mut ask: Option<Asking<'_>>) -> Result<Document, OpenError> {
        let Self { spec, sealed, framebuffer, reader } = self;
        let mut helper = match reader {
            Reader::Helper(helper) => helper,
            Reader::Runner(making) => {
                return Document::run(spec, sealed, framebuffer, making, ask.is_some());
            }
        };
        let mut password = Password::default();
        let mut again = false;
        loop {
            let Deadlines { ready, open, .. } = spec.deadlines;
            let why = match helper.open(password.bytes(), ready, open) {
                Ok(Started::Opened { helper, pages, repaired, encrypted, grows, letters }) => {
                    return Ok(Document {
                        counting: (grows || letters).then(Counting::new),
                        look: letters.then_some((ORDINARY_LETTERS, false)),
                        password,
                        helper: Some(helper),
                        pages,
                        repaired,
                        encrypted,
                        ..Document::new(spec, sealed, framebuffer)
                    });
                }
                Ok(Started::Refused(why)) => why,
                Err(fault) => return Err(OpenError::Fault(fault)),
            };
            if why == Refusal::NotThisFormat {
                return Err(OpenError::Another(spec.format));
            }
            let (Refusal::Locked, Some(ask)) = (why, ask.as_mut()) else {
                return Err(OpenError::Refused(why));
            };
            password = ask(again).map_err(OpenError::CannotAsk)?.ok_or(OpenError::NotGiven)?;
            again = true;
            helper = Helper::spawn(&spec, sealed.as_fd(), framebuffer.as_fd())
                .map_err(OpenError::Fault)?;
        }
    }
}

impl Document {
    /// One that nothing is known of yet.
    fn new(spec: Spec, sealed: OwnedFd, framebuffer: OwnedFd) -> Self {
        Self {
            spec,
            password: Password::default(),
            original: sealed,
            drawn: None,
            framebuffer,
            helper: None,
            making: None,
            counting: None,
            look: None,
            loaded: None,
            respawns: 0,
            is_replaced: false,
            needle: Vec::new(),
            pages: 0,
            repaired: false,
            encrypted: false,
            poisoned: BTreeMap::new(),
            sizes: BTreeMap::new(),
            switched: Vec::new(),
            address: None,
            next_id: 0,
        }
    }

    /// One whose pages `making` makes: for a reader, or only for a moment.
    fn run(
        spec: Spec,
        sealed: OwnedFd,
        framebuffer: OwnedFd,
        mut making: Making,
        is_read: bool,
    ) -> Result<Self, OpenError> {
        let allowance = if is_read { Allowance::Reading } else { Allowance::Brief };
        making.begin(allowance).map_err(OpenError::Fault)?;
        Ok(Self { making: Some(making), ..Self::new(spec, sealed, framebuffer) })
    }

    /// The pages there are; of a program, those it has made so far.
    #[must_use]
    pub fn pages(&self) -> u32 {
        let made = self.making.as_ref().map(|m| u32::try_from(m.pages().len()).unwrap_or(u32::MAX));
        made.or_else(|| self.counting.as_ref().map(Counting::pages)).unwrap_or(self.pages)
    }

    /// Whether there may be more pages than [`Document::pages`] says.
    pub(crate) fn is_growing(&self) -> bool {
        self.making.as_ref().is_some_and(Making::is_growing)
            || self.counting.as_ref().is_some_and(Counting::is_growing)
    }

    /// Whether more pages take work that is only done for who wants them: those that a program makes. (Counting is cheap, and is done to
    /// the end.)
    pub(crate) fn is_made(&self) -> bool {
        self.making.is_some()
    }

    /// Has a program run on until there are `pages`.
    pub(crate) fn want(&mut self, pages: usize) {
        if let Some(making) = self.making.as_mut() {
            making.want(pages);
        }
    }

    /// Takes the pages that were made or counted meanwhile, and has it go on; never waits. Whether there are more, or the end.
    pub(crate) fn advance(&mut self) -> bool {
        if let Some(making) = self.making.as_mut() {
            return making.advance();
        }
        let has_news = self.count(None);
        if has_news {
            // On to the next one at once: nothing else would wake the viewer for it.
            self.count(None);
        }
        has_news
    }

    /// Where the answer about more pages comes from, and how long that may still take, in milliseconds; both below zero if none is
    /// awaited.
    pub(crate) fn awaited(&self) -> (std::os::fd::RawFd, i32) {
        if let Some(making) = &self.making {
            return (making.fd(), making.patience());
        }
        let counting = self.counting.as_ref().filter(|counting| counting.due().is_some());
        let helper = self.helper.as_ref();
        counting
            .zip(helper)
            .map_or((-1, -1), |(counting, helper)| (helper.fd(), counting.patience()))
    }

    /// Has the next chapter counted, and takes the answer once it is there, or waits for it until `by`. Whether anything has changed.
    fn count(&mut self, by: Option<clock::Instant>) -> bool {
        let Some(counting) = self.counting.as_ref().filter(|c| c.is_growing()) else {
            return false;
        };
        let chapter = counting.next();
        let Some(due) = counting.due() else {
            let begun = self.helper().and_then(|helper| {
                helper.begin(Request::Count { chapter }).map_err(|fault| fault.to_string())
            });
            let due = clock::after(self.spec.deadlines.render);
            let Some(counting) = self.counting.as_mut() else { return false };
            match begun {
                Ok(()) => counting.asked(due),
                // (One that cannot be started, or is gone before it was asked, is not this chapter's doing.)
                Err(why) => {
                    counting.stop(Some(why));
                    self.lost();
                }
            }
            return !self.is_growing();
        };
        let Some(helper) = self.helper.as_mut() else { return false };
        let is_late = clock::remaining_ms(due).is_none();
        let heard = helper.hear(by.map(|by| by.min(due)));
        let fault = match heard {
            Ok(None) if is_late => helper.kill(Fault::Deadline),
            Ok(None) => return false,
            Err(Fault::Deadline) if !is_late && by.is_some_and(|by| by < due) => return false,
            Ok(Some(Reply::Failed { id, why: Failure::OutOfMemory })) if id == chapter => {
                // What was read before may have left too little: a fresh one is asked, once.
                if let Some(helper) = self.helper.take() {
                    helper.quit();
                }
                self.is_replaced = true;
                if self.counting.as_mut().is_some_and(Counting::retry) {
                    return false;
                }
                self.lose_chapter("there is too little memory for this chapter".to_owned());
                return true;
            }
            Ok(Some(reply)) => {
                let is_right = self.counting.as_mut().is_some_and(|counting| counting.take(reply));
                if is_right {
                    return true;
                }
                helper.kill(Fault::Protocol(format!("{reply:?} for a count")))
            }
            Err(fault) => fault,
        };
        self.lost();
        self.lose_chapter(fault.to_string());
        true
    }

    /// The chapter that was to be counted cannot be: its one page says why.
    fn lose_chapter(&mut self, why: String) {
        if let Some(page) = self.counting.as_mut().map(Counting::lose) {
            self.poison(page, why);
        }
    }

    /// Waits for the answer about a chapter, if one is awaited: the helper answers one question at a time. But somebody waits now: one that
    /// takes long is left for later, once, and then it is lost.
    fn hear_count(&mut self) {
        /// What a key may have to wait for it. Of 121 books no chapter takes half as long.
        const PATIENCE: Duration = Duration::from_secs(1);
        let by = clock::after(PATIENCE);
        while self.counting.as_ref().and_then(Counting::due).is_some() {
            self.count(Some(by));
            if clock::remaining_ms(by).is_some() {
                continue;
            }
            if self.counting.as_ref().and_then(Counting::due).is_none() {
                return;
            }
            let why = self.helper.as_mut().map(|helper| helper.kill(Fault::Deadline).to_string());
            self.helper = None;
            if self.counting.as_mut().is_some_and(Counting::retry) {
                // (That is nobody's fault yet, and counts as none.)
                self.is_replaced = true;
            } else {
                self.lose_chapter(why.unwrap_or_default());
            }
        }
    }

    /// Has a program run until there are `pages`, or to its end if there never are, or until `by`.
    ///
    /// # Errors
    /// [`OpenError::NoPages`] if it has ended without any.
    pub(crate) fn make(
        &mut self,
        pages: usize,
        by: Option<clock::Instant>,
    ) -> Result<(), OpenError> {
        let Some(making) = self.making.as_mut() else {
            let enough = u32::try_from(pages).unwrap_or(u32::MAX);
            while self.is_growing() && self.pages() < enough {
                let late = by.is_some_and(|by| clock::remaining_ms(by).is_none());
                if late {
                    break;
                }
                let due = self.counting.as_ref().and_then(Counting::due);
                self.count(by.or(due));
            }
            return Ok(());
        };
        making.want(pages);
        making.wait(by);
        if making.pages().is_empty() && !making.is_growing() {
            let why = making.trouble().unwrap_or("the program draws none");
            return Err(OpenError::NoPages(why.to_owned()));
        }
        Ok(())
    }

    /// Why there are no more pages, if something went wrong.
    pub(crate) fn trouble(&self) -> Option<&str> {
        let made = self.making.as_ref().and_then(Making::trouble);
        made.or_else(|| self.counting.as_ref().and_then(Counting::trouble))
    }

    /// Whether `page` may come yet: there is nothing to ask about it, and nothing wrong with it.
    fn is_to_come(&self, page: u32) -> bool {
        (self.making.is_some() || self.is_growing()) && page >= self.pages()
    }

    /// The number of `page` in what the helper has: that is a document of one page, if pages are made.
    fn within(&self, page: u32) -> u32 {
        if self.making.is_some() { 0 } else { page }
    }

    /// Has the helper be one that has `page`, if pages are made: another one is ended first.
    fn load(&mut self, page: u32) -> Result<(), String> {
        let Some(making) = &self.making else { return Ok(()) };
        if self.loaded == Some(page) && self.helper.is_some() {
            return Ok(());
        }
        if let Some(helper) = self.helper.take() {
            helper.quit();
        }
        self.loaded = None;
        if self.respawns >= MAX_RESPAWNS {
            return Err(TOO_OFTEN.to_owned());
        }
        let bytes = usize::try_from(page).ok().and_then(|page| making.pages().get(page));
        let bytes = bytes.ok_or("the program has not made this page")?;
        let made = memfd::create_sealed(b"mainsheet-page\0", bytes);
        self.drawn = Some(made.map_err(|e| e.to_string())?);
        let started = Helper::spawn(&self.spec, self.given(), self.framebuffer.as_fd());
        let Deadlines { ready, open, .. } = self.spec.deadlines;
        match started.and_then(|helper| helper.open(&[], ready, open)) {
            // What the page writer makes is a sound PDF of one page: anything else is not from there.
            Ok(Started::Opened {
                helper,
                pages: 1,
                repaired: false,
                encrypted: false,
                grows: false,
                letters: false,
            }) => {
                self.helper = Some(helper);
                self.loaded = Some(page);
                Ok(())
            }
            Ok(Started::Opened { helper, .. }) => {
                helper.quit();
                Err("the page is not as pages are made".to_owned())
            }
            Ok(Started::Refused(_)) => Err("the render helper refused the page".to_owned()),
            Err(fault) => {
                self.respawns = self.respawns.saturating_add(1);
                Err(fault.to_string())
            }
        }
    }

    #[must_use]
    pub fn respawns(&self) -> u32 {
        self.respawns
    }

    /// A duplicate of the framebuffer's descriptor, for the display.
    ///
    /// # Errors
    /// The kernel's error.
    pub fn framebuffer(&self) -> std::io::Result<OwnedFd> {
        self.framebuffer.try_clone()
    }

    /// A helper to ask, starting one if the last ended; `None` once the respawns are spent or
    /// a new one fails to start (the reason is returned).
    fn helper(&mut self) -> Result<&mut Helper, String> {
        // Of a page that is made, the helper is started by `load`.
        if self.helper.is_none() && self.making.is_none() {
            if !std::mem::take(&mut self.is_replaced) {
                if self.respawns >= MAX_RESPAWNS {
                    return Err(TOO_OFTEN.to_owned());
                }
                self.respawns = self.respawns.saturating_add(1);
            }
            let started = Helper::spawn(&self.spec, self.given(), self.framebuffer.as_fd())
                .and_then(|h| {
                    let d = self.spec.deadlines;
                    h.open(self.password.bytes(), d.ready, d.open)
                });
            match started {
                Ok(Started::Opened { mut helper, pages, letters, .. }) => {
                    let is_same = letters == self.look.is_some() && pages == self.pages;
                    if !is_same {
                        helper.quit();
                        return Err(
                            "the render helper changed its mind about the page count".to_owned()
                        );
                    }
                    if let Some((step, _)) = self.look.filter(|look| look.0 != ORDINARY_LETTERS) {
                        let told = helper.tell(Request::Letters { step });
                        told.map_err(|fault| fault.to_string())?;
                    }
                    self.tell_counts(&mut helper)?;
                    if self.is_dark() {
                        let told = helper.tell(Request::Dark { is_dark: true });
                        told.map_err(|fault| fault.to_string())?;
                    }
                    for &(line, shown) in &self.switched {
                        let by = clock::after(self.spec.deadlines.geometry);
                        let told = helper.ask(Request::Switch { line, shown }, by);
                        told.map_err(|fault| fault.to_string())?;
                    }
                    self.helper = Some(helper);
                }
                Ok(Started::Refused(_)) => {
                    return Err("the render helper refused the document".to_owned());
                }
                Err(fault) => return Err(fault.to_string()),
            }
        }
        self.helper.as_mut().ok_or_else(|| "no render helper".to_owned())
    }

    /// Whether its pages are shown light on dark.
    pub(crate) fn is_dark(&self) -> bool {
        self.look.is_some_and(|(_, is_dark)| is_dark)
    }

    /// Shows its pages light on dark from now on, or not.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub(crate) fn darken(&mut self, is_dark: bool) -> Result<(), String> {
        let Some((step, _)) = self.look else {
            return Err("only books have dark pages".to_owned());
        };
        // (One that is started for it is told by that what it was before, and then this.)
        self.tell(Request::Dark { is_dark })?;
        self.look = Some((step, is_dark));
        Ok(())
    }

    /// How large the letters are shown, in percent, if that can be changed.
    pub(crate) fn letters(&self) -> Option<(u32, u32)> {
        let (step, _) = self.look?;
        Some((step, *LETTERS.get(usize::try_from(step).ok()?)?))
    }

    /// Shows the letters by this step of [`LETTERS`], and says which page `page` is then. All pages are counted again: until the one that shows
    /// is, or until `by`.
    ///
    /// # Errors
    /// Why it cannot be done.
    pub(crate) fn enlarge(
        &mut self,
        step: u32,
        page: u32,
        by: clock::Instant,
    ) -> Result<u32, String> {
        let last = u32::try_from(LETTERS.len()).unwrap_or(0);
        let Some((_, is_dark)) = self.look.filter(|_| step < last) else {
            return Err("the letters of this document have no such size".to_owned());
        };
        let quick = self.spec.deadlines.render;
        // (Of a page that cannot be read the place is not known: the book is shown from its beginning.)
        let place = match self.ask_of(Request::PlaceOf { page }, quick) {
            Ok(Reply::PlaceIs { chapter, at }) => Some((chapter, at)),
            Ok(Reply::Failed { .. }) => None,
            Err(why) => return Err(why),
            Ok(other) => return Err(self.broken(&format!("{other:?} for a place"))),
        };
        self.tell(Request::Letters { step })?;
        self.counting = Some(Counting::new());
        self.look = Some((step, is_dark));
        self.sizes.clear();
        self.poisoned.clear();
        self.address = None;
        let Some((chapter, at)) = place else { return Ok(0) };
        while self.counting.as_ref().is_some_and(|c| c.is_growing() && c.next() <= chapter) {
            if clock::remaining_ms(by).is_none() {
                return Ok(self.pages().saturating_sub(1));
            }
            self.count(Some(by));
        }
        match self.ask_of(Request::PageWith { chapter, at }, quick) {
            Ok(Reply::PageIs { page }) if page < self.pages() => Ok(page),
            Ok(Reply::Failed { .. }) => Ok(0),
            Err(why) => Err(why),
            Ok(other) => Err(self.broken(&format!("{other:?} for the page of a place"))),
        }
    }

    /// Tells a helper that takes over what was counted before.
    fn tell_counts(&mut self, helper: &mut Helper) -> Result<(), String> {
        let Some(counting) = self.counting.as_mut() else { return Ok(()) };
        counting.forget();
        for (request, last) in counting.known() {
            let by = clock::after(self.spec.deadlines.geometry);
            match helper.ask(request, by) {
                Ok(Reply::Counted { chapter, is_last, .. }) if chapter == last => {
                    counting.told(is_last);
                }
                Ok(other) => {
                    let fault = Fault::Protocol(format!("{other:?} for what was counted"));
                    return Err(helper.kill(fault).to_string());
                }
                Err(fault) => return Err(fault.to_string()),
            }
        }
        Ok(())
    }

    /// Tells the helper something, or ends it and says why.
    fn tell(&mut self, request: Request) -> Result<(), String> {
        self.hear_count();
        let told = self.helper()?.tell(request);
        told.map_err(|fault| {
            self.lost();
            fault.to_string()
        })
    }

    /// Asks the helper, or ends it and says why.
    fn ask_of(&mut self, request: Request, by: Duration) -> Result<Reply, String> {
        self.hear_count();
        let reply = self.helper()?.ask(request, clock::after(by));
        reply.map_err(|fault| {
            self.lost();
            fault.to_string()
        })
    }

    /// Asks a helper that has read other pages before: its answer, unless it had too little memory for this one. That may
    /// be the other pages' doing, for its memory is in pieces: so it is replaced, and there is no answer yet.
    fn ask_used(&mut self, request: Request, by: Duration) -> Result<Option<Reply>, String> {
        let is_alone = request.alone().is_some();
        let Some(helper) = self.helper.as_mut().filter(|h| is_alone && h.is_used()) else {
            return Ok(None);
        };
        match helper.ask(request, clock::after(by)) {
            Ok(Reply::Failed { why: Failure::OutOfMemory, .. }) => {}
            Ok(reply) => return Ok(Some(reply)),
            Err(fault) if fault.is_memory() => {}
            Err(fault) => {
                self.lost();
                return Err(fault.to_string());
            }
        }
        if let Some(helper) = self.helper.take() {
            helper.quit();
        }
        self.is_replaced = true;
        Ok(None)
    }

    /// Tells the helper what is to be found.
    fn tell_needle(&mut self) {
        self.hear_count();
        for piece in Piece::all(&self.needle.clone(), MAX_NEEDLE) {
            let told = self
                .helper()
                .and_then(|h| h.tell(Request::Needle(piece)).map_err(|f| f.to_string()));
            if told.is_err() {
                // Found out, and said, by the question after it.
                break;
            }
        }
    }

    /// The first pixel of a page, as the helper paints it.
    ///
    /// # Errors
    /// Why there is none.
    pub(crate) fn first_pixel(&mut self, page: u32) -> Result<Vec<u8>, String> {
        /// 72 dots to the inch, in thousandths: a point a pixel.
        const DPI_MILLI: u32 = 72_000;
        let viewport = (0, 0, 1, 1);
        match self.render(page, DPI_MILLI, viewport) {
            Outcome::Rendered { .. } => self.read_pixels(1, 1).map_err(|e| e.to_string()),
            other @ (Outcome::Failed(_) | Outcome::Poisoned(_) | Outcome::NotYet) => {
                Err(format!("{other:?}"))
            }
        }
    }

    /// The helper is gone. One that has made pages is started for each anyway, so there each loss counts at once.
    pub(crate) fn lost(&mut self) {
        self.helper = None;
        if self.making.is_some() {
            self.respawns = self.respawns.saturating_add(1);
        }
    }

    /// Asks the helper, or poisons `page` with the reason.
    fn ask(&mut self, page: u32, request: Request, by: Duration) -> Result<Reply, String> {
        if self.is_to_come(page) {
            return Err("the program has not come to this page".to_owned());
        }
        self.hear_count();
        if self.making.is_some() {
            self.load(page).inspect_err(|why| self.poison(page, why.clone()))?;
        } else if self.helper.is_none() {
            // One that does not start again is not this page's doing.
            self.helper()?;
        }
        let answer = self.ask_used(request, by);
        if let Some(reply) = answer.inspect_err(|why| self.poison(page, why.clone()))? {
            return Ok(reply);
        }
        if self.is_replaced {
            if self.making.is_some() {
                self.is_replaced = false;
                self.load(page).inspect_err(|why| self.poison(page, why.clone()))?;
            }
            if matches!(request, Request::Find { .. }) {
                self.tell_needle();
            }
        }
        self.ask_of(request, by).inspect_err(|why| self.poison(page, why.clone()))
    }

    fn poison(&mut self, page: u32, why: String) {
        self.poisoned.insert(page, why);
    }

    /// Ends the helper, which answered a request with something else.
    fn broken(&mut self, what: &str) -> String {
        if let Some(helper) = self.helper.take() {
            helper.quit();
            self.lost();
        }
        Fault::Protocol(what.to_owned()).to_string()
    }

    /// Fetches the `len` bytes of a text, a piece at a time, each by the request `piece` makes.
    fn text(&mut self, len: u32, piece: impl Fn(u32) -> Request) -> Result<Vec<u8>, String> {
        let len = usize::try_from(len).unwrap_or(0).min(MAX_SELECTED);
        let mut text = Vec::new();
        let by = clock::after(self.spec.deadlines.render);
        while text.len() < len {
            let request = piece(u32::try_from(text.len()).unwrap_or(u32::MAX));
            match self.ask_of(request, left(by, self.spec.deadlines.geometry)) {
                Ok(Reply::Text(piece)) if piece.bytes().len() <= len.saturating_sub(text.len()) => {
                    text.extend_from_slice(piece.bytes());
                }
                Ok(other) => return Err(self.broken(&format!("{other:?} for a text"))),
                Err(why) => return Err(why),
            }
        }
        Ok(text)
    }

    /// The document's outline: empty if it has none.
    ///
    /// # Errors
    /// Why the helper could not say.
    pub fn outline(&mut self) -> Result<Vec<Entry>, String> {
        let mut entries = Vec::new();
        // Made pages have none, nor layers or links: they are not even asked.
        if self.making.is_some() {
            return Ok(entries);
        }
        // The first answer has the whole outline read; all of them together may take as long as a page.
        let by = clock::after(self.spec.deadlines.render);
        for entry in 0..MAX_ENTRIES {
            let left = clock::remaining_ms(by).ok_or("the outline takes too long to read")?;
            let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
            let (depth, len, place) = match self.ask_of(Request::Entry { entry }, left) {
                Ok(Reply::NoEntry { entry: e }) if e == entry => break,
                Ok(Reply::Entry { entry: e, depth, len, place }) if e == entry => {
                    (depth, len, place)
                }
                Ok(other) => return Err(self.broken(&format!("{other:?} for an entry"))),
                Err(why) => return Err(why),
            };
            let title = self.text(len, |from| Request::Title { entry, from })?;
            let place = place.filter(|p| p.page < self.pages());
            entries.push(Entry {
                depth: depth.min(MAX_DEPTH),
                title: sanitize(&String::from_utf8_lossy(&title), MAX_TITLE),
                place: place.map(|p| (p.page, f64::from(p.top_milli) / 1000.0)),
            });
        }
        Ok(entries)
    }

    /// The document's layers and the headings between them, as they are now: empty if it has none.
    ///
    /// # Errors
    /// Why the helper could not say.
    pub fn layers(&mut self) -> Result<Vec<Layer>, String> {
        let mut layers = Vec::new();
        if self.making.is_some() {
            return Ok(layers);
        }
        let by = clock::after(self.spec.deadlines.render);
        for line in 0..MAX_LAYERS {
            let left = clock::remaining_ms(by).ok_or("the layers take too long to read")?;
            let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
            let (depth, len, state) = match self.ask_of(Request::Layer { line }, left) {
                Ok(Reply::NoLayer { line: l }) if l == line => break,
                Ok(Reply::Layer { line: l, depth, len, state }) if l == line => (depth, len, state),
                Ok(other) => return Err(self.broken(&format!("{other:?} for a layer"))),
                Err(why) => return Err(why),
            };
            let name = self.text(len, |from| Request::LayerName { line, from })?;
            let name = sanitize(&String::from_utf8_lossy(&name), MAX_TITLE);
            layers.push(Layer { depth: depth.min(MAX_DEPTH), name, state });
        }
        Ok(layers)
    }

    /// Has the layer on `line` of that list shown from now on, or not.
    ///
    /// # Errors
    /// Why the helper could not.
    pub fn switch(&mut self, line: u32, shown: bool) -> Result<(), String> {
        let by = self.spec.deadlines.geometry;
        match self.ask_of(Request::Switch { line, shown }, by) {
            Ok(Reply::Layer { line: l, .. }) if l == line => {
                self.switched.push((line, shown));
                self.address = None;
                Ok(())
            }
            Ok(other) => Err(self.broken(&format!("{other:?} for a switch"))),
            Err(why) => Err(why),
        }
    }

    /// Page `page`'s size in points; Letter if it cannot be had.
    pub fn size(&mut self, page: u32) -> (f64, f64) {
        if let Some(&size) = self.sizes.get(&page) {
            return size;
        }
        if self.poisoned.contains_key(&page) {
            return FALLBACK_PAGE;
        }
        if self.is_to_come(page) {
            // (Pages that are counted are all of one size, but for pictures and the like.)
            let all = if self.look.is_some() { BOOK_PAGE } else { FALLBACK_PAGE };
            let first = || self.sizes.get(&0).copied().unwrap_or(all);
            return self.making.as_ref().map_or_else(first, Making::promised);
        }
        let at = self.within(page);
        let request = Request::Geometry { page: at };
        let size = match self.ask(page, request, self.spec.deadlines.geometry) {
            Ok(Reply::Geometry { page: p, width_milli, height_milli })
                if p == at && width_milli > 0 && height_milli > 0 =>
            {
                (f64::from(width_milli) / 1000.0, f64::from(height_milli) / 1000.0)
            }
            Ok(Reply::Failed { id, .. }) if id == at => FALLBACK_PAGE,
            Ok(other) => {
                self.protocol_fault(page, &format!("{other:?} for a size"));
                FALLBACK_PAGE
            }
            Err(_) => FALLBACK_PAGE,
        };
        self.sizes.insert(page, size);
        size
    }

    /// The link at `(x, y)` of `page`, in points from its top left as shown.
    pub fn link_at(&mut self, page: u32, (x, y): (f64, f64)) -> Option<Link> {
        if self.poisoned.contains_key(&page) || self.making.is_some() {
            return None;
        }
        let request = Request::LinkAt { page, x_milli: milli(x), y_milli: milli(y) };
        match self.ask(page, request, self.spec.deadlines.geometry) {
            Ok(Reply::NoLink { page: p }) if p == page => None,
            Ok(Reply::ToPage { page: p, to, top_milli, .. }) if p == page && to < self.pages() => {
                Some(Link::Page { page: to, top: f64::from(top_milli) / 1000.0 })
            }
            Ok(Reply::ToAddress { page: p, link, len }) if p == page => {
                self.address(page, link, len)
            }
            Ok(Reply::Elsewhere { page: p, .. }) if p == page => Some(Link::Elsewhere),
            Ok(Reply::Failed { id, .. }) if id == page => None,
            Err(_) => None,
            Ok(other) => {
                self.protocol_fault(page, &format!("{other:?} for a link"));
                None
            }
        }
    }

    /// Fetches the address of `len` bytes that `link` of `page` names, and judges it.
    fn address(&mut self, page: u32, link: u32, len: u32) -> Option<Link> {
        if let Some((of, known)) = &self.address
            && *of == (page, link)
        {
            return Some(known.clone());
        }
        let ask = |from| Request::Address { page, link, from };
        let written = self.text(len, ask);
        let written = written.map_err(|why| self.poison(page, why)).ok()?;
        let link_to = crate::address::address(&written).map_or(Link::Elsewhere, Link::Address);
        self.address = Some(((page, link), link_to.clone()));
        Some(link_to)
    }

    /// The text of `page` between two places, in points from its top left as shown.
    pub fn select(
        &mut self,
        page: u32,
        from: (f64, f64),
        to: (f64, f64),
        unit: Unit,
    ) -> Option<Part> {
        let spot = |(x, y)| Spot { x_milli: milli(x), y_milli: milli(y) };
        let page_there = self.within(page);
        let request = Request::Select { page: page_there, from: spot(from), to: spot(to), unit };
        let (boxes, len) = self.part(page, request)?;
        Some(Part { boxes, len, from, to, unit })
    }

    /// What `part` of `page` says, as it may be handed to other programs: no control characters but line
    /// ends, and nothing that turns the order of letters around.
    pub fn selected(&mut self, page: u32, part: &Part) -> Option<String> {
        // Asked for again: something else may have been since, a search or another selection.
        let Part { from, to, unit, .. } = *part;
        let len = self.select(page, from, to, unit)?.len;
        let text = self.text(len, |from| Request::Selected { from });
        let text = text.map_err(|why| self.poison(page, why)).ok()?;
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<String> = text.split('\n').map(|line| sanitize(line, usize::MAX)).collect();
        Some(lines.join("\n"))
    }

    /// In how many places `page` says `wanted`; none if it cannot be read.
    pub fn find(&mut self, page: u32, wanted: &str) -> u32 {
        if self.poisoned.contains_key(&page) || self.is_to_come(page) {
            return 0;
        }
        if self.load(page).inspect_err(|why| self.poison(page, why.clone())).is_err() {
            return 0;
        }
        self.needle = wanted.as_bytes().to_vec();
        self.tell_needle();
        let at = self.within(page);
        match self.ask(page, Request::Find { page: at }, self.spec.deadlines.render) {
            Ok(Reply::Found { page: p, count }) if p == at => count,
            Ok(Reply::Failed { id, .. }) if id == at => 0,
            Ok(other) => {
                self.protocol_fault(page, &format!("{other:?} for a search"));
                0
            }
            Err(_) => 0,
        }
    }

    /// Where the place `index` is that was found on `page`.
    pub fn found(&mut self, page: u32, index: u32) -> Vec<Bounds> {
        self.part(page, Request::Match { page: self.within(page), index })
            .map_or_default(|(boxes, _)| boxes)
    }

    /// Asks about a part of `page`'s text: its boxes, and how many bytes it says.
    fn part(&mut self, page: u32, request: Request) -> Option<(Vec<Bounds>, u32)> {
        if self.poisoned.contains_key(&page) {
            return None;
        }
        let at = self.within(page);
        let (count, len) = match self.ask(page, request, self.spec.deadlines.render) {
            Ok(Reply::Part { page: p, boxes, len }) if p == at => (boxes, len),
            Ok(Reply::Failed { id, .. }) if id == at => return None,
            Ok(other) => {
                self.protocol_fault(page, &format!("{other:?} for a part of the text"));
                return None;
            }
            Err(_) => return None,
        };
        let points = |v: u32| f64::from(v) / 1000.0;
        let mut boxes = Vec::new();
        let by = clock::after(self.spec.deadlines.render);
        for index in 0..count {
            let left = left(by, self.spec.deadlines.geometry);
            match self.ask(page, Request::Box { index }, left) {
                Ok(Reply::Box { index: i, from, to }) if i == index => boxes.push([
                    points(from.x_milli),
                    points(from.y_milli),
                    points(to.x_milli),
                    points(to.y_milli),
                ]),
                Ok(other) => {
                    self.protocol_fault(page, &format!("{other:?} for a box"));
                    return None;
                }
                Err(_) => return None,
            }
        }
        Some((boxes, len))
    }

    fn protocol_fault(&mut self, page: u32, what: &str) {
        let why = self.broken(what);
        self.poison(page, why);
    }

    /// Renders `viewport` (x, y, width, height) of `page` at `dpi_milli` into the framebuffer.
    pub fn render(&mut self, page: u32, dpi_milli: u32, viewport: (u32, u32, u32, u32)) -> Outcome {
        if let Some(why) = self.poisoned.get(&page) {
            return Outcome::Poisoned(why.clone());
        }
        if self.is_to_come(page) {
            return Outcome::NotYet;
        }
        let (x, y, width, height) = viewport;
        let side = FRAMEBUFFER_SIDE;
        let (width, height) = (width.clamp(1, side), height.clamp(1, side));
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let request =
            Request::Render { id, page: self.within(page), dpi_milli, x, y, width, height };
        match self.ask(page, request, self.spec.deadlines.render) {
            // The helper may cut the viewport to the page, never grow it.
            Ok(Reply::Rendered { id: got, width: w, height: h, features, .. })
                if got == id && (1..=width).contains(&w) && (1..=height).contains(&h) =>
            {
                Outcome::Rendered {
                    width: w,
                    height: h,
                    features: feature_names(features).collect(),
                }
            }
            Ok(Reply::Failed { id: got, why }) if got == id => Outcome::Failed(why),
            Ok(other) => {
                self.protocol_fault(page, &format!("{other:?} for render {id}"));
                Outcome::Poisoned(self.poisoned.get(&page).cloned().unwrap_or_default())
            }
            Err(why) => Outcome::Poisoned(why),
        }
    }

    /// The first `width × height` pixels of the framebuffer (BGRX), copied out with `pread`:
    /// the viewer never maps memory the helper can still write.
    ///
    /// # Errors
    /// The kernel's error, or a size past the framebuffer.
    pub(crate) fn read_pixels(&self, width: u32, height: u32) -> std::io::Result<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let len = usize::try_from(width)
            .ok()
            .and_then(|w| {
                w.checked_mul(usize::try_from(height).ok()?)?.checked_mul(BYTES_PER_PIXEL)
            })
            .filter(|&n| n <= framebuffer_len())
            .ok_or_else(|| std::io::Error::other("a size past the framebuffer"))?;
        let file = std::fs::File::from(self.framebuffer.try_clone()?);
        let mut pixels = vec![0u8; len];
        file.read_exact_at(&mut pixels, 0)?;
        Ok(pixels)
    }

    /// The file as it was opened, mapped again.
    pub(crate) fn bytes(&self) -> Result<memfd::SealedDocument, memfd::Error> {
        memfd::SealedDocument::map(self.original.as_fd())
    }

    /// What a helper is given to draw from: the file, or the page a program has made.
    fn given(&self) -> std::os::fd::BorrowedFd<'_> {
        self.drawn.as_ref().unwrap_or(&self.original).as_fd()
    }

    /// Ends the helper.
    pub fn close(mut self) {
        if let Some(helper) = self.helper.take() {
            helper.quit();
        }
    }
}
