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
//! What the EPUB render helper does once confined (docs/plan-epub.md §4): open the book, answer the viewer's requests one at a time, and
//! paint pages into the shared framebuffer. Nothing here makes a syscall; `main` does the lockdown and the reading and writing of frames.
//!
//! A book has no pages: they come of laying its chapters out. Only the first is when the book is opened; the viewer has the others counted
//! one after another, and a page's number counts from the beginning of the book.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;

use mainsheet_epub_page::{
    Features, Heading, Reader, Rendered, Said, SyntaxError, Target, Trouble, Viewport, ZipError,
};
use mainsheet_ipc::{
    Failure, KNOWN, LETTERS, LOST, MAX_ADDRESS, MAX_CHAPTER_PAGES, MAX_TITLE, Piece, Place,
    Refusal, Reply, Request, feature_bit,
};
use mainsheet_text::{Reading, milli, points, unit_of};

/// The highest resolution a viewer may ask for, in thousandths of a dot per inch: 9600 dpi, as for PDF.
const MAX_DPI_MILLI: u32 = 9_600_000;

/// Bytes per framebuffer pixel: blue, green, red and one unused byte (X's 24-bit depth in a 32-bit pixel).
const BYTES_PER_PIXEL: usize = 4;

/// A chapter that was counted.
#[derive(Debug, Clone, Copy)]
struct Counted {
    /// The number of its first page, from the beginning of the book.
    first: u32,
    pages: u32,
    /// It ended another helper, and is not read again.
    is_lost: bool,
}

/// What a page says, and where the link leads that was asked about last.
#[derive(Debug)]
struct Known {
    page: u32,
    said: Said,
    target: Option<(usize, Target)>,
}

/// An opened book.
#[derive(Debug)]
pub struct Session<'a> {
    reader: Reader<'a>,
    counted: RefCell<Vec<Counted>>,
    /// What was last read of a page: a pointer that moves over it asks again and again.
    said: RefCell<Option<Known>>,
    /// Its text, once that was asked about.
    reading: RefCell<Reading>,
    headings: OnceCell<Vec<Heading>>,
    /// Where headings lead: the page within the chapter, and how far down. Found when the chapter is counted.
    places: RefCell<BTreeMap<usize, (u32, f64)>>,
}

/// Levels of headings below the first that are told apart, as for PDF; what lies deeper stands with the last.
const MAX_DEPTH: u32 = 32;

/// Opens `bytes` as a book. Of its chapters none is read: one that cannot be costs its own page, the first too.
///
/// # Errors
/// The [`Refusal`] to send the viewer.
pub fn open(bytes: &[u8]) -> Result<Session<'_>, Refusal> {
    // What says it is a PDF is one, and no other file as well.
    if bytes.get(..1024).unwrap_or(bytes).windows(5).any(|w| w == b"%PDF-") {
        return Err(Refusal::NotThisFormat);
    }
    let reader = Reader::open(bytes).map_err(|why| match why {
        SyntaxError::NotEpub | SyntaxError::Zip(ZipError::NotAZip) => Refusal::NotThisFormat,
        SyntaxError::Locked => Refusal::UnknownEncryption,
        SyntaxError::Refused(_) | SyntaxError::Zip(ZipError::Refused(_)) => Refusal::Ambiguous,
        SyntaxError::Zip(_)
        | SyntaxError::Xml(_)
        | SyntaxError::Missing(_)
        | SyntaxError::Limit(_)
        | SyntaxError::WorkLimit
        | SyntaxError::OutOfMemory => Refusal::Unreadable,
    })?;
    if reader.chapters() == 0 {
        return Err(Refusal::NoPages);
    }
    Ok(Session {
        reader,
        counted: RefCell::default(),
        said: RefCell::new(None),
        reading: RefCell::default(),
        headings: OnceCell::new(),
        places: RefCell::default(),
    })
}

/// The features' bits as the protocol numbers them.
fn feature_bits(features: Features) -> u32 {
    let named = [
        (features.has_lost_pictures, "image-missing"),
        (features.is_cut, "text-missing"),
        (features.has_formulas, "formulas"),
        (features.lacks_letters, "letters-missing"),
        (features.has_others, "other-versions"),
    ];
    named
        .iter()
        .filter(|(is, _)| *is)
        .filter_map(|(_, name)| feature_bit(name))
        .fold(0, |all, bit| all | bit)
}

fn failure(why: Trouble) -> Failure {
    match why {
        Trouble::NoSuchPage => Failure::NoSuchPage,
        Trouble::Unreadable => Failure::Unreadable,
        Trouble::TooLarge => Failure::TooLarge,
        Trouble::OutOfMemory => Failure::OutOfMemory,
    }
}

