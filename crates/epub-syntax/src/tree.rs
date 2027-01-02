//! A chapter as a tree: its elements, what is said of them, and its text (docs/plan-epub.md §5).
//!
//! What nobody is to see as text is not in it: scripts, and what is of a language that is not shown. A chapter that is not
//! proper XML ends where the fault is; what is whole before that is kept, and [`Tree::cut`] says where it ended.

use crate::entities::ENTITIES;
use crate::{Error, Meter, owned, push, units};
use paranoid_xml::{Kind as Event, Limits, Namespace, Options, Reader, Start};
use std::num::NonZeroU32;

/// The most bytes of a chapter. The largest seen has 2 MB.
pub const MAX_CHAPTER: usize = 16 << 20;
/// The most elements and pieces of text. The most elements seen are 20,160.
const MAX_NODES: usize = 400_000;
/// The most elements in each other. The most seen are 24.
const MAX_DEPTH: usize = 256;
/// The most bytes of one value; what is longer is left out. The longest seen, a picture in an address, has 12 KB.
const MAX_VALUE: usize = 1 << 20;
/// The most names of elements and of attributes, each of which is kept once. In all of XHTML, SVG and `MathML` there are some 500.
const MAX_NAMES: usize = 4096;
/// Units of work for a node, for an attribute, and for each byte of text and value that is copied.
const NODE_WORK: u64 = 120;
const ATTRIBUTE_WORK: u64 = 150;
const BYTE_WORK: u64 = 2;

/// The namespaces of what is shown, and of what books say about elements (EPUB 3.3 §2.4).
const XHTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";
const OPS: &str = "http://www.idpf.org/2007/ops";
const XLINK: &str = "http://www.w3.org/1999/xlink";

/// The language an element is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Xhtml,
    Svg,
    MathMl,
    /// None that is known, in a text of XHTML: it means nothing by itself, and what is in it is shown, as in browsers.
    Other,
}

/// A node of a [`Tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(NonZeroU32);

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Node<'t> {
    /// An element, by its name: of XHTML in small letters.
    Element(Language, &'t str),
    Text(&'t str),
}

/// A piece of the tree's text.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: u32,
    len: u32,
}

#[derive(Debug, Clone, Copy)]
enum What {
    /// Its name, and its attributes in the tree's list.
    Element(Language, u16, Span),
    Text(Span),
}

#[derive(Debug)]
struct Kept {
    what: What,
    parent: Option<NodeId>,
    first: Option<NodeId>,
    last: Option<NodeId>,
    next: Option<NodeId>,
}

/// A chapter.
#[derive(Debug, Default)]
pub struct Tree {
    nodes: Vec<Kept>,
    /// Name and value.
    attributes: Vec<(u16, Span)>,
    names: Vec<String>,
    /// The places of `names`, in the names' order.
    sorted: Vec<u16>,
    text: String,
    cut: Option<Cut>,
    /// Something in it was too long to be taken, and may have hidden or shown something.
    lacks: bool,
}

/// Where a chapter ended before its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// Why.
    pub why: Error,
    /// The elements that were not whole then and are kept for what is in them, the outermost first.
    pub open: Vec<NodeId>,
}

fn index(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

fn number(at: usize) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_e| Error::Limit("the size of a chapter"))
}

impl NodeId {
    /// Counted from 1, so that none takes no more room than one.
    fn of(at: usize) -> Result<Self, Error> {
        Ok(Self(NonZeroU32::MIN.saturating_add(number(at)?)))
    }

    /// Its place in the order of the chapter, from 0.
    #[must_use]
    pub fn index(self) -> usize {
        index(self.0.get()).saturating_sub(1)
    }
}

/// Elements whose content is not text to be read.
fn is_passed_over(name: &str) -> bool {
    matches!(name, "script" | "template")
}

/// Elements of XHTML that hold blocks, of which some may be whole where the element is not. (Of a table a part is worse
/// than nothing, and so of all else.)
fn holds_blocks(name: &str) -> bool {
    matches!(
        name,
        "html"
            | "body"
            | "div"
            | "section"
            | "article"
            | "aside"
            | "main"
            | "header"
            | "footer"
            | "nav"
            | "blockquote"
            | "ul"
            | "ol"
            | "dl"
            | "li"
            | "dd"
            | "figure"
            | "center"
            | "address"
            | "hgroup"
            | "form"
            | "fieldset"
            | "details"
            | "noscript"
    )
}

