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

use std::cell::RefCell;

use mainsheet_epub_page::{Features, Reader, Rendered, SyntaxError, Trouble, Viewport, ZipError};
use mainsheet_ipc::{
    Failure, KNOWN, LOST, MAX_CHAPTER_PAGES, Refusal, Reply, Request, feature_bit,
};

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

/// An opened book.
#[derive(Debug)]
pub struct Session<'a> {
    reader: Reader<'a>,
    counted: RefCell<Vec<Counted>>,
}

/// Opens `bytes` as a book, and counts the pages of its first chapter.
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
    let session = Session { reader, counted: RefCell::default() };
    // (If there is not even memory for that, its page will say so.)
    if session.count(0).is_err() {
        session.add(1, false);
    }
    Ok(session)
}

/// The features' bits as the protocol numbers them.
fn feature_bits(features: Features) -> u32 {
    let named = [
        (features.has_lost_pictures, "image-missing"),
        (features.is_cut, "text-missing"),
        (features.has_formulas, "formulas"),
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

/// A length in points as thousandths.
fn milli(points: f64) -> u32 {
    /// More than any page has.
    const MOST: f64 = 1e9;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "held to what fits"
    )]
    let milli = (points * 1000.0).round().clamp(0.0, MOST) as u32;
    milli
}

impl Session<'_> {
    /// The reply that announces the opened book.
    #[must_use]
    pub fn opened(&self) -> Reply {
        let pages = self.pages();
        Reply::Opened {
            pages,
            repaired: false,
            encrypted: false,
            grows: self.reader.chapters() > 1,
        }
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
        self.told(chapter)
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
            Request::Password(_) | Request::Go | Request::Quit | Request::Needle(_) => None,
            Request::Count { chapter } => or_failed(chapter, self.count(index(chapter))),
            Request::Known { first, pages } => or_failed(first, self.take(index(first), pages)),
            Request::Geometry { page } => {
                let (width, height) = self.reader.page_size();
                let (width_milli, height_milli) = (milli(width), milli(height));
                let known = if page < self.pages() { Ok(()) } else { Err(Failure::NoSuchPage) };
                or_failed(page, known.map(|()| Reply::Geometry { page, width_milli, height_milli }))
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
            Request::LinkAt { page, .. } => Some(Reply::NoLink { page }),
            Request::Entry { entry } => Some(Reply::NoEntry { entry }),
            Request::Layer { line } | Request::Switch { line, .. } => Some(Reply::NoLayer { line }),
            Request::Select { page, .. } => Some(Reply::Part { page, boxes: 0, len: 0 }),
            Request::Find { page } => Some(Reply::Found { page, count: 0 }),
            Request::Address { page, .. } | Request::Match { page, .. } => bad(page),
            Request::Title { entry, .. } => bad(entry),
            Request::LayerName { line, .. } => bad(line),
            Request::Box { index } => bad(index),
            Request::Selected { .. } => bad(0),
        }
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
