//! A book that is read: its chapters are laid out when they are asked for, and painted page by page (docs/plan-epub.md §4).

use crate::paint::Outlines;
use crate::places::{Places, Tops};
use crate::saying::{Said, Saying};
use crate::shelf::{Named, Shelf};
use crate::walk::{Window, pixels, walk};
use crate::{
    Boxes, Cuts, Error, Flow, FontFiles, KeptFonts, Look, Page, Painter, Picture, Room, Styled,
};
use mainsheet_css::{Base, Meter, Px, Rules};
use mainsheet_epub_syntax::{Book, Error as SyntaxError, Kind, MAX_CHAPTER, PartId, Tree};
use mainsheet_raster::{Budget, Pixmap, Rgb};
use std::cell::RefCell;

/// A page is 6 by 9 inches, and three quarters of an inch are free on each side (docs/plan-epub.md D1). In pixels of CSS, 96 to the inch.
const PAGE: (u16, u16) = (576, 864);
const MARGIN: u16 = 72;
/// Letters of 12 points.
const LETTERS: u16 = 16;
/// Pixels of CSS to the inch, and points.
const PX_PER_INCH: f64 = 96.0;
const POINTS_PER_INCH: f64 = 72.0;
/// Points to a pixel of CSS.
const POINT: f64 = POINTS_PER_INCH / PX_PER_INCH;

/// The work that reading the book's list may take, and a chapter: that much and more for each of its bytes. A unit is under a nanosecond.
/// (The dearest chapters of 121 books take a tenth of the first.)
const OPEN_WORK: u64 = 1 << 32;
const CHAPTER_WORK: u64 = 1 << 32;
const BYTE_WORK: u64 = 1 << 10;
/// The work that painting a page may take.
const PAINT_WORK: u64 = 1 << 32;
/// How many chapters are kept laid out: the one that is shown, and the one that was asked about besides.
const KEPT: usize = 2;
/// The most pixels of a picture of a page, as for PDF.
const MOST_PIXELS: u64 = 1 << 28;

/// Why a page cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    NoSuchPage,
    /// The chapter cannot be laid out, or takes more work than one may.
    Unreadable,
    TooLarge,
    OutOfMemory,
}

/// What there is to say about a page that is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// A picture is missing, broken, or of a kind that is not shown.
    pub has_lost_pictures: bool,
    /// The chapter is cut: what comes behind a fault in it is not shown.
    pub is_cut: bool,
    /// Formulas are written in a row.
    pub has_formulas: bool,
}

/// The part of a page that is asked for, in pixels of the device.
#[derive(Debug, Clone, Copy)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A page, or a part of it, painted.
#[derive(Debug)]
pub struct Rendered {
    pub pixmap: Pixmap,
    pub features: Features,
    pub work: u64,
}

/// A chapter that is laid out.
#[derive(Debug)]
struct Laid {
    styled: Styled,
    boxes: Boxes,
    files: FontFiles,
    flow: Flow,
    pictures: Named,
    pages: Vec<Page>,
    places: Places,
    /// How far down each thing stands, once that was asked about.
    tops: Option<Tops>,
    /// What was read of its fonts, from one page to the next.
    outlines: Outlines,
    is_cut: bool,
}

/// Where a link leads.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// To a page of a chapter, and how far down it, in points.
    Place { chapter: usize, page: u32, top: f64 },
    /// To an address that is not in the book, as it is written.
    Address(String),
    /// To something that is not there.
    Elsewhere,
}

/// A line of the book's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// How deep it stands, from 0.
    pub level: u32,
    pub text: String,
    /// The chapter it leads to, and the name of a place in that, which may be empty.
    pub to: Option<(usize, String)>,
}

/// A book open to be read.
#[derive(Debug)]
pub struct Reader<'b> {
    book: Book<'b>,
    own: Rules,
    fonts: RefCell<KeptFonts>,
    shelf: RefCell<Shelf>,
    /// The one that was painted last stands first. `Err` for one that cannot be laid out.
    laid: RefCell<Vec<(PartId, Result<Laid, Trouble>)>>,
}

