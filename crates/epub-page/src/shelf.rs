//! The pictures of a book: where a chapter names them, how large they are, and their pixels, kept from page to page up to a bound.

use crate::drawing::{self, Chapter};
use crate::inline::{Inline, inline};
use crate::paint::Pictures;
use crate::{Boxes, Error, Picture, Styled, spend};
use mainsheet_css::Meter;
use mainsheet_epub_syntax::{Book, Error as Wrong, Kind, Language, Node, NodeId, PartId, Tree};
use mainsheet_picture::{gif, is_enough, is_gif, is_jpeg, is_png, is_webp, jpeg, png, webp};
use mainsheet_raster::Budget;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The most bytes of pictures that are kept (docs/plan-epub.md §5). Beyond it all are let go, and decoded again when they are needed.
const KEPT: usize = 256 << 20;
/// The most bytes of a picture's file.
const MOST_FILE: usize = 64 << 20;
/// The work that decoding may take for one page, in units of some nanoseconds.
const PAGE_WORK: u64 = 1 << 32;

/// A picture as a chapter names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    Node(NodeId),
    /// An address in a style, by where its text stands in memory: that may be a megabyte long, and would be compared with others for each box that
    /// has it. [`Named`] keeps the texts, so no other comes to stand there.
    Address(u32, usize),
}

fn name(picture: &Picture) -> Name {
    match picture {
        Picture::Named(node) | Picture::Drawn(node) => Name::Node(*node),
        Picture::Styled(address) => Name::Address(address.sheet, address.text.as_ptr().addr()),
    }
}

/// Where a picture is that a chapter names.
#[derive(Debug)]
enum Source {
    Part(PartId),
    /// In its address; and the part where that stands.
    Address(PartId, Inline),
    /// Nowhere else: it is a drawing of the chapter.
    Chapter,
}

/// What a chapter's pictures are, and how large each is.
#[derive(Debug, Default)]
pub(crate) struct Named {
    /// The last is its number, in the order that the chapter has them.
    all: BTreeMap<Name, (Source, (u32, u32), usize)>,
    texts: Vec<Rc<str>>,
}

/// A picture that was decoded.
#[derive(Debug)]
struct Image {
    picture: mainsheet_raster::Picture,
    full: (u32, u32),
    /// Eighths of its size that it was decoded at, if it could be larger.
    eighths: Option<usize>,
    /// It was drawn, as large as it was wanted then, and is drawn again if it is wanted larger.
    is_drawn: bool,
    /// Something of it could not be shown.
    lacks: bool,
}

/// What a part's size was found to be, and what that cost.
#[derive(Debug, Clone, Copy)]
struct Size {
    size: Option<(u32, u32)>,
    cost: u64,
}

/// What a picture that is kept is: a part, or what has this number in one.
type Whose = (PartId, Option<usize>);

/// All of them that are known.
#[derive(Debug, Default)]
pub(crate) struct Shelf {
    sizes: BTreeMap<PartId, Size>,
    /// `None` for one that cannot be shown.
    known: BTreeMap<Whose, Option<Image>>,
    bytes: usize,
}

/// The side of a drawing as it is written: a number, with `px` or without.
fn side(text: Option<&str>) -> Option<u32> {
    let text = text?.trim();
    let number: f64 = text.strip_suffix("px").unwrap_or(text).parse().ok()?;
    (1..=u32::from(u16::MAX))
        .contains(&crate::paint::whole_pixels(number))
        .then(|| crate::paint::whole_pixels(number))
}

/// How large a drawing says it is: by its viewbox, or else by its sides.
fn drawn_size(tree: &Tree, node: NodeId) -> Option<(u32, u32)> {
    let viewbox = tree.attribute(node, "viewBox").and_then(|text| {
        let mut numbers = text.split([' ', ',']).filter(|word| !word.is_empty()).skip(2);
        Some((side(numbers.next())?, side(numbers.next())?))
    });
    let sides =
        || Some((side(tree.attribute(node, "width"))?, side(tree.attribute(node, "height"))?));
    // (One that says nothing has the size that browsers give it, CSS 2.1 §10.3.2.)
    viewbox.or_else(sides).or(Some((300, 150)))
}

/// The one picture in a drawing that has nothing else in it, as most covers are.
fn only_picture(tree: &Tree, drawing: NodeId, meter: &mut Meter) -> Result<Option<NodeId>, Error> {
    /// Units of work for an element of a drawing.
    const ELEMENT_WORK: u64 = 100;
    let mut found = None;
    let mut open = vec![drawing];
    while let Some(node) = open.pop() {
        spend(meter, ELEMENT_WORK)?;
        match tree.get(node) {
            Some(Node::Element(Language::Svg, "image")) if found.is_none() => found = Some(node),
            Some(Node::Element(Language::Svg, "svg" | "g" | "a" | "switch")) => {
                open.extend(tree.children(node));
            }
            Some(Node::Element(Language::Svg, "title" | "desc" | "metadata" | "defs")) | None => {}
            Some(Node::Text(text)) if text.trim().is_empty() => {}
            Some(Node::Element(..) | Node::Text(_)) => return Ok(None),
        }
    }
    Ok(found)
}