impl Session<'_> {
    /// The reply that announces the opened book.
    #[must_use]
    pub fn opened(&self) -> Reply {
        // (So many at least: a chapter has one page or more. Each is counted when that is asked for.)
        let pages = u32::try_from(self.reader.chapters()).unwrap_or(u32::MAX);
        Reply::Opened { pages, repaired: false, encrypted: false, grows: true, letters: true }
    }

    /// How many pages were counted.
    fn pages(&self) -> u32 {
        let counted = self.counted.try_borrow().ok();
        let last = counted.and_then(|counted| counted.last().copied());
        last.map_or(0, |last| last.first.saturating_add(last.pages))
    }

    fn add(&self, pages: u32, is_lost: bool) {
        let first = self.pages();
        if let Ok(mut counted) = self.counted.try_borrow_mut() {
            counted.push(Counted { first, pages, is_lost });
        }
    }

    /// How many chapters were counted.
    fn known(&self) -> usize {
        self.counted.try_borrow().map_or(0, |counted| counted.len())
    }

    /// What is said of a chapter that was counted.
    fn told(&self, chapter: usize) -> Result<Reply, Failure> {
        let counted = self.counted.try_borrow().map_err(|_e| Failure::BadRequest)?;
        let pages = counted.get(chapter).ok_or(Failure::BadRequest)?.pages;
        let is_last = chapter.saturating_add(1) >= self.reader.chapters();
        let chapter = u32::try_from(chapter).map_err(|_e| Failure::BadRequest)?;
        Ok(Reply::Counted { chapter, pages, is_last })
    }

    /// Counts the pages of the next chapter: of no other, or the numbers of the pages behind it would change.
    fn count(&self, chapter: usize) -> Result<Reply, Failure> {
        if chapter != self.known() || chapter >= self.reader.chapters() {
            return Err(Failure::BadRequest);
        }
        let pages = self.reader.pages(chapter).map_err(failure)?;
        self.add(pages.clamp(1, MAX_CHAPTER_PAGES), false);
        // While it is laid out.
        for (number, heading) in self.headings().iter().enumerate() {
            if heading.to.as_ref().is_some_and(|(to, name)| *to == chapter && !name.is_empty()) {
                self.heading_place(number);
            }
        }
        self.told(chapter)
    }

    /// What stands at the top of a page.
    fn place_of(&self, page: u32) -> Result<Reply, Failure> {
        let (chapter, page) = self.place(page)?;
        let at = self.reader.begins((chapter, page)).map_err(failure)?;
        let chapter = u32::try_from(chapter).map_err(|_e| Failure::BadRequest)?;
        Ok(Reply::PlaceIs { chapter, at })
    }

    /// The page on which that is now, once its chapter is counted.
    fn page_with(&self, chapter: usize, at: u32) -> Result<Reply, Failure> {
        self.page_of(chapter, 0).ok_or(Failure::NoSuchPage)?;
        // (Of a chapter that cannot be read it is its one page.)
        let page = self.reader.page_with(chapter, at).unwrap_or(0);
        Ok(Reply::PageIs { page: self.page_of(chapter, page).ok_or(Failure::NoSuchPage)? })
    }

    /// Has all letters larger or smaller, and forgets all pages.
    fn letters(&self, step: u32) -> Result<(), Failure> {
        let size = usize::try_from(step).ok().and_then(|step| LETTERS.get(step));
        self.reader.enlarge(f64::from(*size.ok_or(Failure::BadRequest)?) / 100.0);
        let busy = |_| Failure::BadRequest;
        self.counted.try_borrow_mut().map_err(busy)?.clear();
        self.places.try_borrow_mut().map_err(busy)?.clear();
        *self.said.try_borrow_mut().map_err(busy)? = None;
        *self.reading.try_borrow_mut().map_err(busy)? = Reading::default();
        Ok(())
    }

    /// Takes what another helper counted.
    fn take(&self, first: usize, pages: [u32; KNOWN]) -> Result<Reply, Failure> {
        let mut last = None;
        for (chapter, said) in (first..).zip(pages.into_iter().take_while(|said| *said != 0)) {
            if chapter != self.known() || chapter >= self.reader.chapters() {
                return Err(Failure::BadRequest);
            }
            let is_lost = said == LOST;
            self.add(if is_lost { 1 } else { said.clamp(1, MAX_CHAPTER_PAGES) }, is_lost);
            last = Some(chapter);
        }
        self.told(last.ok_or(Failure::BadRequest)?)
    }

    /// Which page of which chapter a page of the book is.
    fn place(&self, page: u32) -> Result<(usize, u32), Failure> {
        let counted = self.counted.try_borrow().map_err(|_e| Failure::BadRequest)?;
        let behind = counted.partition_point(|chapter| chapter.first <= page);
        let chapter = behind.checked_sub(1).ok_or(Failure::NoSuchPage)?;
        let found = counted.get(chapter).ok_or(Failure::NoSuchPage)?;
        let within = page.saturating_sub(found.first);
        if within >= found.pages {
            return Err(Failure::NoSuchPage);
        }
        if found.is_lost { Err(Failure::Unreadable) } else { Ok((chapter, within)) }
    }

    /// The answer to `request`, painting into `framebuffer` if asked to. `None` for requests that have no answer.
    pub fn handle(&self, request: Request, framebuffer: &mut [u8]) -> Option<Reply> {
        let or_failed = |id: u32, reply: Result<Reply, Failure>| {
            Some(reply.unwrap_or_else(|why| Reply::Failed { id, why }))
        };
        let bad = |id: u32| Some(Reply::Failed { id, why: Failure::BadRequest });
        let index = |chapter: u32| usize::try_from(chapter).unwrap_or(usize::MAX);
        match request {
            Request::Password(_) | Request::Go | Request::Quit => None,
            Request::Dark { is_dark } => {
                self.reader.darken(is_dark);
                None
            }
            Request::Needle(piece) => {
                self.reading.try_borrow_mut().ok()?.needle(piece.bytes());
                None
            }
            Request::Count { chapter } => or_failed(chapter, self.count(index(chapter))),
            Request::PlaceOf { page } => or_failed(page, self.place_of(page)),
            Request::PageWith { chapter, at } => {
                or_failed(chapter, self.page_with(index(chapter), at))
            }
            Request::Letters { step } => {
                // (The viewer knows the steps as well, and asks for no other.)
                let _ignored = self.letters(step);
                None
            }
            Request::Known { first, pages } => or_failed(first, self.take(index(first), pages)),
            Request::Geometry { page } => {
                let known = self.place(page).or_else(|why| match why {
                    // (One that is lost has the size of any other.)
                    Failure::Unreadable => Ok((usize::MAX, 0)),
                    Failure::NoSuchPage
                    | Failure::TooLarge
                    | Failure::OutOfMemory
                    | Failure::BadRequest => Err(why),
                });
                let size = |(chapter, _)| {
                    let (width, height) = self.reader.page_size(chapter);
                    let (width_milli, height_milli) = (milli(width), milli(height));
                    Reply::Geometry { page, width_milli, height_milli }
                };
                or_failed(page, known.map(size))
            }
            Request::Render { id, page, dpi_milli, x, y, width, height } => {
                let viewport = Viewport { x, y, width, height };
                let done = self.render(page, dpi_milli, viewport, framebuffer);
                or_failed(
                    id,
                    done.map(|done| Reply::Rendered {
                        id,
                        width,
                        height,
                        features: feature_bits(done.features),
                        work: done.work,
                    }),
                )
            }
            Request::LinkAt { page, x_milli, y_milli } => {
                let place = (f64::from(x_milli) / 1000.0, f64::from(y_milli) / 1000.0);
                or_failed(page, self.link_at(page, place))
            }
            Request::Address { page, link, from } => {
                or_failed(page, self.address(page, index(link), index(from)))
            }
            Request::Entry { entry } => Some(self.entry(entry)),
            Request::Title { entry, from } => {
                let title = self.headings().get(index(entry)).map(|entry| entry.text.as_bytes());
                let piece = title.and_then(|title| title.get(index(from)..)).and_then(Piece::first);
                piece.map_or_else(|| bad(entry), |piece| Some(Reply::Text(piece)))
            }
            Request::Layer { line } | Request::Switch { line, .. } => Some(Reply::NoLayer { line }),
            Request::LayerName { line, .. } => bad(line),
            Request::Select { page, from, to, unit } => or_failed(
                page,
                self.read(page, |reading| {
                    let part = reading.text.between(points(from), points(to), unit_of(unit));
                    Some(reading.show(page, part))
                }),
            ),
            Request::Find { page } => {
                or_failed(page, self.read(page, |reading| Some(reading.find(page))))
            }
            Request::Match { page, index } => or_failed(
                page,
                self.read(page, |reading| {
                    let found = reading.found.get(usize::try_from(index).ok()?).cloned()?;
                    Some(reading.show(page, found))
                }),
            ),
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
        question: impl FnOnce(&mut Known, usize) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let place = self.place(page)?;
        // Never busy: one request is answered at a time.
        let mut known = self.said.try_borrow_mut().map_err(|_e| Failure::BadRequest)?;
        if known.as_ref().is_none_or(|known| known.page != page) {
            *known = None;
            let said = self.reader.said(place).map_err(failure)?;
            *known = Some(Known { page, said, target: None });
        }
        question(known.as_mut().ok_or(Failure::BadRequest)?, place.0)
    }

    /// Where a link of a chapter leads.
    fn target<'k>(
        &self,
        known: &'k mut Known,
        (chapter, link): (usize, usize),
    ) -> Result<Option<&'k Target>, Failure> {
        if known.target.as_ref().is_none_or(|(of, _)| *of != link) {
            let target = self.reader.target(chapter, link).map_err(failure)?;
            known.target = Some((link, target));
        }
        Ok(known.target.as_ref().map(|(_, target)| target))
    }

    /// The page of the book that a page of a chapter is, if that was counted.
    fn page_of(&self, chapter: usize, page: u32) -> Option<u32> {
        let counted = self.counted.try_borrow().ok()?;
        let chapter = counted.get(chapter)?;
        Some(chapter.first.saturating_add(page.min(chapter.pages.saturating_sub(1))))
    }

    fn link_at(&self, page: u32, (x, y): (f64, f64)) -> Result<Reply, Failure> {
        self.of_page(page, |known, chapter| {
            let none = Reply::NoLink { page };
            let Some(index) = known.said.link_at(x, y) else { return Ok(none) };
            let Ok(link) = u32::try_from(index) else { return Ok(none) };
            let elsewhere = Reply::Elsewhere { page, link };
            Ok(match self.target(known, (chapter, index))? {
                // (One that leads to what is not counted yet is asked about again.)
                Some(Target::Place { chapter, page: to, top }) => {
                    let to = self.page_of(*chapter, *to);
                    to.map_or(elsewhere, |to| Reply::ToPage {
                        page,
                        link,
                        to,
                        top_milli: milli(*top),
                    })
                }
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

    fn address(&self, page: u32, link: usize, from: usize) -> Result<Reply, Failure> {
        self.of_page(page, |known, chapter| {
            let piece = match self.target(known, (chapter, link))? {
                Some(Target::Address(address)) => {
                    address.as_bytes().get(from..).and_then(Piece::first)
                }
                Some(Target::Place { .. } | Target::Elsewhere) | None => None,
            };
            piece.map(Reply::Text).ok_or(Failure::BadRequest)
        })
    }

    /// The answer to a question about the text of a page; `None` from `answer` for one that asks for what is not there.
    fn read(
        &self,
        page: u32,
        answer: impl FnOnce(&mut Reading) -> Option<Reply>,
    ) -> Result<Reply, Failure> {
        let mut reading = self.reading.try_borrow_mut().map_err(|_e| Failure::BadRequest)?;
        if !reading.is_of(page) {
            // It moves there: what is known of the page is asked for links only, from then on.
            let text = self.of_page(page, |known, _| Ok(std::mem::take(&mut known.said.text)))?;
            reading.turn_to(page, || text);
        }
        answer(&mut reading).ok_or(Failure::BadRequest)
    }

    fn headings(&self) -> &[Heading] {
        self.headings.get_or_init(|| self.reader.headings())
    }

    /// Where a heading leads: the page within its chapter, and how far down that.
    fn heading_place(&self, number: usize) -> Option<(usize, u32, f64)> {
        let (chapter, name) = self.headings().get(number)?.to.as_ref()?;
        let known = self.places.try_borrow().ok()?.get(&number).copied();
        let (page, top) = if let Some(known) = known {
            known
        } else {
            // (Of a chapter that cannot be read it is the beginning.)
            let found = self.reader.place(*chapter, name).unwrap_or((0, 0.0));
            self.places.try_borrow_mut().ok()?.insert(number, found);
            found
        };
        Some((*chapter, page, top))
    }

    fn entry(&self, entry: u32) -> Reply {
        let number = usize::try_from(entry).unwrap_or(usize::MAX);
        let Some(heading) = self.headings().get(number) else { return Reply::NoEntry { entry } };
        // (One that leads to what is not counted yet leads nowhere as yet.)
        let place = heading.to.as_ref().and_then(|(chapter, _)| {
            self.page_of(*chapter, 0)?;
            let (chapter, page, top) = self.heading_place(number)?;
            Some(Place { page: self.page_of(chapter, page)?, top_milli: milli(top) })
        });
        // Its letters were counted, 4 bytes each at most.
        let len = u32::try_from(heading.text.len().min(MAX_TITLE)).unwrap_or(0);
        Reply::Entry { entry, depth: heading.level.min(MAX_DEPTH), len, place }
    }

    fn render(
        &self,
        page: u32,
        dpi_milli: u32,
        viewport: Viewport,
        framebuffer: &mut [u8],
    ) -> Result<Rendered, Failure> {
        let place = self.place(page)?;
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
        let rendered = self.reader.render(place, dpi, viewport).map_err(failure)?;
        let pixels = rendered.pixmap.data().as_chunks::<3>().0;
        for (dst, &[r, g, b]) in out.iter_mut().zip(pixels) {
            *dst = [b, g, r, 0];
        }
        Ok(rendered)
    }
}
