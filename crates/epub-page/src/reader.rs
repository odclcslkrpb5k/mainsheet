//! A book that is read: its chapters are laid out when they are asked for, and painted page by page (docs/plan-epub.md §4).

use crate::drawing::Chapter;
use crate::paint::{Outlines, PAPER, shade};
use crate::places::{Places, Tops};
use crate::saying::{Said, Saying};
use crate::shelf::{Named, Shelf};
use crate::walk::{Window, pixels, walk};
use crate::{
    Boxes, Cuts, Down, Error, Flow, FontFiles, KeptFonts, Look, Page, Painter, Picture, Room,
    Styled,
};
use mainsheet_css::{Base, Meter, Px, Rules};
use mainsheet_epub_syntax::{
    Book, Error as SyntaxError, Kind, Language, MAX_CHAPTER, Node, PartId, Tree,
};
use mainsheet_raster::{Budget, Pixmap};
use std::cell::{Cell, RefCell};

/// A page is 6 by 9 inches, and three quarters of an inch are free on each side (docs/plan-epub.md D1). In pixels of CSS, 96 to the inch.
const PAGE: (u16, u16) = (576, 864);
const MARGIN: u16 = 72;
/// A chapter that is nothing but a picture, which is its own part.
const ONE_PICTURE: &[u8] = b"<html xmlns='http://www.w3.org/1999/xhtml'><body style='margin: 0'><img src='#' style='display: block; margin: auto'/></body></html>";
/// Further down than anything stands on a page of fixed size.
const FAR_DOWN: Down = 1 << 40;
/// Letters of 12 points.
const LETTERS: u16 = 16;
/// Pixels of CSS to the inch, and points.
const PX_PER_INCH: f64 = 96.0;
const POINTS_PER_INCH: f64 = 72.0;
/// Points to a pixel of CSS.
const POINT: f64 = POINTS_PER_INCH / PX_PER_INCH;

/// The work that reading the book's list may take, and a chapter: that much and more for each of its bytes. A unit is under a nanosecond.
/// (The dearest chapters of 121 books take a fifth of the first.)
const OPEN_WORK: u64 = 1 << 32;
const CHAPTER_WORK: u64 = 1 << 31;
const BYTE_WORK: u64 = 1 << 7;
/// The work that painting a page may take.
const PAINT_WORK: u64 = 1 << 31;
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a thing of its own, and any may go with any"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// A picture is missing, broken, or of a kind that is not shown.
    pub has_lost_pictures: bool,
    /// The chapter is cut: what comes behind a fault in it is not shown.
    pub is_cut: bool,
    /// Formulas are written in a row.
    pub has_formulas: bool,
    /// Letters that no font has are shown as empty boxes.
    pub lacks_letters: bool,
    /// It is the first page of a book that the file has in other versions too.
    pub has_others: bool,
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

/// The paper that a chapter is laid out on, in pixels of CSS.
#[derive(Debug, Clone, Copy)]
struct Sheet {
    size: (u16, u16),
    /// What is free on each side.
    margin: u16,
    /// How many times larger than it is written everything between the margins is shown: with larger letters there is less room, in
    /// the book's own pixels.
    zoom: f64,
}

impl Sheet {
    const ORDINARY: Self = Self { size: PAGE, margin: MARGIN, zoom: 1.0 };

    /// One of a size of its own: no side is shorter or longer than is good for anything.
    fn fixed(width: f64, height: f64) -> Self {
        /// The shortest and the longest side (docs/plan-epub.md §7).
        const LEAST: f64 = 16.0;
        const MOST: f64 = 10_000.0;
        let side = |side: f64| {
            let side = side.clamp(LEAST, MOST);
            u16::try_from(crate::paint::whole_pixels(side)).unwrap_or(u16::MAX)
        };
        Self { size: (side(width), side(height)), margin: 0, zoom: 1.0 }
    }

    /// What is free for the text.
    fn room(self) -> (Px, Px) {
        let free = |side: u16| {
            Px::cut(f64::from(side.saturating_sub(self.margin.saturating_mul(2))) / self.zoom)
        };
        (free(self.size.0), free(self.size.1))
    }

