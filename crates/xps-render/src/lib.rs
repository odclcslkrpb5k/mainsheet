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
//! What the XPS render helper does once confined (docs/plan-xps.md §4): open the document, answer the viewer's requests
//! one at a time, and draw pages into the shared framebuffer. Nothing here makes a syscall; `main` does the lockdown and
//! the reading and writing of frames.

use std::cell::{OnceCell, RefCell};

use mainsheet_ipc::{
    Failure, MAX_ADDRESS, MAX_TITLE, Piece, Place, Refusal, Reply, Request, feature_bit,
};
use mainsheet_text::{Reading, milli, points, unit_of};
use mainsheet_xps_page::{
    Bookmark, Document, Error, Features, Rendered, Said, SyntaxError, Target, Viewport,
};

/// The highest resolution a viewer may ask for, in thousandths of a dot per inch: 9600 dpi, as for PDF.
const MAX_DPI_MILLI: u32 = 9_600_000;

/// Bytes per framebuffer pixel: blue, green, red and one unused byte (X's 24-bit depth in a 32-bit pixel).
const BYTES_PER_PIXEL: usize = 4;

/// An opened document.
#[derive(Debug)]
pub struct Session<'a> {
    document: Document<'a>,
    /// What was last read of a page: a pointer that moves over it asks again and again.
    said: RefCell<Option<Known>>,
    /// Its text, once that was asked about.
    reading: RefCell<Reading>,
    bookmarks: OnceCell<Vec<Bookmark>>,
}

/// What a page says and where it leads.
#[derive(Debug)]
struct Known {
    page: u32,
    said: Said,
    /// Where the link asked about last leads.
    target: Option<(usize, Target)>,
}

/// Levels of bookmarks below the first that are told apart, as for PDF; what lies deeper stands with the last.
const MAX_DEPTH: u32 = 32;
/// The characters of a bookmark's title that are kept: more than a line of any window shows.
const TITLE_LETTERS: usize = 200;

/// Opens `bytes` as an XPS document.
///
/// # Errors
/// The [`Refusal`] to send the viewer.
pub fn open(bytes: &[u8]) -> Result<Session<'_>, Refusal> {
    // What says it is a PDF is one, and no other file as well (docs/plan-xps.md §10).
    if bytes.get(..1024).unwrap_or(bytes).windows(5).any(|w| w == b"%PDF-") {
        return Err(Refusal::NotThisFormat);
    }
    let document = Document::open(bytes).map_err(|why| match why {
        SyntaxError::NotXps | SyntaxError::Zip(_) if mainsheet_xps_page::is_book(bytes) => {
            Refusal::Book
        }
        SyntaxError::NotXps | SyntaxError::Zip(mainsheet_xps_page::ZipError::NotAZip) => {
            Refusal::NotThisFormat
        }
        SyntaxError::Refused(_) | SyntaxError::Zip(mainsheet_xps_page::ZipError::Refused(_)) => {
            Refusal::Ambiguous
        }
        SyntaxError::Zip(_)
        | SyntaxError::Xml(_)
        | SyntaxError::Missing(_)
        | SyntaxError::Limit(_)
        | SyntaxError::WorkLimit
        | SyntaxError::OutOfMemory => Refusal::Unreadable,
    })?;
    if document.pages() == 0 {
        return Err(Refusal::NoPages);
    }
    Ok(Session {
        document,
        said: RefCell::new(None),
        reading: RefCell::default(),
        bookmarks: OnceCell::new(),
    })
}

/// The features' bits as the protocol numbers them.
fn feature_bits(features: Features) -> u32 {
    let named = [
        (features.font_missing, "font-missing"),
        (features.image, "image-missing"),
        (features.jpeg_xr, "jpeg-xr"),
        (features.special_colour, "special-colour"),
    ];
    named
        .iter()
        .filter(|(is, _)| *is)
        .filter_map(|(_, name)| feature_bit(name))
        .fold(0, |all, bit| all | bit)
}

fn failure(error: &Error) -> Failure {
    match error {
        Error::Syntax(_) | Error::Exhausted => Failure::Unreadable,
        Error::TooLarge => Failure::TooLarge,
        Error::OutOfMemory => Failure::OutOfMemory,
    }
}