impl Named {
    /// Finds the pictures of a chapter, and how large each is. One that is not there has no size.
    pub(crate) fn find(
        (book, chapter): (&Book<'_>, PartId),
        tree: &Tree,
        (styled, boxes): (&Styled, &Boxes),
        shelf: &mut Shelf,
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let behind = styled.styles().filter_map(|style| style.background_image.clone());
        let behind: Vec<Picture> = behind.map(Picture::Styled).collect();
        let mut all = Self::default();
        for picture in boxes.pictures().chain(&behind) {
            let name = name(picture);
            if all.all.contains_key(&name) {
                continue;
            }
            let said = |node| {
                let of = |name| tree.attribute(node, name);
                of("xlink:href").or_else(|| of("href"))
            };
            let mut drawn = None;
            let address = match picture {
                Picture::Named(node) => {
                    let of = |name| tree.attribute(*node, name);
                    of("src").or_else(|| of("altimg")).map(|address| (chapter, address))
                }
                Picture::Drawn(node) => {
                    drawn = drawn_size(tree, *node);
                    only_picture(tree, *node, meter)?.and_then(said).map(|at| (chapter, at))
                }
                Picture::Styled(address) => {
                    all.texts.push(Rc::clone(&address.text));
                    // (What an attribute says counts from the chapter.)
                    Some((styled.sheet(address.sheet).unwrap_or(chapter), &*address.text))
                }
            };
            let source = match address {
                Some((from, address)) => {
                    if let Some(held) = inline(address, meter)? {
                        Some(Source::Address(from, held))
                    } else {
                        let found = book.follow(from, address).map_err(Error::Part)?;
                        found.map(|(part, _)| Source::Part(part))
                    }
                }
                None => None,
            };
            let own = match &source {
                Some(Source::Part(part)) => shelf.size(book, *part, meter)?,
                Some(Source::Address(_, held)) => measure(&held.data, held.is_drawing, meter)?,
                Some(Source::Chapter) | None => None,
            };
            if let Some(size) = drawn.or(own) {
                let source = source.filter(|_| own.is_some()).unwrap_or(Source::Chapter);
                let number = all.all.len();
                all.all.insert(name, (source, size, number));
            }
        }
        Ok(all)
    }

    pub(crate) fn size(&self, picture: &Picture) -> Option<(u32, u32)> {
        self.all.get(&name(picture)).map(|(_, size, _)| *size)
    }
}

/// How large a picture is, by its first bytes, or as a drawing.
fn measure(data: &[u8], is_drawing: bool, meter: &mut Meter) -> Result<Option<(u32, u32)>, Error> {
    let mut budget = Budget::new(meter.left());
    let size = if is_drawing {
        drawing::file_size(data, &mut budget)
    } else {
        mainsheet_picture::size(data, &mut budget)
    };
    spend(meter, meter.left().saturating_sub(budget.remaining()))?;
    size.map_err(|why| match why {
        mainsheet_picture::Error::Exhausted => Error::Styles(mainsheet_css::Error::WorkLimit),
        mainsheet_picture::Error::OutOfMemory => Error::OutOfMemory,
    })
}

impl Shelf {
    /// How large the picture in a part is. What that is charged does not depend on whether it was known.
    pub(crate) fn size(
        &mut self,
        book: &Book<'_>,
        part: PartId,
        meter: &mut Meter,
    ) -> Result<Option<(u32, u32)>, Error> {
        if let Some(known) = self.sizes.get(&part) {
            spend(meter, known.cost)?;
            return Ok(known.size);
        }
        let before = meter.used();
        let size = match book.read(part, MOST_FILE, meter) {
            Ok(data) => measure(&data, book.kind(part) == Kind::Svg, meter)?,
            Err(why @ (Wrong::WorkLimit | Wrong::OutOfMemory)) => return Err(Error::Part(why)),
            Err(_) => None,
        };
        self.sizes.insert(part, Size { size, cost: meter.used().saturating_sub(before) });
        Ok(size)
    }

    /// The pictures of a chapter, for one page.
    pub(crate) fn of<'s>(&'s mut self, chapter: Chapter<'s>, named: &'s Named) -> OnPage<'s> {
        let budget = Budget::new(PAGE_WORK);
        OnPage { shelf: self, chapter, named, budget, is_missing: false, is_out_of_memory: false }
    }
}