    /// Its size in points.
    fn points(self) -> (f64, f64) {
        (f64::from(self.size.0) * POINT, f64::from(self.size.1) * POINT)
    }
}

/// The size that a chapter says its page has (EPUB 3.3 §8.2.2.6): `width=1200, height=1600`.
fn viewport(tree: &Tree) -> Option<(f64, f64)> {
    let said = tree.nodes().find_map(|node| {
        let is_meta = matches!(tree.get(node), Some(Node::Element(Language::Xhtml, "meta")));
        let name = tree.attribute(node, "name").filter(|_| is_meta)?;
        name.trim_ascii().eq_ignore_ascii_case("viewport").then(|| tree.attribute(node, "content"))
    })??;
    let of = |wanted: &str| {
        said.split([',', ';']).find_map(|part| {
            let (name, value) = part.split_once('=')?;
            let value = value.trim_ascii();
            let number = value.strip_suffix("px").unwrap_or(value).parse::<f64>().ok()?;
            let is_right = name.trim_ascii().eq_ignore_ascii_case(wanted) && number.is_finite();
            (is_right && number > 0.0).then_some(number)
        })
    };
    Some((of("width")?, of("height")?))
}

/// A chapter that is laid out.
#[derive(Debug)]
struct Laid {
    sheet: Sheet,
    /// For the drawings in it, which are drawn when they are seen.
    tree: Tree,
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

impl Laid {
    /// The number of the page on which something so far down the chapter stands.
    fn page_at(&self, top: Down) -> u32 {
        // (What is left out between two pages is of the later one.)
        let behind = self.pages.partition_point(|page| page.after <= top);
        u32::try_from(behind.saturating_sub(1)).unwrap_or(0)
    }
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

/// A chapter: its part, and whether it is one page on which each thing has its place (EPUB 3.3 §8).
type Which = (PartId, bool);

/// A book open to be read.
#[derive(Debug)]
pub struct Reader<'b> {
    book: Book<'b>,
    own: Rules,
    fonts: RefCell<KeptFonts>,
    shelf: RefCell<Shelf>,
    /// The one that was painted last stands first. `Err` for one that cannot be laid out.
    laid: RefCell<Vec<(Which, Result<Laid, Trouble>)>>,
    zoom: Cell<f64>,
    is_dark: Cell<bool>,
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
            zoom: Cell::new(1.0),
            is_dark: Cell::new(false),
        })
    }

    /// How many chapters there are.
    #[must_use]
    pub fn chapters(&self) -> usize {
        self.book.chapters().len()
    }

    /// Paints pages light on dark from now on, or not. Those of fixed size stay as they are: dark letters may lie on a light picture there.
    pub fn darken(&self, is_dark: bool) {
        self.is_dark.set(is_dark);
    }

    /// Shows everything on ordinary pages so many times larger from now on, a tenth at least and ten times at most. All pages are others then.
    pub fn enlarge(&self, zoom: f64) {
        /// The least and the most: beyond it there is hardly a letter on a line, or none to be seen.
        const LEAST: f64 = 0.1;
        const MOST: f64 = 10.0;
        self.zoom.set(if zoom.is_finite() { zoom.clamp(LEAST, MOST) } else { 1.0 });
        // (Never busy: one thing is asked at a time.)
        if let Ok(mut laid) = self.laid.try_borrow_mut() {
            laid.clear();
        }
    }

    /// Where a page begins, whatever the size of its letters: how many bytes of the chapter's text and how many of its pictures stand before the first
    /// letter or picture on it.
    ///
    /// # Errors
    /// Why the chapter cannot be read.
    pub fn begins(&self, (chapter, page): (usize, u32)) -> Result<u32, Trouble> {
        self.with(chapter, false, |laid| {
            let number = usize::try_from(page).map_err(|_e| Trouble::NoSuchPage)?;
            let page = laid.pages.get(number).ok_or(Trouble::NoSuchPage)?;
            let tops = laid.tops.get_or_insert_with(|| Tops::find(&laid.flow, &laid.boxes));
            Ok(tops.first_from(page.from))
        })
    }

    /// The page of a chapter on which the letter or the picture is that [`Reader::begins`] told.
    ///
    /// # Errors
    /// Why the chapter cannot be read.
    pub fn page_with(&self, chapter: usize, spot: u32) -> Result<u32, Trouble> {
        self.with(chapter, false, |laid| {
            let tops = laid.tops.get_or_insert_with(|| Tops::find(&laid.flow, &laid.boxes));
            Ok(tops.top_of(spot).map_or(0, |top| laid.page_at(top)))
        })
    }

    /// The size of a chapter's pages, in points.
    #[must_use]
    pub fn page_size(&self, chapter: usize) -> (f64, f64) {
        let is_fixed = self.book.chapters().get(chapter).is_some_and(|chapter| chapter.is_fixed);
        // (All others are alike, and need not be laid out for it.)
        let own = is_fixed.then(|| self.with(chapter, false, |laid| Ok(laid.sheet)).ok()).flatten();
        own.unwrap_or(Sheet::ORDINARY).points()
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
        // (The same part may stand in the book twice, and once be fixed.)
        let part: Which = (chapter.part.ok_or(Trouble::Unreadable)?, chapter.is_fixed);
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

    fn lay_out(&self, (part, is_fixed): Which) -> Result<Laid, Trouble> {
        let syntax = |error| trouble(Error::Part(error));
        let is_picture = match self.book.kind(part) {
            Kind::Xhtml => false,
            Kind::Picture | Kind::Svg => true,
            Kind::Style | Kind::Font | Kind::Ncx | Kind::Other => {
                return Err(Trouble::Unreadable);
            }
        };
        let (Ok(mut fonts), Ok(mut known)) =
            (self.fonts.try_borrow_mut(), self.shelf.try_borrow_mut())
        else {
            return Err(Trouble::Unreadable);
        };
        // What a chapter may cost depends on it alone, and on nothing that was read before (docs/plan-epub.md §5).
        let data = if is_picture {
            ONE_PICTURE.to_vec()
        } else {
            self.book.read(part, MAX_CHAPTER, &mut Meter::new(OPEN_WORK)).map_err(syntax)?
        };
        let bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let meter = &mut Meter::new(CHAPTER_WORK.saturating_add(bytes.saturating_mul(BYTE_WORK)));
        let tree = Tree::read(&data, meter).map_err(syntax)?;
        drop(data);
        let sheet = if !is_fixed {
            Sheet { zoom: self.zoom.get(), ..Sheet::ORDINARY }
        } else if is_picture {
            let size = known.size(&self.book, part, meter).map_err(trouble)?;
            let (width, height) = size.ok_or(Trouble::Unreadable)?;
            Sheet::fixed(width.into(), height.into())
        } else {
            viewport(&tree).map_or(Sheet::ORDINARY, |(width, height)| Sheet::fixed(width, height))
        };
        let (width, height) = sheet.room();
        let base = Base { letters: px(LETTERS), page: (width, height) };
        let styled =
            Styled::new((&self.book, part), &tree, (&self.own, base), meter).map_err(trouble)?;
        let boxes = Boxes::new(&tree, &styled, meter).map_err(trouble)?;
        let files = FontFiles::read(&self.book, &styled, &mut fonts, meter).map_err(trouble)?;
        let at = (&self.book, part);
        let pictures =
            Named::find(at, &tree, (&styled, &boxes), &mut known, meter).map_err(trouble)?;
        let places = Places::find(&tree, &boxes, meter).map_err(trouble)?;
        let is_cut = tree.cut().is_some() || tree.lacks();
        let natural = |picture: &Picture| {
            let (width, height) = pictures.size(picture)?;
            Some((Px::new(width.into()), Px::new(height.into())))
        };
        let room = Room { width, height, is_held: !is_fixed };
        let flow = Flow::new((&boxes, &styled), &files, &natural, room, meter).map_err(trouble)?;
        // (A fixed page shows what is on it, and was made so.)
        let margin = f64::from(sheet.margin) / sheet.zoom;
        let paper = if is_fixed {
            (Px::new(-Px::MOST.pixels()), Px::MOST)
        } else {
            (Px::new(-margin), Px::new(width.pixels() + margin))
        };
        let cuts = Cuts::new(&flow, (&boxes, &styled), (height, paper), meter).map_err(trouble)?;
        let (mut pages, _) =
            if is_fixed { (Vec::new(), true) } else { cuts.pages(meter).map_err(trouble)? };
        if is_fixed {
            // All of it, wherever it has its place; what is beside the paper is not seen.
            pages.push(Page {
                from: 0,
                to: FAR_DOWN,
                after: 0,
                head: None,
                is_last: true,
                lacks: false,
            });
        } else if pages.is_empty() {
            // One with nothing in it is an empty page: it has its place in the book.
            pages.push(Page {
                from: 0,
                to: height.parts().into(),
                after: 0,
                head: None,
                is_last: false,
                lacks: false,
            });
        }
        let is_cut = is_cut || flow.is_cut();
        let outlines = Outlines::default();
        Ok(Laid {
            sheet,
            tree,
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
            let margin = f64::from(laid.sheet.margin) * POINT;
            let look = Look { scale: POINT * laid.sheet.zoom, left: margin, top: margin };
            let mut painter = Painter::new(&laid.flow, &laid.boxes, &laid.styled, &laid.files);
            let mut budget = Budget::new(PAINT_WORK);
            let mut saying =
                Saying::new(&mut painter, &laid.places, &mut budget, laid.sheet.points());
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
            let tops = laid.tops.get_or_insert_with(|| Tops::find(&laid.flow, &laid.boxes));
            let Some(top) = tops.of(&laid.places, name) else { return Ok((0, 0.0)) };
            let number = laid.page_at(top);
            let from = usize::try_from(number).ok().and_then(|number| laid.pages.get(number));
            let down = pixels(top.saturating_sub(from.map_or(0, |page| page.from)).max(0));
            Ok((number, (down * laid.sheet.zoom + f64::from(laid.sheet.margin)) * POINT))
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
        let asked = self.book.chapters().get(chapter).ok_or(Trouble::NoSuchPage)?;
        let part = asked.part.ok_or(Trouble::Unreadable)?;
        self.with(chapter, true, |laid| {
            let number = usize::try_from(page).map_err(|_e| Trouble::NoSuchPage)?;
            let &page = laid.pages.get(number).ok_or(Trouble::NoSuchPage)?;
            let mut known = self.shelf.try_borrow_mut().map_err(|_e| Trouble::Unreadable)?;
            let scale = dpi / PX_PER_INCH;
            let own = Chapter {
                book: &self.book,
                part,
                tree: &laid.tree,
                styled: &laid.styled,
                files: &laid.files,
                scale: scale * laid.sheet.zoom,
            };
            let mut pictures = known.of(own, &laid.pictures);
            let begin = |at: u32| f64::from(laid.sheet.margin) * scale - f64::from(at);
            let look = Look { scale: scale * laid.sheet.zoom, left: begin(x), top: begin(y) };
            let is_dark = self.is_dark.get() && !asked.is_fixed;
            let mut pixmap =
                Pixmap::new(width, height, shade(PAPER, is_dark)).ok_or(Trouble::OutOfMemory)?;
            let outlines = std::mem::take(&mut laid.outlines);
            let mut painter = Painter::new(&laid.flow, &laid.boxes, &laid.styled, &laid.files)
                .with(outlines)
                .dark(is_dark);
            let mut budget = Budget::new(PAINT_WORK);
            let done = painter.page(page, look, &mut pixmap, &mut pictures, &mut budget);
            let lacks_letters = painter.lacks_letters;
            laid.outlines = painter.into_outlines();
            if pictures.is_out_of_memory {
                return Err(Trouble::OutOfMemory);
            }
            done.map_err(|_e| Trouble::Unreadable)?;
            let features = Features {
                has_lost_pictures: pictures.is_missing,
                is_cut: laid.is_cut || page.lacks,
                has_formulas: laid.boxes.has_formulas(),
                lacks_letters,
                has_others: (chapter, number) == (0, 0) && self.book.has_others(),
            };
            let work =
                PAINT_WORK.saturating_sub(budget.remaining()).saturating_add(pictures.work());
            Ok(Rendered { pixmap, features, work })
        })
    }
}
