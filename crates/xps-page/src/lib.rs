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
//! Draws the pages of an XPS document (docs/plan-xps.md §6; ECMA-388).
//!
//! A page is drawn as the standard says or not at all: what cannot be read, and what runs out of work or memory, is
//! an error of that page, for a picture that lacks something would show what the missing thing was meant to cover.
//! Two things only are drawn otherwise and named instead ([`Features`]): pictures and fonts that are missing or broken.
//!
//! Lengths are in units of 1/96 inch, as in the format; places go from the top left.

mod brushes;
mod colour;
mod fonts;
mod paint;
mod pictures;
mod reading;
mod shapes;
mod text;

use std::cell::{OnceCell, RefCell};
use std::fmt;

use fonts::Fonts;
use mainsheet_raster::{Budget, Pixmap, Transform};
use mainsheet_xps_syntax::{Attribute, Meter, Package, Page, Places, values};
use pictures::Pictures;

pub use mainsheet_xps_syntax::{Bookmark, Error as SyntaxError, Target, ZipError};
pub use reading::Said;

/// Units of the format to the inch.
const UNITS_PER_INCH: f64 = 96.0;
/// Points to the inch.
const POINTS_PER_INCH: f64 = 72.0;

/// Work allowed for opening a document, in units of about a nanosecond. The largest file of the corpus takes 40 million.
const OPEN_WORK: u64 = 1 << 32;
/// Work allowed for reading a page: its markup, whose limit is 32 MB, takes a third of it at most.
const PAGE_WORK: u64 = 1 << 31;
/// Units of work for each byte of a value that is read from its text, whenever it is.
pub(crate) const READ_WORK: usize = 8;
/// Work allowed for drawing a page, and more for each of its pixels, as for PDF (docs/plan.md §5).
pub const DRAW_WORK: u64 = 1 << 29;
const PIXEL_WORK: u64 = 64;
/// Work allowed for decoding the pictures of a page. One of the corpus has 21 megapixels of small ones, which are counted as
/// a quarter of this.
const PICTURE_WORK: u64 = 1 << 31;

/// Why a page is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It is not as the standard has it, or not there.
    Syntax(SyntaxError),
    /// It takes more work than a page may.
    Exhausted,
    /// Its size, or what of it is asked for, is too large.
    TooLarge,
    OutOfMemory,
}

impl From<mainsheet_picture::Error> for Error {
    fn from(why: mainsheet_picture::Error) -> Self {
        match why {
            mainsheet_picture::Error::Exhausted => Self::Exhausted,
            mainsheet_picture::Error::OutOfMemory => Self::OutOfMemory,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(e) => e.fmt(f),
            Self::Exhausted => f.write_str("the page takes too much work"),
            Self::TooLarge => f.write_str("the page is too large"),
            Self::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}

impl From<SyntaxError> for Error {
    fn from(e: SyntaxError) -> Self {
        match e {
            SyntaxError::WorkLimit => Self::Exhausted,
            SyntaxError::OutOfMemory => Self::OutOfMemory,
            SyntaxError::NotXps
            | SyntaxError::Zip(_)
            | SyntaxError::Xml(_)
            | SyntaxError::Refused(_)
            | SyntaxError::Missing(_)
            | SyntaxError::Limit(_) => Self::Syntax(e),
        }
    }
}

impl From<mainsheet_raster::Exhausted> for Error {
    fn from(_e: mainsheet_raster::Exhausted) -> Self {
        Self::Exhausted
    }
}

/// What a page has that is not drawn as it should be.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a thing of its own, and any may go with any"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// A font is missing, broken, or not of the type it is said to be: boxes stand for its letters.
    pub font_missing: bool,
    /// A picture is missing or broken, or of a kind that is not read: a grey box stands for it.
    pub image: bool,
    /// The same for one in JPEG XR, which is known and not read.
    pub jpeg_xr: bool,
    /// A colour or a picture by a profile that is not used: it is taken by the number of its channels.
    pub special_colour: bool,
}

/// The part of a page that is asked for, in device pixels from its top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A page, or a part of it, as drawn.
#[derive(Debug)]
pub struct Rendered {
    pub pixmap: Pixmap,
    pub features: Features,
    /// The work it took.
    pub work: u64,
}

/// An opened document.
#[derive(Debug)]
pub struct Document<'a> {
    package: Package<'a>,
    /// The page read last: its size is asked for, and then its picture.
    read: RefCell<Option<(usize, Page)>>,
    fonts: RefCell<Fonts>,
    pictures: RefCell<Pictures>,
    /// The names that links and bookmarks lead to, once one was asked for.
    places: OnceCell<Places>,
}

/// Whether a file that is no XPS document is a book.
#[must_use]
pub fn is_book(data: &[u8]) -> bool {
    mainsheet_xps_syntax::is_book(data, &mut Meter::new(OPEN_WORK))
}

impl<'a> Document<'a> {
    /// Opens `data`, and finds its pages.
    ///
    /// # Errors
    /// Whatever is wrong with the file as a whole.
    pub fn open(data: &'a [u8]) -> Result<Self, SyntaxError> {
        let package = Package::open(data, &mut Meter::new(OPEN_WORK))?;
        Ok(Self {
            package,
            read: RefCell::new(None),
            fonts: RefCell::default(),
            pictures: RefCell::default(),
            places: OnceCell::new(),
        })
    }