/// Elements of XHTML that are parts of a line, if no style says otherwise.
fn is_in_line(name: &str) -> bool {
    matches!(
        name,
        "a" | "abbr"
            | "acronym"
            | "audio"
            | "b"
            | "bdi"
            | "bdo"
            | "big"
            | "br"
            | "button"
            | "canvas"
            | "cite"
            | "code"
            | "del"
            | "dfn"
            | "em"
            | "font"
            | "i"
            | "iframe"
            | "img"
            | "input"
            | "ins"
            | "kbd"
            | "label"
            | "map"
            | "mark"
            | "object"
            | "q"
            | "rp"
            | "rt"
            | "ruby"
            | "s"
            | "samp"
            | "select"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "textarea"
            | "time"
            | "tt"
            | "u"
            | "var"
            | "video"
            | "wbr"
            | "head"
    )
}

impl Tree {
    /// Reads a chapter.
    ///
    /// # Errors
    /// Any [`Error`] if nothing of it can be shown; a fault further on is told by [`Tree::cut`].
    pub fn read(data: &[u8], meter: &mut Meter) -> Result<Self, Error> {
        if data.len() > MAX_CHAPTER {
            return Err(Error::Limit("the size of a chapter"));
        }
        let text = paranoid_xml::text(data)?;
        let limits = Limits { max_depth: MAX_DEPTH, max_work: meter.left(), ..Limits::default() };
        let options = Options { limits, entities: ENTITIES, ..Options::default() };
        let mut reader = Reader::new(&text.text, options);
        let mut tree = Self::default();
        let mut open = Vec::new();
        let result = tree.events(&text.text, &mut reader, &mut open, meter);
        // Charged also if it failed; never more than was left at first, and some was spent since.
        meter.spend(reader.work().min(meter.left()))?;
        // (Text that could not be made out ends the text, and then the XML is not finished: that would tell less.)
        let fault = text.problem.map(Error::from).or(result.err());
        if let Some(why) = fault {
            // For want of memory a chapter would be another each time.
            if why == Error::OutOfMemory {
                return Err(why);
            }
            tree.cut_at(why, open)?;
        }
        Ok(tree)
    }

    fn events(
        &mut self,
        text: &str,
        reader: &mut Reader<'_>,
        open: &mut Vec<NodeId>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        loop {
            // What the reader has done is paid for at the end, and must be there then.
            if reader.work() > meter.left() {
                return Err(Error::WorkLimit);
            }
            let Some(event) = reader.next_event()? else { return Ok(()) };
            match event.kind {
                Event::Start(start) => {
                    meter.spend(NODE_WORK)?;
                    if let Some(node) = self.start(&start, open.last().copied(), meter)? {
                        push(open, node)?;
                    } else {
                        reader.skip_element()?;
                    }
                }
                Event::End(_) => {
                    open.pop();
                }
                Event::Text(text) => {
                    meter.spend(units(text.len(), BYTE_WORK))?;
                    self.add_text(&text, open.last().copied(), meter)?;
                }
                Event::Doctype(_) if crate::has_own_rules(text, event.at) => {
                    return Err(Error::Refused("a chapter with a document type of its own"));
                }
                Event::Comment(_) | Event::Instruction { .. } | Event::Doctype(_) => {}
            }
        }
    }

