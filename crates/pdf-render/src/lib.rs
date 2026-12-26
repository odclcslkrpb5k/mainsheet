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
//! What the PDF render helper does once confined (docs/plan.md §4): open the document, answer
//! the viewer's requests one at a time, and render pages into the shared framebuffer. Nothing
//! here makes a syscall; `main` does the lockdown and the reading and writing of frames.

mod reading;

use std::cell::{OnceCell, RefCell};

use crate::reading::{Reading, points, unit_of};
use mainsheet_ipc::{
    Failure, LayerState, MAX_ADDRESS, MAX_NAME, MAX_TITLE, Piece, Place, Refusal, Reply, Request,
    feature_bit,
};
use mainsheet_pdf_interp::{
    Entry, Features, Layer, Links, Listed, Options, PageText, RenderError, Switched, Target,
    Viewport, layers, outline, page_extent, render_switched,
};
use mainsheet_pdf_syntax::{Document, Error, Limits, Page};

/// How far into the file `%PDF-` may start: the first KiB, as Acrobat, `PDFium` and `MuPDF`
/// accept (docs/plan.md §5).
const MAGIC_WINDOW: usize = 1024;

/// The highest resolution a viewer may ask for, in thousandths of a dot per inch: 9600 dpi, a
/// zoom of over 13000% on a 72 dpi screen. Beyond it a page is only ever seen through a
/// viewport, which the framebuffer bounds anyway; the cap keeps the page's device transform
/// in a sane range.
const MAX_DPI_MILLI: u32 = 9_600_000;

/// Bytes per framebuffer pixel: blue, green, red and one unused byte (X's 24-bit depth in a
/// 32-bit pixel).
const BYTES_PER_PIXEL: usize = 4;

/// An opened document and its pages.
#[derive(Debug)]
pub struct Session<'a> {
    doc: Document<'a>,
    pages: Vec<Page>,
    links: RefCell<Option<Known>>,
    /// Read when it is first asked for.
    outline: OnceCell<Vec<Entry>>,
    reading: RefCell<Reading>,
    /// What the reader has switched, and the list of layers as it is then, once it was asked for.
    switched: RefCell<Switched>,
    layers: RefCell<Option<Vec<Listed>>>,
}

/// What was last asked about links: a pointer that moves over a page asks again and again.
#[derive(Debug)]
struct Known {
    page: u32,
    links: Links,
    /// Where one of them leads.
    target: Option<(usize, Target)>,
}

/// Whether `bytes` start like a PDF within [`MAGIC_WINDOW`].
#[must_use]
pub fn looks_like_pdf(bytes: &[u8]) -> bool {
    let window = bytes.get(..MAGIC_WINDOW).unwrap_or(bytes);
    window.windows(5).any(|w| w == b"%PDF-")
}

/// Opens `bytes` as a PDF, with `password` if it needs one (empty if none was given).
///
/// # Errors
/// The [`Refusal`] to send the viewer.
pub fn open<'a>(bytes: &'a [u8], password: &[u8]) -> Result<Session<'a>, Refusal> {
    if !looks_like_pdf(bytes) {
        return Err(Refusal::NotThisFormat);
    }
    let doc = Document::open_with(bytes, Limits::default(), password).map_err(|why| match why {
        Error::Locked => Refusal::Locked,
        Error::UnknownEncryption => Refusal::UnknownEncryption,
        Error::UnexpectedEnd
        | Error::Unexpected
        | Error::TooDeep
        | Error::TooLarge
        | Error::NotAnObject
        | Error::WrongObject
        | Error::BadXref
        | Error::BadObjectStream
        | Error::Cycle
        | Error::NoCatalog
        | Error::NoPages => Refusal::Unreadable,
    })?;
    let pages = doc.pages().map_err(|_e| Refusal::NoPages)?;
    if pages.is_empty() {
        return Err(Refusal::NoPages);
    }
    Ok(Session {
        doc,
        pages,
        links: RefCell::new(None),
        outline: OnceCell::new(),
        reading: RefCell::default(),
        switched: RefCell::default(),
        layers: RefCell::default(),
    })
}

/// The features' bits as the protocol numbers them.
#[must_use]
pub fn feature_bits(features: Features) -> u32 {
    features.iter().filter_map(|f| feature_bit(f.name())).fold(0, |all, bit| all | bit)
}