fn trouble(error: Error) -> Trouble {
    match error {
        Error::OutOfMemory
        | Error::Part(SyntaxError::OutOfMemory)
        | Error::Styles(mainsheet_css::Error::OutOfMemory) => Trouble::OutOfMemory,
        Error::Styles(_) | Error::Part(_) | Error::Limit(_) => Trouble::Unreadable,
    }
}

fn px(pixels: u16) -> Px {
    Px::from_whole(pixels)
}

impl<'b> Reader<'b> {
    /// Opens a book.
    ///
    /// # Errors
    /// Why it is none, or is not shown.
    pub fn open(data: &'b [u8]) -> Result<Self, SyntaxError> {
        let mut meter = Meter::new(OPEN_WORK);
        let book = Book::open(data, &mut meter)?;
        // (These are ours, and always the same.)
        let own = Rules::new(&mut Meter::new(OPEN_WORK)).map_err(|_e| SyntaxError::WorkLimit)?;
        Ok(Self {
            book,
            own,
            fonts: RefCell::default(),
            shelf: RefCell::default(),
            laid: RefCell::default(),
        })
    }

    /// How many chapters there are.
    #[must_use]
    pub fn chapters(&self) -> usize {
        self.book.chapters().len()
    }

    /// The size of every page, in points.
    #[must_use]
    pub fn page_size(&self) -> (f64, f64) {
        let points = |pixels: u16| f64::from(pixels) * POINT;
        (points(PAGE.0), points(PAGE.1))
    }

    /// How many pages a chapter has. One that cannot be shown has one, which says so.
    ///
    /// # Errors
    /// [`Trouble::OutOfMemory`]; [`Trouble::NoSuchPage`] if there is no such chapter.
    pub fn pages(&self, chapter: usize) -> Result<u32, Trouble> {
        match self.with(chapter, false, |laid| Ok(laid.pages.len())) {
            Ok(count) => Ok(u32::try_from(count).unwrap_or(u32::MAX).max(1)),
            Err(why @ (Trouble::OutOfMemory | Trouble::NoSuchPage)) => Err(why),
            Err(Trouble::Unreadable | Trouble::TooLarge) => Ok(1),
        }
    }

    /// Lays a chapter out, if it is not, and asks something of it.
    fn with<T>(
        &self,
        chapter: usize,
        is_shown: bool,
        ask: impl FnOnce(&mut Laid) -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        let chapter = self.book.chapters().get(chapter).ok_or(Trouble::NoSuchPage)?;
        let part = chapter.part.ok_or(Trouble::Unreadable)?;
        // Never busy: one thing is asked at a time.
        let mut all = self.laid.try_borrow_mut().map_err(|_e| Trouble::Unreadable)?;
        if let Some(at) = all.iter().position(|(known, _)| *known == part) {
            if is_shown {
                all.get_mut(..=at).unwrap_or_default().rotate_right(1);
            }
        } else {
            // The old one first: there need not be room for both.
            all.truncate(KEPT.saturating_sub(1));
            let laid = self.lay_out(part);
            // (For want of memory once is not for ever.)
            if laid.as_ref().err() == Some(&Trouble::OutOfMemory) {
                return Err(Trouble::OutOfMemory);
            }
            let at = if is_shown { 0 } else { all.len() };
            all.insert(at, (part, laid));
        }
        let (_, laid) =
            all.iter_mut().find(|(known, _)| *known == part).ok_or(Trouble::Unreadable)?;
        ask(laid.as_mut().map_err(|why| *why)?)
    }