    /// Adds the element that begins; `None` for one to be passed over with all that is in it.
    fn start(
        &mut self,
        start: &Start<'_, '_>,
        parent: Option<NodeId>,
        meter: &mut Meter,
    ) -> Result<Option<NodeId>, Error> {
        let name = start.name();
        if parent.is_none() && !name.is(XHTML, "html") {
            return Err(Error::Refused("a chapter that is no XHTML"));
        }
        let is_choice = name.namespace == Namespace::Uri(OPS);
        let language = match name.namespace {
            // Of a choice by what a reader knows, what is meant for all others is shown (EPUB 3.0.1 §2.1.3.4.2).
            Namespace::Uri(OPS) if matches!(name.local, "switch" | "default") => Language::Xhtml,
            Namespace::Uri(XHTML) => Language::Xhtml,
            Namespace::Uri(SVG) => Language::Svg,
            Namespace::Uri(MATHML) => Language::MathMl,
            // The cases of a choice, and what starts films.
            Namespace::Uri(OPS) => return Ok(None),
            Namespace::Uri(_) | Namespace::None | Namespace::Undeclared => {
                let parent = parent.and_then(|parent| self.get(parent));
                if !matches!(parent, Some(Node::Element(Language::Xhtml | Language::Other, _))) {
                    return Ok(None);
                }
                Language::Other
            }
        };
        if language != Language::Other && is_passed_over(name.local) {
            return Ok(None);
        }
        let first = self.attributes.len();
        for attribute in start.attributes() {
            meter.spend(ATTRIBUTE_WORK.saturating_add(units(attribute.value.len(), BYTE_WORK)))?;
            let local = attribute.name.local;
            // What stands before a colon here is the book's own word for these namespaces; ours is always the same.
            let name = match attribute.name.namespace {
                Namespace::None => local,
                Namespace::Uri(OPS) if local == "type" => "epub:type",
                Namespace::Uri(XLINK) if local == "href" => "xlink:href",
                Namespace::Uri(paranoid_xml::XML) if local == "lang" => "xml:lang",
                Namespace::Uri(_) | Namespace::Undeclared => continue,
            };
            // Those that begin with `on` are scripts.
            if name.starts_with("on") {
                continue;
            }
            if attribute.value.len() > MAX_VALUE {
                self.lacks = true;
                continue;
            }
            let said = (self.name(name)?, self.copy(attribute.value)?);
            push(&mut self.attributes, said)?;
        }
        let count = self.attributes.len().saturating_sub(first);
        let attributes = Span { start: number(first)?, len: number(count)? };
        let name = self.name(if is_choice { "div" } else { name.local })?;
        self.add(What::Element(language, name, attributes), parent).map(Some)
    }

    fn add_text(
        &mut self,
        text: &str,
        parent: Option<NodeId>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        // (Outside the one element there is only white space.)
        let Some(parent) = parent else { return Ok(()) };
        let last = self.kept(parent).and_then(|kept| kept.last);
        let added = self.copy(text)?;
        // Text comes in any number of pieces: what follows right on text belongs to it.
        if let Some(Kept { what: What::Text(span), .. }) =
            last.and_then(|last| self.nodes.get_mut(last.index()))
            && span.start.checked_add(span.len) == Some(added.start)
        {
            span.len = span.len.saturating_add(added.len);
            return Ok(());
        }
        meter.spend(NODE_WORK)?;
        self.add(What::Text(added), Some(parent)).map(|_| ())
    }

    fn add(&mut self, what: What, parent: Option<NodeId>) -> Result<NodeId, Error> {
        if self.nodes.len() >= MAX_NODES {
            return Err(Error::Limit("the number of elements"));
        }
        let id = NodeId::of(self.nodes.len())?;
        push(&mut self.nodes, Kept { what, parent, first: None, last: None, next: None })?;
        let before =
            parent.and_then(|parent| self.nodes.get_mut(parent.index())).and_then(|kept| {
                kept.first.get_or_insert(id);
                kept.last.replace(id)
            });
        if let Some(before) = before.and_then(|before| self.nodes.get_mut(before.index())) {
            before.next = Some(id);
        }
        Ok(id)
    }

    /// The number of a name, which is kept once.
    fn name(&mut self, name: &str) -> Result<u16, Error> {
        let of = |at: &u16| self.names.get(usize::from(*at)).map_or("", String::as_str);
        match self.sorted.binary_search_by(|at| of(at).cmp(name)) {
            Ok(place) => Ok(self.sorted.get(place).copied().unwrap_or(0)),
            Err(place) => {
                if self.names.len() >= MAX_NAMES {
                    return Err(Error::Limit("the number of names"));
                }
                let at = u16::try_from(self.names.len()).unwrap_or(u16::MAX);
                push(&mut self.names, owned(name)?)?;
                self.sorted.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                self.sorted.insert(place, at);
                Ok(at)
            }
        }
    }

    fn copy(&mut self, text: &str) -> Result<Span, Error> {
        let span = Span { start: number(self.text.len())?, len: number(text.len())? };
        self.text.try_reserve(text.len()).map_err(|_e| Error::OutOfMemory)?;
        self.text.push_str(text);
        Ok(span)
    }