impl Session<'_> {
    /// The reply that announces the opened document.
    #[must_use]
    pub fn opened(&self) -> Reply {
        let pages = u32::try_from(self.document.pages()).unwrap_or(u32::MAX);
        Reply::Opened { pages, repaired: false, encrypted: false, grows: false, letters: false }
    }

    /// A page's number, if there is one.
    fn page(&self, page: u32) -> Result<usize, Failure> {
        let number = usize::try_from(page).map_err(|_e| Failure::NoSuchPage)?;
        if number < self.document.pages() { Ok(number) } else { Err(Failure::NoSuchPage) }
    }

    /// The answer to `request`, drawing into `framebuffer` if asked to. `None` for requests that have no answer.
    pub fn handle(&self, request: Request, framebuffer: &mut [u8]) -> Option<Reply> {
        let bad = |id: u32| Some(Reply::Failed { id, why: Failure::BadRequest });
        match request {
            Request::Password(_) | Request::Go | Request::Quit | Request::Dark { .. } => None,
            Request::Needle(piece) => {
                self.reading.try_borrow_mut().ok()?.needle(piece.bytes());
                None
            }
            Request::Geometry { page } => Some(match self.size(page) {
                Ok((width, height)) => {
                    Reply::Geometry { page, width_milli: milli(width), height_milli: milli(height) }
                }
                Err(why) => Reply::Failed { id: page, why },
            }),
            Request::Render { id, page, dpi_milli, x, y, width, height } => {
                let viewport = Viewport { x, y, width, height };
                Some(match self.render(page, dpi_milli, viewport, framebuffer) {
                    Ok(done) => Reply::Rendered {
                        id,
                        width,
                        height,
                        features: feature_bits(done.features),
                        work: done.work,
                    },
                    Err(why) => Reply::Failed { id, why },
                })
            }
            Request::LinkAt { page, x_milli, y_milli } => {
                let place = (f64::from(x_milli) / 1000.0, f64::from(y_milli) / 1000.0);
                Some(
                    self.link_at(page, place).unwrap_or_else(|why| Reply::Failed { id: page, why }),
                )
            }
            Request::Address { page, link, from } => Some(self.address(page, link, from)),
            Request::Entry { entry } => Some(self.entry(entry)),
            Request::Title { entry, from } => {
                let title = self.bookmark(entry).map(|entry| entry.title.as_bytes());
                let rest =
                    title.zip(usize::try_from(from).ok()).and_then(|(t, from)| t.get(from..));
                rest.and_then(Piece::first)
                    .map_or_else(|| bad(entry), |piece| Some(Reply::Text(piece)))
            }
            Request::Layer { line } | Request::Switch { line, .. } => Some(Reply::NoLayer { line }),
            Request::Select { page, from, to, unit } => Some(self.read(page, |reading| {
                let part = reading.text.between(points(from), points(to), unit_of(unit));
                Some(reading.show(page, part))
            })),
            Request::Find { page } => Some(self.read(page, |reading| Some(reading.find(page)))),
            Request::Match { page, index } => Some(self.read(page, |reading| {
                let found = reading.found.get(usize::try_from(index).ok()?).cloned()?;
                Some(reading.show(page, found))
            })),
            Request::LayerName { line, .. } => bad(line),
            // (All pages are known from the beginning.)
            Request::Count { chapter: id }
            | Request::Known { first: id, .. }
            | Request::PlaceOf { page: id }
            | Request::PageWith { chapter: id, .. }
            | Request::Letters { step: id } => bad(id),
            Request::Box { index } => {
                self.reading.try_borrow().ok()?.shown(index).map_or_else(|| bad(index), Some)
            }
            Request::Selected { from } => {
                let piece = self.reading.try_borrow().ok()?.said(from);
                piece.map_or_else(|| bad(0), |piece| Some(Reply::Text(piece)))
            }
        }
    }

    /// Asks `question` of what a page says, read once however often it is asked about.
    fn of_page<T>(
        &self,
        page: u32,
        question: impl FnOnce(&mut Known) -> Result<T, Error>,
    ) -> Result<T, Failure> {
        let number = self.page(page)?;
        // Never busy: one request is answered at a time.
        let mut known = self.said.try_borrow_mut().map_err(|_e| Failure::BadRequest)?;
        if known.as_ref().is_none_or(|known| known.page != page) {
            // The old one first: there need not be room for both.
            *known = None;
            let said = self.document.read(number).map_err(|e| failure(&e))?;
            *known = Some(Known { page, said, target: None });
        }
        let known = known.as_mut().ok_or(Failure::BadRequest)?;
        question(known).map_err(|e| failure(&e))
    }

    /// Where a link of the page asked about leads; `None` if there is no such link.
    fn target<'k>(&self, known: &'k mut Known, link: usize) -> Result<Option<&'k Target>, Error> {
        if known.target.as_ref().is_none_or(|(of, _)| *of != link) {
            known.target = self.document.target(&known.said, link)?.map(|target| (link, target));
        }
        Ok(known.target.as_ref().map(|(_, target)| target))
    }

    fn link_at(&self, page: u32, (x, y): (f64, f64)) -> Result<Reply, Failure> {
        self.of_page(page, |known| {
            let none = Reply::NoLink { page };
            let Some(index) = known.said.link_at(x, y) else { return Ok(none) };
            let Ok(link) = u32::try_from(index) else { return Ok(none) };
            let elsewhere = Reply::Elsewhere { page, link };
            Ok(match self.target(known, index)? {
                Some(Target::Page(to)) => u32::try_from(*to)
                    .map_or(elsewhere, |to| Reply::ToPage { page, link, to, top_milli: 0 }),
                Some(Target::Address(address)) => match u32::try_from(address.len()) {
                    Ok(len) if (1..=MAX_ADDRESS).contains(&address.len()) => {
                        Reply::ToAddress { page, link, len }
                    }
                    _ => elsewhere,
                },
                Some(Target::Elsewhere) | None => elsewhere,
            })
        })
    }

    fn address(&self, page: u32, link: u32, from: u32) -> Reply {
        let piece = self.of_page(page, |known| {
            let place = usize::try_from(link).ok().zip(usize::try_from(from).ok());
            let Some((link, from)) = place else { return Ok(None) };
            Ok(match self.target(known, link)? {
                Some(Target::Address(address)) => {
                    address.as_bytes().get(from..).and_then(Piece::first)
                }
                Some(Target::Page(_) | Target::Elsewhere) | None => None,
            })
        });
        match piece {
            Ok(Some(piece)) => Reply::Text(piece),
            Ok(None) => Reply::Failed { id: page, why: Failure::BadRequest },
            Err(why) => Reply::Failed { id: page, why },
        }
    }

    /// The answer to a request about the text of a page; `None` from `answer` for one that asks for what is not there.
    fn read(&self, page: u32, answer: impl FnOnce(&mut Reading) -> Option<Reply>) -> Reply {
        let Ok(mut reading) = self.reading.try_borrow_mut() else {
            return Reply::Failed { id: page, why: Failure::BadRequest };
        };
        if !reading.is_of(page) {
            // It moves there: what is known of the page is asked for links only, from then on.
            match self.of_page(page, |known| Ok(std::mem::take(&mut known.said.text))) {
                Ok(text) => reading.turn_to(page, || text),
                Err(why) => return Reply::Failed { id: page, why },
            }
        }
        answer(&mut reading).unwrap_or(Reply::Failed { id: page, why: Failure::BadRequest })
    }

    fn bookmark(&self, entry: u32) -> Option<&Bookmark> {
        if self.bookmarks.get().is_none() {
            // Without any if they cannot be read. Not set yet, as just seen.
            let mut all = self.document.bookmarks().unwrap_or_default();
            for entry in &mut all {
                let words = entry.title.split_whitespace().flat_map(|word| [" ", word]).skip(1);
                entry.title = words.flat_map(str::chars).take(TITLE_LETTERS).collect();
            }
            let _ignored = self.bookmarks.set(all);
        }
        self.bookmarks.get()?.get(usize::try_from(entry).ok()?)
    }

    fn entry(&self, entry: u32) -> Reply {
        let Some(found) = self.bookmark(entry) else { return Reply::NoEntry { entry } };
        let place = match &found.target {
            Target::Page(page) => {
                u32::try_from(*page).ok().map(|page| Place { page, top_milli: 0 })
            }
            Target::Address(_) | Target::Elsewhere => None,
        };
        // Its characters were counted, 4 bytes each at most.
        let len = u32::try_from(found.title.len().min(MAX_TITLE)).unwrap_or(0);
        Reply::Entry { entry, depth: found.level.saturating_sub(1).min(MAX_DEPTH), len, place }
    }

    fn size(&self, page: u32) -> Result<(f64, f64), Failure> {
        self.document.size(self.page(page)?).map_err(|e| failure(&e))
    }

    fn render(
        &self,
        page: u32,
        dpi_milli: u32,
        viewport: Viewport,
        framebuffer: &mut [u8],
    ) -> Result<Rendered, Failure> {
        let page = self.page(page)?;
        if dpi_milli == 0
            || dpi_milli > MAX_DPI_MILLI
            || viewport.width == 0
            || viewport.height == 0
        {
            return Err(Failure::BadRequest);
        }
        let side = |side: u32| usize::try_from(side).ok();
        let wanted =
            side(viewport.width).zip(side(viewport.height)).and_then(|(w, h)| w.checked_mul(h));
        let out = framebuffer.as_chunks_mut::<BYTES_PER_PIXEL>().0;
        if wanted.is_none_or(|wanted| wanted > out.len()) {
            return Err(Failure::TooLarge);
        }
        let dpi = f64::from(dpi_milli) / 1000.0;
        let rendered = self.document.render(page, dpi, viewport).map_err(|e| failure(&e))?;
        let pixels = rendered.pixmap.data().as_chunks::<3>().0;
        for (dst, &[r, g, b]) in out.iter_mut().zip(pixels) {
            *dst = [b, g, r, 0];
        }
        Ok(rendered)
    }
}