    fn lay_out(&self, part: PartId) -> Result<Laid, Trouble> {
        let syntax = |error| trouble(Error::Part(error));
        if self.book.kind(part) != Kind::Xhtml {
            return Err(Trouble::Unreadable);
        }
        let (Ok(mut fonts), Ok(mut known)) =
            (self.fonts.try_borrow_mut(), self.shelf.try_borrow_mut())
        else {
            return Err(Trouble::Unreadable);
        };
        // What a chapter may cost depends on it alone, and on nothing that was read before (docs/plan-epub.md §5).
        let data = self.book.read(part, MAX_CHAPTER, &mut Meter::new(OPEN_WORK)).map_err(syntax)?;
        let bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let meter = &mut Meter::new(CHAPTER_WORK.saturating_add(bytes.saturating_mul(BYTE_WORK)));
        let tree = Tree::read(&data, meter).map_err(syntax)?;
        drop(data);
        let free = |all: u16| px(all.saturating_sub(MARGIN.saturating_mul(2)));
        let (width, height) = (free(PAGE.0), free(PAGE.1));
        let base = Base { letters: px(LETTERS), page: (width, height) };
        let styled =
            Styled::new((&self.book, part), &tree, (&self.own, base), meter).map_err(trouble)?;
        let boxes = Boxes::new(&tree, &styled, meter).map_err(trouble)?;
        let files = FontFiles::read(&self.book, &styled, &mut fonts, meter).map_err(trouble)?;
        let at = (&self.book, part);
        let pictures =
            Named::find(at, &tree, (&styled, &boxes), &mut known, meter).map_err(trouble)?;
        let places = Places::find(&tree, &boxes, meter).map_err(trouble)?;
        let is_cut = tree.cut().is_some();
        drop(tree);
        let natural = |picture: &Picture| {
            let (width, height) = pictures.size(picture)?;
            Some((Px::new(width.into()), Px::new(height.into())))
        };
        let room = Room { width, height, is_held: true };
        let flow = Flow::new((&boxes, &styled), &files, &natural, room, meter).map_err(trouble)?;
        let cuts = Cuts::new(&flow, (&boxes, &styled), height, meter).map_err(trouble)?;
        let (mut pages, is_all) = cuts.pages(meter).map_err(trouble)?;
        if pages.is_empty() {
            // One with nothing in it is an empty page: it has its place in the book.
            pages.push(Page { from: 0, to: height.parts().into(), after: 0, head: None });
        }
        let is_cut = is_cut || !is_all;
        let outlines = Outlines::default();
        Ok(Laid {
            styled,
            boxes,
            files,
            flow,
            pictures,
            pages,
            places,
            tops: None,
            outlines,
            is_cut,
        })
    }

    /// What a page says, and where its links are.
    ///
    /// # Errors
    /// Why it cannot be read.
    pub fn said(&self, (chapter, page): (usize, u32)) -> Result<Said, Trouble> {
        self.with(chapter, false, |laid| {
            let number = usize::try_from(page).map_err(|_e| Trouble::NoSuchPage)?;
            let &page = laid.pages.get(number).ok_or(Trouble::NoSuchPage)?;
            let margin = f64::from(MARGIN) * POINT;
            let look = Look { scale: POINT, left: margin, top: margin };
            let mut painter = Painter::new(&laid.flow, &laid.boxes, &laid.styled, &laid.files);
            let mut budget = Budget::new(PAINT_WORK);
            let mut saying = Saying::new(&mut painter, &laid.places, &mut budget);
            for (window, top, _) in Window::of(page, look) {
                // (The head of a table that is shown again is no text of this page.)
                if !window.is_head {
                    let done = walk(&laid.flow, window, (look, top), &mut saying);
                    done.map_err(|_e| Trouble::Unreadable)?;
                }
            }
            Ok(saying.done())
        })
    }

    /// Where a link of a chapter leads, by its number ([`Said::link_at`]).
    ///
    /// # Errors
    /// Why the chapter cannot be read.
    pub fn target(&self, chapter: usize, link: usize) -> Result<Target, Trouble> {
        let address =
            self.with(chapter, false, |laid| Ok(laid.places.address(link).map(str::to_owned)))?;
        let from = self.book.chapters().get(chapter).and_then(|chapter| chapter.part);
        let (Some(address), Some(from)) = (address, from) else { return Ok(Target::Elsewhere) };
        let found = self.book.follow(from, &address).map_err(|why| trouble(Error::Part(why)))?;
        let Some((part, name)) = found else {
            // (Whether it is one that may be followed is for the viewer to judge.)
            return Ok(Target::Address(address));
        };
        // (Of a chapter that stands in the book twice the first is meant, but for links within one.)
        let to = if part == from { Some(chapter) } else { self.chapter_of(part) };
        let Some(chapter) = to else { return Ok(Target::Elsewhere) };
        let (page, top) = self.place(chapter, name)?;
        Ok(Target::Place { chapter, page, top })
    }