    /// The chapter ended at a fault, with these elements open. All others are whole. What stays is what comes before the
    /// last block that is whole and that block, in the innermost of the open elements that has one; those around it are
    /// closed there.
    fn cut_at(&mut self, why: Error, mut open: Vec<NodeId>) -> Result<(), Error> {
        let holds = |node: &NodeId| match self.get(*node) {
            Some(Node::Element(Language::Xhtml, name)) => holds_blocks(name),
            _ => false,
        };
        // All that is within one that cannot be shown in part goes with it.
        let count = open.iter().take_while(|node| holds(node)).count();
        let mut broken = open.get(count).copied();
        open.truncate(count);
        while let Some(&innermost) = open.last() {
            if self.keep_whole(innermost, broken) {
                break;
            }
            broken = open.pop();
        }
        // The second is the body, without which there is nothing to see.
        if open.len() < 2 {
            return Err(why);
        }
        self.cut = Some(Cut { why, open });
        Ok(())
    }

    /// Leaves an element the children before `broken`, up to the last that is a block; `false` if there is none.
    fn keep_whole(&mut self, element: NodeId, broken: Option<NodeId>) -> bool {
        let whole = self.children(element).take_while(|child| Some(*child) != broken);
        let last = whole.filter(|child| self.is_block(*child)).last();
        if let Some(kept) = last.and_then(|last| self.nodes.get_mut(last.index())) {
            kept.next = None;
        }
        if let Some(kept) = self.nodes.get_mut(element.index()) {
            kept.last = last;
            if last.is_none() {
                kept.first = None;
            }
        }
        last.is_some()
    }

    /// Whether a node is something that stands by itself, and not a part of a line.
    fn is_block(&self, node: NodeId) -> bool {
        match self.get(node) {
            Some(Node::Element(Language::Xhtml, name)) => !is_in_line(name),
            _ => false,
        }
    }

    fn kept(&self, node: NodeId) -> Option<&Kept> {
        self.nodes.get(node.index())
    }

    fn piece(&self, span: Span) -> &str {
        let start = index(span.start);
        self.text.get(start..start.saturating_add(index(span.len))).unwrap_or_default()
    }

    fn word(&self, name: u16) -> &str {
        self.names.get(usize::from(name)).map_or("", String::as_str)
    }

    /// The element `html`.
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        self.nodes.first().and_then(|_| NodeId::of(0).ok())
    }

    /// All nodes in the order of the chapter: each stands before what is in it.
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        (0..self.nodes.len()).filter_map(|at| NodeId::of(at).ok())
    }

    /// What a node is; `None` for one of another tree.
    #[must_use]
    pub fn get(&self, node: NodeId) -> Option<Node<'_>> {
        Some(match self.kept(node)?.what {
            What::Element(language, name, _) => Node::Element(language, self.word(name)),
            What::Text(span) => Node::Text(self.piece(span)),
        })
    }

    #[must_use]
    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
        self.kept(node)?.parent
    }

    /// The children of an element, in their order.
    pub fn children(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let first = self.kept(node).and_then(|kept| kept.first);
        std::iter::successors(first, |child| self.kept(*child)?.next)
    }

    /// What is said of an element: names and values. Of names with a namespace there are `epub:type`, `xlink:href` and
    /// `xml:lang`.
    pub fn attributes(&self, node: NodeId) -> impl Iterator<Item = (&str, &str)> + '_ {
        let span = match self.kept(node).map(|kept| kept.what) {
            Some(What::Element(_, _, span)) => span,
            Some(What::Text(_)) | None => Span { start: 0, len: 0 },
        };
        let start = index(span.start);
        let said = self.attributes.get(start..start.saturating_add(index(span.len)));
        let said = said.unwrap_or_default().iter();
        said.map(|(name, value)| (self.word(*name), self.piece(*value)))
    }

    #[must_use]
    pub fn attribute(&self, node: NodeId, name: &str) -> Option<&str> {
        self.attributes(node).find(|said| said.0 == name).map(|said| said.1)
    }

    /// How many nodes there are; the numbers of all ([`NodeId::index`]) are less.
    #[must_use]
    pub fn count(&self) -> usize {
        self.nodes.len()
    }

    /// Whether something was left out that was too long.
    #[must_use]
    pub fn lacks(&self) -> bool {
        self.lacks
    }

    /// Where the chapter ended, if not at its end.
    #[must_use]
    pub fn cut(&self) -> Option<&Cut> {
        self.cut.as_ref()
    }
}
