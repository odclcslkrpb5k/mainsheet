//! Drawings (SVG), in a chapter and in files of their own, drawn by `paranoid-svg` with the fonts and the pictures of the book.

use crate::Styled;
use crate::fonts::{FontFiles, Fonts};
use mainsheet_css::Meter;
use mainsheet_epub_syntax::{Book, Language, Node, NodeId, PartId, Tree};
use mainsheet_picture::Error;
use mainsheet_raster::{Budget, Picture, Samples};
use paranoid_svg::{
    Elements, Error as Fault, Family, Font, Limits, Pictures, Query, Size, Sources,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// The namespaces of a drawing, of its links, and of the language that it is written in.
const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// The most pixels that a drawing is made of, and its longest side. Larger it is made smaller and then looks soft: a layer takes as much memory
/// again, and eight may lie on each other.
const MOST_PIXELS: f64 = 8_388_608.0;
const MOST_SIDE: u32 = 1 << 15;
/// The most elements, of which a chapter has no more; the most in each other while it is drawn, as each takes of the stack; and the most layers.
const MAX_ELEMENTS: usize = 200_000;
const MAX_DEPTH: usize = 64;
const MAX_LAYERS: usize = 4;
/// Names for pieces of text that Illustrator gives its namespaces, as the reader has it by itself.
const MAX_ENTITIES: usize = 256;
/// How often a drawing may ask for a font for a letter: each question takes some look-ups in a dozen fonts.
const MAX_QUESTIONS: u32 = 1 << 17;
/// The work that choosing fonts may take.
const FONT_WORK: u64 = 1 << 28;
/// The most bytes of pictures handed to a drawing, each as often as it is asked for.
const MAX_HANDED: usize = 128 << 20;

fn limits(work: u64) -> Limits {
    Limits {
        max_side: MOST_SIDE,
        max_pixels: mainsheet_picture::MOST_PIXELS,
        max_work: work,
        max_elements: MAX_ELEMENTS,
        max_entities: MAX_ENTITIES,
        max_depth: MAX_DEPTH,
        max_layers: MAX_LAYERS,
    }
}

/// The fonts of a book for its drawings.
struct Letters<'f> {
    fonts: RefCell<Fonts<'f>>,
    meter: RefCell<Meter>,
    questions: Cell<u32>,
}

impl<'f> Letters<'f> {
    fn new(files: &'f FontFiles) -> Self {
        let (fonts, meter) = (RefCell::new(Fonts::new(files)), RefCell::new(Meter::new(FONT_WORK)));
        Self { fonts, meter, questions: Cell::new(0) }
    }

    fn ask(&self, c: char, query: &Query<'_>) -> Option<Font<'_>> {
        let asked = self.questions.get();
        if asked >= MAX_QUESTIONS {
            return None;
        }
        self.questions.set(asked.saturating_add(1));
        let name = |family: &Family<'_>| match family {
            Family::Name(name) => crate::fonts::key(name),
            Family::SansSerif => crate::fonts::GENERIC_SANS.to_owned(),
            Family::Monospace => crate::fonts::GENERIC_MONO.to_owned(),
            Family::Serif | Family::Cursive | Family::Fantasy => {
                crate::fonts::GENERIC_SERIF.to_owned()
            }
        };
        let names = query.families.iter().map(name).collect();
        let mut fonts = self.fonts.try_borrow_mut().ok()?;
        let mut meter = self.meter.try_borrow_mut().ok()?;
        let list = fonts.choose_named((names, query.weight, query.italic), &mut meter).ok()?;
        let used = fonts.font_of(list, c)?;
        fonts.data(used.font).map(|data| Font { data, index: 0 })
    }
}

impl paranoid_svg::Fonts for Letters<'_> {
    fn find(&self, query: &Query<'_>) -> Option<Font<'_>> {
        self.ask(' ', query)
    }

    /// (There is always one: that which stands in for all letters of the East, or the first.)
    fn with(&self, c: char, query: &Query<'_>) -> Option<Font<'_>> {
        self.ask(c, query)
    }
}

/// The pictures of a book for its drawings. Nothing else of it is handed over, and nothing that is not in it.
struct InBook<'b> {
    book: &'b Book<'b>,
    /// Where addresses count from.
    from: PartId,
    known: RefCell<BTreeMap<String, Option<Vec<u8>>>>,
    /// Bytes that may still be handed over, and the work for unpacking them.
    left: Cell<usize>,
    meter: RefCell<Meter>,
}

impl<'b> InBook<'b> {
    fn new(book: &'b Book<'b>, from: PartId, work: u64) -> Self {
        let (known, meter) = (RefCell::default(), RefCell::new(Meter::new(work)));
        Self { book, from, known, left: Cell::new(MAX_HANDED), meter }
    }