    fn chapter_of(&self, part: PartId) -> Option<usize> {
        self.book.chapters().iter().position(|chapter| chapter.part == Some(part))
    }

    /// On which page of a chapter a place with this name is, and how far down that, in points. Its beginning if there is none.
    ///
    /// # Errors
    /// Why the chapter cannot be read.
    pub fn place(&self, chapter: usize, name: &str) -> Result<(u32, f64), Trouble> {
        if name.is_empty() {
            return Ok((0, 0.0));
        }
        let found = self.with(chapter, false, |laid| {
            let tops = laid.tops.get_or_insert_with(|| Tops::find(&laid.flow));
            let Some(top) = tops.of(&laid.places, name) else { return Ok((0, 0.0)) };
            // (What is left out between two pages is of the later one.)
            let behind = laid.pages.partition_point(|page| page.after <= top);
            let number = behind.saturating_sub(1);
            let from = laid.pages.get(number).map_or(0, |page| page.from);
            let down = pixels(top.saturating_sub(from).max(0)) + f64::from(MARGIN);
            Ok((u32::try_from(number).unwrap_or(0), down * POINT))
        });
        match found {
            // Its one page says what there is to say.
            Err(Trouble::Unreadable) => Ok((0, 0.0)),
            other => other,
        }
    }

    /// The contents of the book; none if it has none that can be read.
    #[must_use]
    pub fn headings(&self) -> Vec<Heading> {
        let found = self.book.headings(&mut Meter::new(OPEN_WORK)).unwrap_or_default();
        let heading = |heading: mainsheet_epub_syntax::Heading| {
            let to = heading.to.and_then(|(part, name)| Some((self.chapter_of(part)?, name)));
            Heading { level: heading.level, text: heading.text, to }
        };
        found.into_iter().map(heading).collect()
    }

    /// Paints a page of a chapter, or a part of it, at so many dots to the inch.
    ///
    /// # Errors
    /// Why it cannot be shown.
    pub fn render(
        &self,
        (chapter, page): (usize, u32),
        dpi: f64,
        viewport: Viewport,
    ) -> Result<Rendered, Trouble> {
        let Viewport { x, y, width, height } = viewport;
        if u64::from(width).saturating_mul(height.into()) > MOST_PIXELS {
            return Err(Trouble::TooLarge);
        }
        self.with(chapter, true, |laid| {
            let number = usize::try_from(page).map_err(|_e| Trouble::NoSuchPage)?;
            let &page = laid.pages.get(number).ok_or(Trouble::NoSuchPage)?;
            let mut known = self.shelf.try_borrow_mut().map_err(|_e| Trouble::Unreadable)?;
            let mut pictures = known.of(&self.book, &laid.pictures);
            let scale = dpi / PX_PER_INCH;
            let begin = |at: u32| f64::from(MARGIN) * scale - f64::from(at);
            let look = Look { scale, left: begin(x), top: begin(y) };
            let white = Rgb([u8::MAX; 3]);
            let mut pixmap = Pixmap::new(width, height, white).ok_or(Trouble::OutOfMemory)?;
            let outlines = std::mem::take(&mut laid.outlines);
            let mut painter =
                Painter::new(&laid.flow, &laid.boxes, &laid.styled, &laid.files).with(outlines);
            let mut budget = Budget::new(PAINT_WORK);
            let done = painter.page(page, look, &mut pixmap, &mut pictures, &mut budget);
            laid.outlines = painter.into_outlines();
            if pictures.is_out_of_memory {
                return Err(Trouble::OutOfMemory);
            }
            done.map_err(|_e| Trouble::Unreadable)?;
            let features = Features {
                has_lost_pictures: pictures.is_missing,
                is_cut: laid.is_cut,
                has_formulas: laid.boxes.has_formulas(),
            };
            let work = PAINT_WORK.saturating_sub(budget.remaining());
            Ok(Rendered { pixmap, features, work })
        })
    }
}