/// The answer to request `id` that makes no sense.
fn bad(id: u32) -> Reply {
    Reply::Failed { id, why: Failure::BadRequest }
}

/// A length in points as thousandths, saturating.
fn milli(points: f64) -> u32 {
    let scaled = (points * 1000.0).round();
    if scaled >= f64::from(u32::MAX) {
        u32::MAX
    } else if scaled > 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above to be positive and below u32::MAX"
        )]
        let v = scaled as u32;
        v
    } else {
        0
    }
}

impl Session<'_> {
    /// The reply that announces the opened document.
    #[must_use]
    pub fn opened(&self) -> Reply {
        Reply::Opened {
            pages: u32::try_from(self.pages.len()).unwrap_or(u32::MAX),
            repaired: self.doc.was_repaired(),
            encrypted: self.doc.is_encrypted(),
        }
    }

    fn page(&self, page: u32) -> Option<&Page> {
        self.pages.get(usize::try_from(page).ok()?)
    }

    /// The answer to `request`, rendering into `framebuffer` if asked to. `None` for requests
    /// that have no answer (`Password` and `Go` once it is open, which are ignored, and `Quit`,
    /// which `main` handles).
    pub fn handle(&self, request: Request, framebuffer: &mut [u8]) -> Option<Reply> {
        match request {
            Request::Password(_) | Request::Go | Request::Quit => None,
            Request::Needle(piece) => {
                self.reading.try_borrow_mut().ok()?.needle(piece.bytes());
                None
            }
            Request::Select { page, from, to, unit } => Some(self.read(page, |reading| {
                let part = reading.text.between(points(from), points(to), unit_of(unit));
                reading.show(page, part)
            })),
            Request::Find { page } => Some(self.read(page, |reading| reading.find(page))),
            Request::Match { page, index } => Some(self.read(page, |reading| {
                let found = usize::try_from(index).ok().and_then(|i| reading.found.get(i)).cloned();
                found.map_or(bad(page), |part| reading.show(page, part))
            })),
            Request::Box { index } => {
                Some(self.reading.try_borrow().ok()?.shown(index).unwrap_or(bad(index)))
            }
            Request::Selected { from } => {
                Some(self.reading.try_borrow().ok()?.said(from).map_or(bad(0), Reply::Text))
            }
            Request::Geometry { page } => Some(match self.page(page) {
                None => Reply::Failed { id: page, why: Failure::NoSuchPage },
                Some(p) => match page_extent(p) {
                    Some((w, h)) => {
                        Reply::Geometry { page, width_milli: milli(w), height_milli: milli(h) }
                    }
                    None => Reply::Failed { id: page, why: Failure::TooLarge },
                },
            }),
            Request::LinkAt { page, x_milli, y_milli } => {
                Some(self.link_at(page, f64::from(x_milli) / 1000.0, f64::from(y_milli) / 1000.0))
            }
            Request::Entry { entry } => Some(self.entry(entry)),
            Request::Title { entry, from } => Some(self.title(entry, from)),
            Request::Layer { line } => Some(self.layer(line)),
            Request::LayerName { line, from } => Some(self.layer_name(line, from)),
            Request::Switch { line, shown } => {
                self.switch(line, shown);
                Some(self.layer(line))
            }
            Request::Address { page, link, from } => Some(self.address(page, link, from)),
            Request::Render { id, page, dpi_milli, x, y, width, height } => {
                let viewport = Viewport { x, y, width, height };
                Some(match self.render(page, dpi_milli, viewport, framebuffer) {
                    Ok(done) => done.reply(id),
                    Err(why) => Reply::Failed { id, why },
                })
            }
        }
    }

    /// Asks `question` of the links of `page`, read once however often it is asked about.
    fn of_links<T>(&self, page: u32, question: impl FnOnce(&mut Known) -> T) -> Option<T> {
        let place = self.page(page)?;
        // Never busy: one request is answered at a time.
        let mut known = self.links.try_borrow_mut().ok()?;
        if known.as_ref().is_none_or(|k| k.page != page) {
            self.doc.begin_render();
            let links = Links::switched(&self.doc, place, &*self.switched.try_borrow().ok()?);
            *known = Some(Known { page, links, target: None });
        }
        let known = known.as_mut()?;
        Some(question(known))
    }

    fn target<'k>(&self, known: &'k mut Known, link: usize) -> Option<&'k Target> {
        if known.target.as_ref().is_none_or(|(of, _)| *of != link) {
            self.doc.begin_render();
            let target = known.links.target(&self.doc, &self.pages, link)?;
            known.target = Some((link, target));
        }
        known.target.as_ref().map(|(_, target)| target)
    }

    /// The answer to a request about the text of `page`.
    fn read(&self, page: u32, answer: impl FnOnce(&mut Reading) -> Reply) -> Reply {
        let nowhere = Reply::Failed { id: page, why: Failure::NoSuchPage };
        // Never busy: one request is answered at a time.
        let busy = (self.reading.try_borrow_mut(), self.switched.try_borrow());
        let (Some(place), (Ok(mut reading), Ok(switched))) = (self.page(page), busy) else {
            return nowhere;
        };
        reading.turn_to(page, || PageText::switched(&self.doc, place, &switched));
        answer(&mut reading)
    }

    fn of_outline(&self, entry: u32) -> Option<&Entry> {
        if self.outline.get().is_none() {
            self.doc.begin_render();
            // Not set yet, as just seen.
            let _ignored = self.outline.set(outline(&self.doc, &self.pages));
        }
        self.outline.get()?.get(usize::try_from(entry).ok()?)
    }

    fn entry(&self, entry: u32) -> Reply {
        let Some(found) = self.of_outline(entry) else { return Reply::NoEntry { entry } };
        let place = found.place.and_then(|(page, top)| {
            Some(Place { page: u32::try_from(page).ok()?, top_milli: milli(top) })
        });
        // Its characters are counted where it is read, 4 bytes each at most.
        let len = u32::try_from(found.title.len().min(MAX_TITLE)).unwrap_or(0);
        Reply::Entry { entry, depth: found.depth, len, place }
    }

    fn title(&self, entry: u32, from: u32) -> Reply {
        let title = self.of_outline(entry).map_or_default(|e| e.title.as_bytes());
        let rest = usize::try_from(from).ok().and_then(|from| title.get(from..));
        let bad = Reply::Failed { id: entry, why: Failure::BadRequest };
        rest.and_then(Piece::first).map_or(bad, Reply::Text)
    }

    /// Asks `question` of line `line` of the list of layers.
    fn of_layers<T>(&self, line: u32, question: impl FnOnce(&Listed) -> T) -> Option<T> {
        // Never busy: one request is answered at a time.
        let mut known = self.layers.try_borrow_mut().ok()?;
        if known.is_none() {
            self.doc.begin_render();
            *known = Some(layers(&self.doc, &*self.switched.try_borrow().ok()?));
        }
        known.as_ref()?.get(usize::try_from(line).ok()?).map(question)
    }

    fn layer(&self, line: u32) -> Reply {
        let answer = self.of_layers(line, |listed| {
            let state = match listed.layer {
                None => LayerState::Heading,
                Some(Layer { shown, locked, .. }) => LayerState::Layer { shown, locked },
            };
            // Its characters are counted where it is read, 4 bytes each at most.
            let len = u32::try_from(listed.name.len().min(MAX_NAME)).unwrap_or(0);
            Reply::Layer { line, depth: listed.depth, len, state }
        });
        answer.unwrap_or(Reply::NoLayer { line })
    }

    fn layer_name(&self, line: u32, from: u32) -> Reply {
        let piece = self.of_layers(line, |listed| {
            Piece::first(listed.name.as_bytes().get(usize::try_from(from).ok()?..)?)
        });
        piece.flatten().map_or(bad(line), Reply::Text)
    }

    /// Has the layer on line `line` shown, or not, in all that is asked from now on.
    fn switch(&self, line: u32, shown: bool) {
        let Some(Some(layer)) = self.of_layers(line, |listed| listed.layer) else { return };
        if let Ok(mut switched) = self.switched.try_borrow_mut() {
            self.doc.begin_render();
            switched.switch(&self.doc, layer, shown);
        }
        // What was read before may hold what is hidden now, or lack what shows.
        // (Never busy, here either.)
        if let Ok(mut layers) = self.layers.try_borrow_mut() {
            *layers = None;
        }
        if let Ok(mut links) = self.links.try_borrow_mut() {
            *links = None;
        }
        if let Ok(mut reading) = self.reading.try_borrow_mut() {
            *reading = Reading::default();
        }
    }

    fn link_at(&self, page: u32, x: f64, y: f64) -> Reply {
        let answer = self.of_links(page, |known| {
            let index = known.links.at(x, y)?;
            let link = u32::try_from(index).ok()?;
            let elsewhere = Reply::Elsewhere { page, link };
            Some(match self.target(known, index)? {
                Target::Page { page: to, top } => u32::try_from(*to).map_or(elsewhere, |to| {
                    Reply::ToPage { page, link, to, top_milli: milli(*top) }
                }),
                Target::Address(address) => match u32::try_from(address.len()) {
                    Ok(len) if (1..=MAX_ADDRESS).contains(&address.len()) => {
                        Reply::ToAddress { page, link, len }
                    }
                    _ => elsewhere,
                },
                Target::Elsewhere => elsewhere,
            })
        });
        match answer {
            None => Reply::Failed { id: page, why: Failure::NoSuchPage },
            Some(None) => Reply::NoLink { page },
            Some(Some(reply)) => reply,
        }
    }

    fn address(&self, page: u32, link: u32, from: u32) -> Reply {
        let piece = self.of_links(page, |known| {
            let link = usize::try_from(link).ok()?;
            let Target::Address(address) = self.target(known, link)? else { return None };
            Piece::first(address.get(usize::try_from(from).ok()?..)?)
        });
        match piece {
            None => Reply::Failed { id: page, why: Failure::NoSuchPage },
            Some(None) => Reply::Failed { id: page, why: Failure::BadRequest },
            Some(Some(piece)) => Reply::Text(piece),
        }
    }

    fn render(
        &self,
        page: u32,
        dpi_milli: u32,
        viewport: Viewport,
        framebuffer: &mut [u8],
    ) -> Result<Done, Failure> {
        let p = self.page(page).ok_or(Failure::NoSuchPage)?;
        if dpi_milli == 0
            || dpi_milli > MAX_DPI_MILLI
            || viewport.width == 0
            || viewport.height == 0
        {
            return Err(Failure::BadRequest);
        }
        let capacity = framebuffer.len() / BYTES_PER_PIXEL;
        let wanted = usize::try_from(viewport.width)
            .ok()
            .and_then(|w| w.checked_mul(usize::try_from(viewport.height).ok()?));
        if wanted.is_none_or(|n| n > capacity) {
            return Err(Failure::TooLarge);
        }
        let options = Options {
            dpi: f64::from(dpi_milli) / 1000.0,
            viewport: Some(viewport),
            max_pixels: u64::try_from(capacity).unwrap_or(u64::MAX),
            ..Options::default()
        };
        // Never busy: one request is answered at a time.
        let switched = self.switched.try_borrow().map_err(|_e| Failure::BadRequest)?;
        let rendered = render_switched(&self.doc, p, &options, &switched).map_err(|e| match e {
            RenderError::TooLarge => Failure::TooLarge,
            RenderError::OutOfMemory => Failure::OutOfMemory,
        })?;
        let pixmap = &rendered.pixmap;
        let pixels = pixmap.data().as_chunks::<3>().0;
        let out = framebuffer.as_chunks_mut::<BYTES_PER_PIXEL>().0;
        if pixels.len() > out.len() {
            return Err(Failure::TooLarge);
        }
        for (dst, &[r, g, b]) in out.iter_mut().zip(pixels) {
            *dst = [b, g, r, 0];
        }
        Ok(Done {
            width: pixmap.width(),
            height: pixmap.height(),
            features: feature_bits(rendered.features),
            work: rendered.work,
        })
    }
}

/// A finished render.
struct Done {
    width: u32,
    height: u32,
    features: u32,
    work: u64,
}

impl Done {
    fn reply(&self, id: u32) -> Reply {
        Reply::Rendered {
            id,
            width: self.width,
            height: self.height,
            features: self.features,
            work: self.work,
        }
    }
}