    /// The work that it took.
    fn used(&self) -> u64 {
        self.meter.try_borrow().map_or(0, |meter| meter.used())
    }
}

impl Pictures for InBook<'_> {
    fn find(&self, address: &str) -> Option<Cow<'_, [u8]>> {
        let mut known = self.known.try_borrow_mut().ok()?;
        if !known.contains_key(address) {
            let (part, _) = self.book.follow(self.from, address).ok()??;
            let mut meter = self.meter.try_borrow_mut().ok()?;
            let data = self.book.read(part, self.left.get(), &mut meter).ok();
            // (Only what begins as a picture does: a drawing has no business with the rest.)
            let is_picture = |data: &Vec<u8>| {
                mainsheet_picture::is_jpeg(data)
                    || mainsheet_picture::is_png(data)
                    || mainsheet_picture::is_gif(data)
                    || mainsheet_picture::is_webp(data)
            };
            known.insert(address.to_owned(), data.filter(is_picture));
        }
        let data = known.get(address)?.as_ref()?;
        self.left.set(self.left.get().checked_sub(data.len())?);
        // (As large as the book will have it: without memory for it there is no picture.)
        let mut copy = Vec::new();
        copy.try_reserve_exact(data.len()).ok()?;
        copy.extend_from_slice(data);
        Some(Cow::Owned(copy))
    }
}

fn fault(why: Fault) -> Result<(), Error> {
    match why {
        Fault::WorkLimit => Err(Error::Exhausted),
        Fault::OutOfMemory => Err(Error::OutOfMemory),
        Fault::NotSvg
        | Fault::NoSize
        | Fault::TooLarge { .. }
        | Fault::Encoding
        | Fault::NoFont => Ok(()),
    }
}

/// The size to draw at: as is wanted, or as large as may be in the same proportions.
fn size(wanted: (u32, u32)) -> Option<Size> {
    let (wide, high) = (f64::from(wanted.0.max(1)), f64::from(wanted.1.max(1)));
    let by = (MOST_PIXELS / (wide * high)).sqrt().min(1.0);
    let side = |side: f64| crate::paint::whole_pixels((side * by).floor().max(1.0)).min(MOST_SIDE);
    Size::new(side(wide), side(high))
}

/// A drawing that is made of pixels now, and whether nothing of it is missing.
pub(crate) type Drawn = (Picture, bool);

fn drawn(image: paranoid_svg::Image) -> Option<Drawn> {
    let (size, complete) = (image.raster.size(), image.complete);
    let samples = image.raster.into_samples();
    let picture = Picture::new(size.width(), size.height(), Samples::Rgba, samples)?;
    Some((picture, complete))
}

/// How large a drawing in a file says it is, in pixels of CSS. `None` if it is none.
pub(crate) fn file_size(data: &[u8], budget: &mut Budget) -> Result<Option<(u32, u32)>, Error> {
    let (allowed, mut work) = (budget.remaining(), 0);
    let info = paranoid_svg::probe(data, limits(allowed), &mut work);
    budget.spend(work.min(allowed))?;
    match info {
        Ok(info) => {
            let side = |side: f64| crate::paint::whole_pixels(side.round()).clamp(1, MOST_SIDE);
            Ok(Some((side(info.width), side(info.height))))
        }
        Err(why) => fault(why).map(|()| None),
    }
}

/// Draws a file of the book as large as is wanted.
pub(crate) fn file(
    (book, part): (&Book<'_>, PartId),
    data: &[u8],
    wanted: (u32, u32),
    budget: &mut Budget,
) -> Result<Option<Drawn>, Error> {
    let Some(size) = size(wanted) else { return Ok(None) };
    let (allowed, mut work) = (budget.remaining() / 2, 0);
    // (Without the book's own fonts: a file has no style sheet that names them.)
    let files = FontFiles::default();
    let (fonts, pictures) = (Letters::new(&files), InBook::new(book, part, allowed));
    let sources = Sources { fonts: &fonts, pictures: &pictures };
    let image = paranoid_svg::render_with(data, size, sources, limits(allowed), &mut work);
    budget.spend(work.min(allowed).saturating_add(pictures.used().min(allowed)))?;
    match image {
        Ok(image) => Ok(drawn(image)),
        Err(why) => fault(why).map(|()| None),
    }
}

/// A chapter, as its drawings need it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chapter<'c> {
    pub(crate) book: &'c Book<'c>,
    pub(crate) part: PartId,
    pub(crate) tree: &'c Tree,
    pub(crate) styled: &'c Styled,
    pub(crate) files: &'c FontFiles,
    /// Pixels of the device for one of CSS's.
    pub(crate) scale: f64,
}

