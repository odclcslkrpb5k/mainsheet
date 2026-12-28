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

use mainsheet_ipc::{Failure, Refusal, Reply, Request, feature_bit};
use mainsheet_xps_page::{Document, Error, Features, Rendered, SyntaxError, Viewport};

/// The highest resolution a viewer may ask for, in thousandths of a dot per inch: 9600 dpi, as for PDF.
const MAX_DPI_MILLI: u32 = 9_600_000;

/// Bytes per framebuffer pixel: blue, green, red and one unused byte (X's 24-bit depth in a 32-bit pixel).
const BYTES_PER_PIXEL: usize = 4;

/// An opened document.
#[derive(Debug)]
pub struct Session<'a> {
    document: Document<'a>,
}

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
    Ok(Session { document })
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

/// A length in points as thousandths, saturating.
fn milli(points: f64) -> u32 {
    let scaled = (points * 1000.0).round().clamp(0.0, f64::from(u32::MAX));
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to u32::MAX, as just seen to; a number that is none becomes 0"
    )]
    let v = scaled as u32;
    v
}

impl Session<'_> {
    /// The reply that announces the opened document.
    #[must_use]
    pub fn opened(&self) -> Reply {
        let pages = u32::try_from(self.document.pages()).unwrap_or(u32::MAX);
        Reply::Opened { pages, repaired: false, encrypted: false }
    }

    /// A page's number, if there is one.
    fn page(&self, page: u32) -> Result<usize, Failure> {
        let number = usize::try_from(page).map_err(|_e| Failure::NoSuchPage)?;
        if number < self.document.pages() { Ok(number) } else { Err(Failure::NoSuchPage) }
    }

    /// The answer to `request`, drawing into `framebuffer` if asked to. `None` for requests that have no answer.
    /// (Links, bookmarks, selecting and searching are the plan's milestone X4: until then there are none.)
    pub fn handle(&self, request: Request, framebuffer: &mut [u8]) -> Option<Reply> {
        let bad = |id: u32| Some(Reply::Failed { id, why: Failure::BadRequest });
        match request {
            Request::Password(_) | Request::Go | Request::Quit | Request::Needle(_) => None,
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