/// The pictures that a page is painted with.
pub(crate) struct OnPage<'s> {
    shelf: &'s mut Shelf,
    chapter: Chapter<'s>,
    named: &'s Named,
    budget: Budget,
    /// One could not be shown.
    pub(crate) is_missing: bool,
    pub(crate) is_out_of_memory: bool,
}

/// Decodes or draws the picture of this name, no smaller than it is wanted.
fn read(
    chapter: Chapter<'_>,
    (source, name): (&Source, &Name),
    wanted: (u32, u32),
    budget: &mut Budget,
) -> Result<Option<Image>, mainsheet_picture::Error> {
    use mainsheet_picture::Error as Fault;
    let of_drawn = |drawn: Option<drawing::Drawn>| {
        drawn.map(|(picture, is_whole)| Image {
            picture,
            full: wanted,
            eighths: None,
            is_drawn: true,
            lacks: !is_whole,
        })
    };
    let book = chapter.book;
    let (part, is_drawing, data) = match (source, name) {
        (Source::Chapter, Name::Node(node)) => {
            return drawing::inline(chapter, *node, wanted, budget).map(of_drawn);
        }
        (Source::Chapter, Name::Address(..)) => return Ok(None),
        (Source::Address(part, held), _) => (*part, held.is_drawing, Cow::Borrowed(&*held.data)),
        (Source::Part(part), _) => {
            let mut meter = Meter::new(budget.remaining());
            let data = book.read(*part, MOST_FILE, &mut meter);
            budget.spend(meter.used())?;
            let data = match data {
                Ok(data) => data,
                Err(Wrong::OutOfMemory) => return Err(Fault::OutOfMemory),
                Err(Wrong::WorkLimit) => return Err(Fault::Exhausted),
                Err(_) => return Ok(None),
            };
            (*part, book.kind(*part) == Kind::Svg, Cow::Owned(data))
        }
    };
    if is_drawing {
        return drawing::file((book, part), &data, wanted, budget).map(of_drawn);
    }
    // (Names and lists of kinds are often wrong, and every reader goes by the first bytes.)
    let decoded = if is_jpeg(&data) {
        jpeg(&data, &|_, _| wanted, budget)?
    } else if is_png(&data) {
        png(&data, budget)?
    } else if is_gif(&data) {
        gif(&data, budget)?
    } else if is_webp(&data) {
        webp(&data, budget)?
    } else {
        None
    };
    drop(data);
    let Some(decoded) = decoded else { return Ok(None) };
    let (full, eighths) = (decoded.full, decoded.eighths);
    let picture = decoded.finish(budget)?;
    Ok(picture.map(|(picture, _)| Image { picture, full, eighths, is_drawn: false, lacks: false }))
}

impl Pictures for OnPage<'_> {
    fn size(&mut self, picture: &Picture) -> Option<(u32, u32)> {
        self.named.size(picture)
    }

    fn get(
        &mut self,
        picture: &Picture,
        wanted: (u32, u32),
    ) -> Option<&mut mainsheet_raster::Picture> {
        let name = name(picture);
        let Some((source, _, number)) = self.named.all.get(&name) else {
            self.is_missing = true;
            return None;
        };
        let part = match source {
            Source::Part(part) => (*part, None),
            Source::Address(..) | Source::Chapter => (self.chapter.part, Some(*number)),
        };
        let is_enough = |image: &Image| {
            let is_smaller = image.is_drawn && (image.full.0 < wanted.0 || image.full.1 < wanted.1);
            !is_smaller && is_enough(image.full, image.eighths, wanted)
        };
        let Shelf { known, bytes, .. } = &mut *self.shelf;
        let is_known = known.get(&part).is_some_and(|known| known.as_ref().is_none_or(is_enough));
        if !is_known {
            known.remove(&part);
            // (What those kept took more for their smaller copies is counted now.)
            let all = known.values().flatten().map(|image| image.picture.bytes());
            *bytes = all.fold(0, usize::saturating_add);
            if *bytes > KEPT / 2 {
                known.clear();
            }
            match read(self.chapter, (source, &name), wanted, &mut self.budget) {
                Ok(image) => {
                    known.insert(part, image);
                }
                Err(why) => {
                    self.is_missing = true;
                    self.is_out_of_memory |= why == mainsheet_picture::Error::OutOfMemory;
                    return None;
                }
            }
        }
        let image = known.get_mut(&part).and_then(Option::as_mut);
        self.is_missing |= image.as_ref().is_none_or(|image| image.lacks);
        image.map(|image| &mut image.picture)
    }
}