/// Names of fonts as a style writes them.
fn families(all: &[mainsheet_css::Family]) -> String {
    use mainsheet_css::Family as Own;
    let one = |family: &Own| match family {
        // (What would end the name is not in any.)
        Own::Named(name) => format!("'{}'", name.replace(['\'', '\\', '\n'], "")),
        Own::Serif => "serif".to_owned(),
        Own::SansSerif => "sans-serif".to_owned(),
        Own::Monospace => "monospace".to_owned(),
        Own::Cursive => "cursive".to_owned(),
        Own::Fantasy => "fantasy".to_owned(),
    };
    all.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Hands a drawing over, element by element, the outermost as large as it is laid out and with what it inherits from the chapter.
fn hand_over<'t>(
    chapter: Chapter<'t>,
    root: NodeId,
    (wide, high): (f64, f64),
    limits: Limits,
) -> Result<Elements<'t>, Fault> {
    /// What is to be done next.
    enum Step {
        Open(NodeId),
        Close,
    }
    let tree = chapter.tree;
    let mut all = Elements::new(limits);
    let mut steps = vec![Step::Open(root)];
    while let Some(step) = steps.pop() {
        let node = match step {
            Step::Close => {
                all.end();
                continue;
            }
            Step::Open(node) => node,
        };
        let (namespace, name) = match tree.get(node) {
            Some(Node::Text(text)) => {
                all.text(Cow::Borrowed(text))?;
                continue;
            }
            Some(Node::Element(Language::Svg, name)) => (SVG, name),
            // (What is of another language has no place in a drawing but where that is passed over.)
            Some(Node::Element(Language::Xhtml | Language::MathMl | Language::Other, _)) | None => {
                continue;
            }
        };
        let is_root = node == root;
        let own = tree.attributes(node).filter_map(|(name, value)| {
            let value = Cow::Borrowed(value);
            match name {
                "xlink:href" => Some((Some(XLINK), "href", value)),
                "xml:lang" => Some((Some(XML), "lang", value)),
                // (Who asks for speed would get letters with rough edges; browsers smooth them all the same.)
                "epub:type" | "text-rendering" => None,
                "width" | "height" if is_root => None,
                _ => Some((None, name, value)),
            }
        });
        let mut inherited: Vec<(Option<&str>, &'t str, Cow<'t, str>)> = Vec::new();
        if is_root {
            let style = chapter.styled.style_of(chapter.styled.of(node).0);
            let colour = style.color;
            let said = |name: &str| tree.attribute(node, name).is_some();
            let mut put = |name: &'t str, value: String| {
                if !said(name) {
                    inherited.push((None, name, Cow::Owned(value)));
                }
            };
            put("color", format!("#{:02x}{:02x}{:02x}", colour.red, colour.green, colour.blue));
            put("font-family", families(&style.font_family));
            put("font-size", format!("{}px", style.font_size.pixels()));
            put("font-weight", style.font_weight.to_string());
            put("font-style", if style.is_italic { "italic" } else { "normal" }.to_owned());
            inherited.push((None, "width", Cow::Owned(format!("{wide}"))));
            inherited.push((None, "height", Cow::Owned(format!("{high}"))));
        }
        all.begin(Some(namespace), name, inherited.into_iter().chain(own))?;
        steps.push(Step::Close);
        let children: Vec<NodeId> = tree.children(node).collect();
        steps.extend(children.into_iter().rev().map(Step::Open));
    }
    Ok(all)
}

/// Draws a drawing of a chapter as large as is wanted.
pub(crate) fn inline(
    chapter: Chapter<'_>,
    root: NodeId,
    wanted: (u32, u32),
    budget: &mut Budget,
) -> Result<Option<Drawn>, Error> {
    let Some(size) = size(wanted) else { return Ok(None) };
    // Each of the three steps has a meter of its own: taking the elements in, drawing, and unpacking pictures.
    let allowed = budget.remaining() / 3;
    let own = (f64::from(wanted.0) / chapter.scale, f64::from(wanted.1) / chapter.scale);
    let elements = match hand_over(chapter, root, own, limits(allowed)) {
        Ok(elements) => elements,
        Err(why) => {
            budget.spend(allowed)?;
            return fault(why).map(|()| None);
        }
    };
    budget.spend(elements.spent().min(allowed))?;
    let drawing = match elements.finish() {
        Ok(drawing) => drawing,
        Err(why) => return fault(why).map(|()| None),
    };
    let mut work = 0;
    let fonts = Letters::new(chapter.files);
    let pictures = InBook::new(chapter.book, chapter.part, allowed);
    let sources = Sources { fonts: &fonts, pictures: &pictures };
    let image = drawing.render(size, sources, &mut work);
    budget.spend(work.min(allowed).saturating_add(pictures.used().min(allowed)))?;
    match image {
        Ok(image) => Ok(drawn(image)),
        Err(why) => fault(why).map(|()| None),
    }
}