    #[must_use]
    pub fn pages(&self) -> usize {
        self.package.pages().len()
    }

    /// Asks `question` of a page, which is read unless it was the last one.
    fn with_page<T>(
        &self,
        number: usize,
        meter: &mut Meter,
        question: impl FnOnce(&Page, &mut Meter) -> Result<T, Error>,
    ) -> Result<T, Error> {
        // Never busy: one question is answered at a time.
        let mut read = self.read.try_borrow_mut().map_err(|_e| Error::OutOfMemory)?;
        if read.as_ref().is_none_or(|(known, _)| *known != number) {
            // The old one first: there need not be room for both.
            *read = None;
            *read = Some((number, self.package.page(number, meter)?));
        }
        match read.as_ref() {
            Some((_, page)) => question(page, meter),
            None => Err(Error::OutOfMemory),
        }
    }

    /// The width and height of a page, counted from 0, in points.
    ///
    /// # Errors
    /// Any [`Error`]: the page is read for it.
    pub fn size(&self, number: usize) -> Result<(f64, f64), Error> {
        let points = POINTS_PER_INCH / UNITS_PER_INCH;
        self.with_page(number, &mut Meter::new(PAGE_WORK), |page, _| {
            size_of(page).map(|(width, height)| (width * points, height * points))
        })
    }

    /// What a page says and where it leads.
    ///
    /// # Errors
    /// Any [`Error`]: a page that cannot be drawn may still be read, and the other way round.
    pub fn read(&self, number: usize) -> Result<Said, Error> {
        self.with_page(number, &mut Meter::new(PAGE_WORK), |page, _| {
            let mut fonts = self.fonts.try_borrow_mut().map_err(|_e| Error::OutOfMemory)?;
            reading::read(&self.package, page, &mut fonts, &mut Budget::new(DRAW_WORK))
        })
    }

    fn places(&self) -> Result<&Places, SyntaxError> {
        if self.places.get().is_none() {
            // Not set yet, as just seen.
            let _ignored = self.places.set(self.package.places(&mut Meter::new(OPEN_WORK))?);
        }
        self.places.get().ok_or(SyntaxError::OutOfMemory)
    }

    /// Where a link of a page leads; `None` if there is no such link.
    ///
    /// # Errors
    /// As for opening the document: its lists are read once more.
    pub fn target(&self, said: &Said, link: usize) -> Result<Option<Target>, Error> {
        let Some(link) = said.links.get(link) else { return Ok(None) };
        Ok(Some(self.package.target(self.places()?, link.from, &link.reference)?))
    }

    /// The document's bookmarks, in their order.
    ///
    /// # Errors
    /// As [`Document::target`].
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>, Error> {
        Ok(self.package.bookmarks(self.places()?, &mut Meter::new(OPEN_WORK))?)
    }

    /// Draws a part of a page, on white paper.
    ///
    /// # Errors
    /// Any [`Error`]; nothing is shown then.
    pub fn render(&self, number: usize, dpi: f64, viewport: Viewport) -> Result<Rendered, Error> {
        self.render_within(number, dpi, viewport, DRAW_WORK)
    }

    /// [`Document::render`] with another allowance of work.
    ///
    /// # Errors
    /// As [`Document::render`].
    pub fn render_within(
        &self,
        number: usize,
        dpi: f64,
        viewport: Viewport,
        work: u64,
    ) -> Result<Rendered, Error> {
        if !(dpi.is_finite() && dpi > 0.0) {
            return Err(Error::TooLarge);
        }
        let pixels = u64::from(viewport.width).saturating_mul(viewport.height.into());
        let allowed = work.saturating_add(pixels.saturating_mul(PIXEL_WORK));
        let mut meter = Meter::new(PAGE_WORK);
        let scale = dpi / UNITS_PER_INCH;
        let to_device =
            Transform::new(scale, 0.0, 0.0, scale, -f64::from(viewport.x), -f64::from(viewport.y));
        self.with_page(number, &mut meter, |page, meter| {
            let mut fonts = self.fonts.try_borrow_mut().map_err(|_e| Error::OutOfMemory)?;
            let mut pictures = self.pictures.try_borrow_mut().map_err(|_e| Error::OutOfMemory)?;
            let budget = Budget::new(allowed);
            let source = paint::Source {
                package: &self.package,
                page,
                fonts: &mut fonts,
                pictures: &mut pictures,
                decoding: Budget::new(PICTURE_WORK.min(allowed.saturating_mul(4))),
            };
            let mut rendered = paint::page(source, &to_device, viewport, budget)?;
            rendered.work = rendered.work.saturating_add(meter.used());
            Ok(rendered)
        })
    }
}

fn size_of(page: &Page) -> Result<(f64, f64), Error> {
    let side = |attribute| {
        let text = page.tree.attribute(page.root, attribute);
        // Both are there, and are numbers of at least 1: the schema says so.
        text.and_then(values::number).ok_or(Error::TooLarge)
    };
    Ok((side(Attribute::Width)?, side(Attribute::Height)?))
}
