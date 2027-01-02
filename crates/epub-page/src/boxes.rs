//! The boxes of a chapter (CSS 2.1 §9.2 and §17.2): what stands below what, and what stands in lines. Where all of it goes
//! is not known yet. White space is as it is shown, but for that at the ends of lines.

mod tables;

use crate::counting::{number, quotes};
use crate::formula;
use crate::styled::{StyleId, Styled};
use crate::{Error, push, spend};
use mainsheet_css::{
    Address, Colour, Content, ContentPart, Display, Float, ListStyle, Meter, Paint, Position,
    Quotes, Style, TextTransform, WhiteSpace,
};
use mainsheet_epub_syntax::{Language, Node, NodeId, Tree};

/// Units of work for a node, and for each byte of text.
const NODE_WORK: u64 = 200;
const BYTE_WORK: u64 = 8;
const FORMULA_WORK: u64 = 100;
/// The most letters that styles add to one element, and to a chapter, in bytes.
const MAX_ADDED: usize = 1024;
const MAX_ADDED_ALL: usize = 1 << 20;
/// Units of work for an element in a line that has a block in it, closed before that and opened behind it; and the most of them, of 48 bytes.
const OPEN_WORK: u64 = 60;
const MAX_OPENED: usize = 1 << 21;

/// A box of a [`Boxes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BoxId(u32);

/// What is in a line, or belongs to where it stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A piece of [`Boxes::text`]. If it is from the chapter: from which text, and from which byte of that on.
    Text {
        style: StyleId,
        start: u32,
        len: u32,
        from: Option<(NodeId, u32)>,
    },
    /// An element begins, with its edge; or goes on, after a block stood in it.
    Open {
        style: StyleId,
        node: Option<NodeId>,
        goes_on: bool,
    },
    /// It ends; or it is broken off by a block.
    Close {
        style: StyleId,
        goes_on: bool,
    },
    /// The line ends here.
    Break {
        style: StyleId,
    },
    /// A box that stands in the line as a letter does.
    Atom(BoxId),
    Float(BoxId),
    /// One that is placed by itself, and stood here.
    Placed(BoxId),
}

/// Where a picture comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    /// From the element's address (`src`); its other text is there too.
    Named(NodeId),
    /// It is drawn in the chapter itself.
    Drawn(NodeId),
    /// From an address in a sheet.
    Styled(Address),
}

/// What is in a box.
#[derive(Debug, Clone, PartialEq)]
pub enum Inside {
    Lines(Vec<Item>),
    Blocks(Vec<BoxId>),
    Table(Table),
    Picture(Picture),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// The element it is of; none for one that only holds others together.
    pub node: Option<NodeId>,
    /// Its style; if it is of no element, that of what it is in, of which only the inherited half counts.
    pub style: StyleId,
    pub is_nameless: bool,
    /// What stands beside its first line: an item's number or mark.
    pub mark: Option<String>,
    /// How many bytes of the chapter's text stand before its end: for a picture, which has none in it, that tells where it stands.
    pub at: u32,
    pub inside: Inside,
}

/// Which rows of a table stand first on each page, and which last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Head,
    Body,
    Foot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub block: BoxId,
    /// How many columns and rows it goes over. 0 rows are all that follow in its group.
    pub columns: u32,
    pub rows: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub node: Option<NodeId>,
    /// If it has one of its own.
    pub style: Option<StyleId>,
    /// Which of the table's groups it is in.
    pub group: u32,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    pub captions: Vec<BoxId>,
    /// Each column that is spoken of: its style, and how many it is for.
    pub columns: Vec<(StyleId, u32)>,
    pub groups: Vec<(Group, Option<StyleId>)>,
    pub rows: Vec<Row>,
}

/// All boxes of a chapter.
#[derive(Debug)]
pub struct Boxes {
    all: Vec<Block>,
    /// All text that is shown, item after item.
    text: String,
    root: BoxId,
    /// The style whose background is that of all the page: that of the outermost element, or if it has none that of `body` (CSS 2.1 §14.2).
    ground: StyleId,
    /// Whether there are formulas, which are written in a row.
    has_formulas: bool,
}

impl Boxes {
    /// The boxes of the element `body`, or of the whole chapter if there is none.
    ///
    /// # Errors
    /// [`Error::Styles`] if the work is used up, [`Error::Limit`], [`Error::OutOfMemory`].
    pub fn new(tree: &Tree, styled: &Styled, meter: &mut Meter) -> Result<Self, Error> {
        let mut making = Making {
            tree,
            styled,
            boxes: Vec::new(),
            text: String::new(),
            depth: 0,
            added: 0,
            opened: 0,
            has_formulas: false,
            meter,
        };
        let is_body = |node: &NodeId| matches!(tree.get(*node), Some(Node::Element(_, "body")));
        let top = tree.root().ok_or(Error::Limit("a chapter without a root"))?;
        let body = tree.children(top).find(is_body).unwrap_or(top);
        let root = making.block(body, None)?;
        let (outer, looks) = styled.of(top);
        let ground = match looks.background_color {
            Paint::Is(Colour { alpha: 0, .. }) => styled.of(body).0,
            Paint::Is(_) | Paint::Text => outer,
        };
        let Making { boxes, text, has_formulas, .. } = making;
        Ok(Self { all: boxes, text, root, ground, has_formulas })
    }

    /// All boxes, each behind those in it.
    pub(crate) fn blocks(&self) -> impl Iterator<Item = (BoxId, &Block)> {
        (0..).map(BoxId).zip(&self.all)
    }

    /// All pictures that stand in boxes.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &Picture> {
        self.all.iter().filter_map(|block| match &block.inside {
            Inside::Picture(picture) => Some(picture),
            Inside::Lines(_) | Inside::Blocks(_) | Inside::Table(_) => None,
        })
    }

    /// The style whose background is that of all the page.
    #[must_use]
    pub fn ground(&self) -> StyleId {
        self.ground
    }

    #[must_use]
    pub fn root(&self) -> BoxId {
        self.root
    }

    #[must_use]
    pub fn get(&self, id: BoxId) -> Option<&Block> {
        self.all.get(usize::try_from(id.0).ok()?)
    }

    /// The text of a piece.
    #[must_use]
    pub fn text(&self, start: u32, len: u32) -> &str {
        let start = usize::try_from(start).unwrap_or(usize::MAX);
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        self.text.get(start..start.saturating_add(len)).unwrap_or_default()
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.all.len()
    }

    #[must_use]
    pub fn has_formulas(&self) -> bool {
        self.has_formulas
    }
}

/// What is being put into a box: lines as long as nothing but lines is in it.
struct Flow {
    blocks: Vec<BoxId>,
    run: Vec<Item>,
    /// The elements that are open in the line, the outermost first.
    open: Vec<(StyleId, NodeId)>,
    /// Whether a space that comes next would stand beside another, or at the beginning.
    after_space: bool,
    /// Whether the line has anything that is seen.
    has_ink: bool,
    /// Whether a word begins with the next letter.
    at_word: bool,
    /// The style of the first letter, until it was met.
    first_letter: Option<StyleId>,
}

impl Flow {
    fn new(first_letter: Option<StyleId>) -> Self {
        Self {
            blocks: Vec::new(),
            run: Vec::new(),
            open: Vec::new(),
            after_space: true,
            has_ink: false,
            at_word: true,
            first_letter,
        }
    }
}

/// How a display takes its place among others.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    None,
    Inline,
    Atom,
    Block,
    /// A part of a table.
    Part,
}

fn way(display: Display) -> Way {
    match display {
        Display::None => Way::None,
        Display::Inline => Way::Inline,
        Display::InlineBlock | Display::InlineTable => Way::Atom,
        Display::Block | Display::ListItem | Display::Table => Way::Block,
        Display::TableRow
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableCell
        | Display::TableCaption
        | Display::TableColumn
        | Display::TableColumnGroup => Way::Part,
    }
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

struct Making<'a, 'm> {
    tree: &'a Tree,
    styled: &'a Styled,
    boxes: Vec<Block>,
    text: String,
    /// How deep in quotations the text is.
    depth: usize,
    added: usize,
    /// How often an element in a line was opened again behind a block that stands in it.
    opened: usize,
    has_formulas: bool,
    meter: &'m mut Meter,
}

impl<'a> Making<'a, '_> {
    fn spend(&mut self, units: u64) -> Result<(), Error> {
        spend(self.meter, units)
    }

    /// The style of an element, or of what a text is in.
    fn style(&self, node: NodeId) -> (StyleId, &'a Style) {
        let is_text = matches!(self.tree.get(node), Some(Node::Text(_)));
        let element = if is_text { self.tree.parent(node).unwrap_or(node) } else { node };
        self.styled.of(element)
    }

    fn name(&self, node: NodeId) -> Option<(Language, &'a str)> {
        match self.tree.get(node)? {
            Node::Element(language, name) => Some((language, name)),
            Node::Text(_) => None,
        }
    }

    fn add(&mut self, block: Block) -> Result<BoxId, Error> {
        let id =
            u32::try_from(self.boxes.len()).map_err(|_e| Error::Limit("the number of boxes"))?;
        push(&mut self.boxes, block)?;
        Ok(BoxId(id))
    }

    fn nameless(&mut self, style: StyleId, inside: Inside) -> Result<BoxId, Error> {
        self.add(Block { node: None, style, is_nameless: true, mark: None, at: self.at(), inside })
    }

    /// How many bytes of text there are so far.
    fn at(&self) -> u32 {
        u32::try_from(self.text.len()).unwrap_or(u32::MAX)
    }

    /// The picture that an element is, if it is one and not what is in it.
    fn picture(&self, node: NodeId) -> Option<Picture> {
        match self.name(node)? {
            (Language::Xhtml, "img") => Some(Picture::Named(node)),
            (Language::Svg, _) => Some(Picture::Drawn(node)),
            (Language::MathMl, "math") if self.tree.attribute(node, "altimg").is_some() => {
                Some(Picture::Named(node))
            }
            _ => None,
        }
    }

    /// The box of an element, whatever way it takes. `first_letter` is from what it stands first in.
    fn block(&mut self, node: NodeId, first_letter: Option<StyleId>) -> Result<BoxId, Error> {
        self.spend(NODE_WORK)?;
        let (style, looks) = self.style(node);
        let inside = if let Some(picture) = self.picture(node) {
            Inside::Picture(picture)
        } else if matches!(looks.display, Display::Table | Display::InlineTable) {
            let nodes: Vec<NodeId> = self.tree.children(node).collect();
            Inside::Table(self.table(style, &nodes)?)
        } else {
            let mut flow = Flow::new(self.styled.first_letter(node).or(first_letter));
            self.whole(node, &mut flow)?;
            self.finish(style, flow)?
        };
        self.add(Block {
            node: Some(node),
            style,
            is_nameless: false,
            mark: None,
            at: self.at(),
            inside,
        })
    }

    /// What is in an element, with what styles put before and behind it.
    fn whole(&mut self, node: NodeId, flow: &mut Flow) -> Result<(), Error> {
        let (before, after) = self.styled.around(node);
        if let Some(before) = before {
            self.made(node, before, flow)?;
        }
        if matches!(self.name(node), Some((Language::MathMl, _))) {
            self.has_formulas = true;
            let row = formula::row(self.tree, node, self.meter)?;
            // What lies deep in it was copied as often as it is deep.
            self.spend(u64::try_from(row.len()).unwrap_or(u64::MAX).saturating_mul(FORMULA_WORK))?;
            self.letters(&row, None, self.style(node).0, flow)?;
        } else {
            let nodes: Vec<NodeId> = self.tree.children(node).collect();
            self.nodes(&nodes, flow)?;
        }
        if let Some(after) = after {
            self.made(node, after, flow)?;
        }
        Ok(())
    }

    fn finish(&mut self, style: StyleId, mut flow: Flow) -> Result<Inside, Error> {
        if flow.blocks.is_empty() {
            return Ok(Inside::Lines(flow.run));
        }
        self.flush(style, &mut flow)?;
        Ok(Inside::Blocks(flow.blocks))
    }

    /// Before a block, and at the end: what stood in lines becomes a box of its own.
    fn flush(&mut self, style: StyleId, flow: &mut Flow) -> Result<(), Error> {
        let count = flow.open.len();
        self.spend(u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(OPEN_WORK))?;
        self.opened = self.opened.saturating_add(count);
        if self.opened > MAX_OPENED {
            return Err(Error::Limit("the elements in lines with blocks between them"));
        }
        for (style, _) in flow.open.iter().rev() {
            push(&mut flow.run, Item::Close { style: *style, goes_on: true })?;
        }
        let mut run = std::mem::take(&mut flow.run);
        if !flow.has_ink {
            // Of a line with nothing in it only that is kept which is not of the line.
            run.retain(|item| matches!(item, Item::Float(_) | Item::Placed(_)));
        }
        if !run.is_empty() {
            let id = self.nameless(style, Inside::Lines(run))?;
            push(&mut flow.blocks, id)?;
        }
        (flow.after_space, flow.has_ink, flow.at_word) = (true, false, true);
        for (style, node) in &flow.open {
            push(&mut flow.run, Item::Open { style: *style, node: Some(*node), goes_on: true })?;
        }
        Ok(())
    }

    /// Nodes beside each other, all in one element.
    fn nodes(&mut self, nodes: &[NodeId], flow: &mut Flow) -> Result<(), Error> {
        let mut counter =
            nodes.first().map_or(Counter { next: 1, step: 1 }, |first| self.counter(*first, nodes));
        let mut rest = nodes;
        while let Some((node, more)) = rest.split_first() {
            // Parts of a table without one: as many as stand together get one.
            let parts = self.parts(rest);
            if let Some((some, more)) = rest.split_at_checked(parts).filter(|_| parts > 0) {
                let (style, _) = self.style(self.tree.parent(*node).unwrap_or(*node));
                let table = self.table(style, some)?;
                self.flush(style, flow)?;
                let id = self.nameless(style, Inside::Table(table))?;
                push(&mut flow.blocks, id)?;
                rest = more;
                continue;
            }
            rest = more;
            self.node(*node, flow, &mut counter)?;
        }
        Ok(())
    }

    /// How many nodes from the first on are parts of a table, and spaces between them.
    fn parts(&self, nodes: &[NodeId]) -> usize {
        let mut count = 0usize;
        for (at, node) in nodes.iter().enumerate() {
            let is_part = match self.tree.get(*node) {
                Some(Node::Text(text)) if text.chars().all(is_space) => continue,
                Some(Node::Element(..)) => way(self.style(*node).1.display) == Way::Part,
                _ => false,
            };
            if !is_part {
                break;
            }
            count = at.saturating_add(1);
        }
        count
    }

    fn node(&mut self, node: NodeId, flow: &mut Flow, counter: &mut Counter) -> Result<(), Error> {
        self.spend(NODE_WORK)?;
        let (style, looks) = self.style(node);
        if let Some(Node::Text(text)) = self.tree.get(node) {
            return self.letters(text, Some(node), style, flow);
        }
        let way = way(looks.display);
        if way == Way::None {
            return Ok(());
        }
        let first_letter = flow.first_letter.filter(|_| !flow.has_ink && flow.blocks.is_empty());
        if matches!(looks.position, Position::Absolute | Position::Fixed) {
            let id = self.block(node, None)?;
            return push(&mut flow.run, Item::Placed(id));
        }
        if looks.float != Float::None {
            let id = self.block(node, None)?;
            return push(&mut flow.run, Item::Float(id));
        }
        match way {
            Way::Inline if self.picture(node).is_none() => self.inline(node, style, flow),
            Way::Inline | Way::Atom => {
                let id = self.block(node, None)?;
                (flow.after_space, flow.has_ink, flow.at_word) = (false, true, true);
                flow.first_letter = None;
                push(&mut flow.run, Item::Atom(id))
            }
            Way::None | Way::Block | Way::Part => {
                let (outer, _) = self.style(self.tree.parent(node).unwrap_or(node));
                self.flush(outer, flow)?;
                flow.first_letter = None;
                let mark = if looks.display == Display::ListItem {
                    counter.item(self.tree, node, looks.list_style)
                } else {
                    None
                };
                let id = self.item(node, first_letter, mark)?;
                push(&mut flow.blocks, id)
            }
        }
    }

    /// A block, and if it is an item of a list its mark: beside it, or as the first thing in it.
    fn item(
        &mut self,
        node: NodeId,
        first_letter: Option<StyleId>,
        mark: Option<String>,
    ) -> Result<BoxId, Error> {
        let (style, looks) = self.style(node);
        let Some(mark) = mark else { return self.block(node, first_letter) };
        if !looks.is_list_inside {
            let id = self.block(node, first_letter)?;
            if let Some(block) = self.boxes.last_mut() {
                block.mark = Some(mark);
            }
            return Ok(id);
        }
        self.spend(NODE_WORK)?;
        let mut flow = Flow::new(self.styled.first_letter(node).or(first_letter));
        let first_letter = flow.first_letter.take();
        self.letters(&(mark + "\u{A0}"), None, style, &mut flow)?;
        flow.first_letter = first_letter;
        self.whole(node, &mut flow)?;
        let inside = self.finish(style, flow)?;
        self.add(Block {
            node: Some(node),
            style,
            is_nameless: false,
            mark: None,
            at: self.at(),
            inside,
        })
    }

    fn inline(&mut self, node: NodeId, style: StyleId, flow: &mut Flow) -> Result<(), Error> {
        if matches!(self.name(node), Some((Language::Xhtml, "br"))) {
            (flow.after_space, flow.has_ink, flow.at_word) = (true, true, true);
            return push(&mut flow.run, Item::Break { style });
        }
        push(&mut flow.run, Item::Open { style, node: Some(node), goes_on: false })?;
        push(&mut flow.open, (style, node))?;
        self.whole(node, flow)?;
        flow.open.pop();
        push(&mut flow.run, Item::Close { style, goes_on: false })
    }

    /// What a style puts before or behind an element: a box as any other, in it.
    fn made(&mut self, node: NodeId, style: StyleId, flow: &mut Flow) -> Result<(), Error> {
        let looks = self.styled.style_of(style);
        let Content::Parts(parts) = &looks.content else { return Ok(()) };
        let way = way(looks.display);
        if way == Way::None {
            return Ok(());
        }
        let is_placed = matches!(looks.position, Position::Absolute | Position::Fixed);
        if way == Way::Inline && !is_placed && looks.float == Float::None {
            push(&mut flow.run, Item::Open { style, node: None, goes_on: false })?;
            self.content(node, parts, style, flow)?;
            return push(&mut flow.run, Item::Close { style, goes_on: false });
        }
        let mut own = Flow::new(None);
        self.content(node, parts, style, &mut own)?;
        let inside = Inside::Lines(own.run);
        let id = self.add(Block {
            node: None,
            style,
            is_nameless: false,
            mark: None,
            at: self.at(),
            inside,
        })?;
        if is_placed {
            return push(&mut flow.run, Item::Placed(id));
        }
        if looks.float != Float::None {
            return push(&mut flow.run, Item::Float(id));
        }
        if way == Way::Atom {
            (flow.after_space, flow.has_ink) = (false, true);
            return push(&mut flow.run, Item::Atom(id));
        }
        self.flush(self.style(node).0, flow)?;
        push(&mut flow.blocks, id)
    }

    fn content(
        &mut self,
        node: NodeId,
        parts: &[ContentPart],
        style: StyleId,
        flow: &mut Flow,
    ) -> Result<(), Error> {
        let mut text = String::new();
        for part in parts {
            match part {
                ContentPart::Text(part) => text.push_str(part),
                ContentPart::Attribute(name) => {
                    text.push_str(self.tree.attribute(node, name).unwrap_or_default());
                }
                ContentPart::OpenQuote { is_shown } => {
                    if *is_shown {
                        text.push_str(&self.quote(node, style, true));
                    }
                    self.depth = self.depth.saturating_add(1);
                }
                ContentPart::CloseQuote { is_shown } => {
                    self.depth = self.depth.saturating_sub(1);
                    if *is_shown {
                        text.push_str(&self.quote(node, style, false));
                    }
                }
                ContentPart::Picture(address) => {
                    self.letters(&std::mem::take(&mut text), None, style, flow)?;
                    let picture = Inside::Picture(Picture::Styled(address.clone()));
                    let id = self.nameless(style, picture)?;
                    (flow.after_space, flow.has_ink) = (false, true);
                    push(&mut flow.run, Item::Atom(id))?;
                }
            }
            if text.len() > MAX_ADDED {
                let cut = (0..=MAX_ADDED).rev().find(|at| text.is_char_boundary(*at));
                text.truncate(cut.unwrap_or(0));
                break;
            }
        }
        self.added = self.added.saturating_add(text.len());
        if self.added > MAX_ADDED_ALL {
            return Err(Error::Limit("the text that styles add"));
        }
        self.letters(&text, None, style, flow)
    }

    /// The mark that opens or closes a quotation at this depth.
    fn quote(&self, node: NodeId, style: StyleId, opens: bool) -> String {
        let pick = |pair: (&str, &str)| (if opens { pair.0 } else { pair.1 }).to_owned();
        match &self.styled.style_of(style).quotes {
            Quotes::None => String::new(),
            Quotes::Pairs(pairs) => {
                // The last pair is for all that lie deeper.
                let pair = pairs.get(self.depth).or(pairs.last());
                pair.map_or_else(String::new, |(open, close)| pick((open, close)))
            }
            Quotes::Auto => {
                let mut up = std::iter::successors(Some(node), |node| self.tree.parent(*node));
                let language = |node| {
                    self.tree
                        .attribute(node, "xml:lang")
                        .or_else(|| self.tree.attribute(node, "lang"))
                };
                let [outer, inner] = quotes(up.find_map(language).unwrap_or_default());
                pick(if self.depth == 0 { outer } else { inner })
            }
        }
    }

    /// Text, as its style shows it. `node` is where in the chapter it stands.
    fn letters(
        &mut self,
        text: &str,
        node: Option<NodeId>,
        style: StyleId,
        flow: &mut Flow,
    ) -> Result<(), Error> {
        self.spend(u64::try_from(text.len()).unwrap_or(u64::MAX).saturating_mul(BYTE_WORK))?;
        // No letter becomes more than three times as long.
        self.text.try_reserve(text.len().saturating_mul(3)).map_err(|_e| Error::OutOfMemory)?;
        let looks = self.styled.style_of(style);
        let is_kept = matches!(looks.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        let keeps_lines = is_kept || looks.white_space == WhiteSpace::PreLine;
        let mut piece = Piece { start: self.text.len(), from: 0, style };
        let mut letters = text.char_indices();
        while let Some((at, c)) = letters.next() {
            if c == '\n' && keeps_lines {
                self.end(&mut piece, node, at.saturating_add(1), flow)?;
                push(&mut flow.run, Item::Break { style })?;
                (flow.after_space, flow.has_ink, flow.at_word) = (true, true, true);
                continue;
            }
            if is_space(c) && !is_kept {
                if flow.after_space {
                    // It is not shown: what follows begins a piece of its own.
                    self.end(&mut piece, node, at.saturating_add(1), flow)?;
                } else {
                    self.text.push(' ');
                }
                (flow.after_space, flow.at_word) = (true, true);
                continue;
            }
            if let Some(first) = flow.first_letter.filter(|_| !is_space(c)) {
                flow.first_letter = None;
                self.end(&mut piece, node, at, flow)?;
                let rest = text.get(at..).unwrap_or_default();
                let len = first_letter(rest);
                self.first(rest.get(..len).unwrap_or_default(), first, (node, at), flow)?;
                let next = at.saturating_add(len);
                piece = Piece { start: self.text.len(), from: next, style };
                while letters.clone().next().is_some_and(|(at, _)| at < next) {
                    letters.next();
                }
                continue;
            }
            let before = self.text.len();
            self.letter(c, looks.text_transform, flow.at_word);
            flow.at_word = !(c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}'));
            (flow.after_space, flow.has_ink) = (false, true);
            if self.text.len().saturating_sub(before) != c.len_utf8() {
                self.end(&mut piece, node, at.saturating_add(c.len_utf8()), flow)?;
            }
        }
        self.end(&mut piece, node, text.len(), flow)
    }

    fn letter(&mut self, c: char, transform: TextTransform, at_word: bool) {
        match transform {
            TextTransform::Uppercase => self.text.extend(c.to_uppercase()),
            TextTransform::Lowercase => self.text.extend(c.to_lowercase()),
            TextTransform::Capitalize if at_word => self.text.extend(c.to_uppercase()),
            TextTransform::None | TextTransform::Capitalize => self.text.push(c),
        }
    }

    /// Ends a piece of text; the next is from this byte on.
    fn end(
        &mut self,
        piece: &mut Piece,
        node: Option<NodeId>,
        next: usize,
        flow: &mut Flow,
    ) -> Result<(), Error> {
        let long = Error::Limit("the text of a chapter");
        let number = |at: usize| u32::try_from(at).map_err(|_e| long);
        let len = self.text.len().saturating_sub(piece.start);
        if len > 0 {
            let from = match node {
                Some(node) => Some((node, number(piece.from)?)),
                None => None,
            };
            let item = Item::Text {
                style: piece.style,
                start: number(piece.start)?,
                len: number(len)?,
                from,
            };
            push(&mut flow.run, item)?;
        }
        (piece.start, piece.from) = (self.text.len(), next);
        Ok(())
    }

    /// The first letter of a block, which has a style of its own: in the line, or as a box beside it.
    fn first(
        &mut self,
        text: &str,
        style: StyleId,
        (node, at): (Option<NodeId>, usize),
        flow: &mut Flow,
    ) -> Result<(), Error> {
        let looks = self.styled.style_of(style);
        let mut piece = Piece { start: self.text.len(), from: at, style };
        for (i, c) in text.char_indices() {
            self.letter(c, looks.text_transform, i == 0);
        }
        (flow.after_space, flow.has_ink, flow.at_word) = (false, true, false);
        let is_beside = looks.float != Float::None;
        if is_beside {
            let mut own = Flow::new(None);
            self.end(&mut piece, node, 0, &mut own)?;
            let inside = Inside::Lines(own.run);
            let id = self.add(Block {
                node: None,
                style,
                is_nameless: false,
                mark: None,
                at: self.at(),
                inside,
            })?;
            return push(&mut flow.run, Item::Float(id));
        }
        push(&mut flow.run, Item::Open { style, node: None, goes_on: false })?;
        self.end(&mut piece, node, 0, flow)?;
        push(&mut flow.run, Item::Close { style, goes_on: false })
    }

    /// How the items among these nodes are counted.
    fn counter(&self, first: NodeId, nodes: &[NodeId]) -> Counter {
        let list = self
            .tree
            .parent(first)
            .filter(|list| self.name(*list) == Some((Language::Xhtml, "ol")));
        let Some(list) = list else { return Counter { next: 1, step: 1 } };
        let start = self.tree.attribute(list, "start").and_then(whole);
        if self.tree.attribute(list, "reversed").is_none() {
            return Counter { next: start.unwrap_or(1), step: 1 };
        }
        let is_item = |node: &&NodeId| {
            self.name(**node).is_some() && self.style(**node).1.display == Display::ListItem
        };
        let count = i32::try_from(nodes.iter().filter(is_item).count()).unwrap_or(i32::MAX);
        Counter { next: start.unwrap_or(count), step: -1 }
    }
}

/// A piece of text that is not ended: where it begins in the text that is shown, and from which byte of its own text.
struct Piece {
    start: usize,
    from: usize,
    style: StyleId,
}

/// The number of the next item.
#[derive(Clone, Copy)]
struct Counter {
    next: i32,
    step: i32,
}

/// A whole number with a sign.
fn whole(text: &str) -> Option<i32> {
    text.trim_ascii().parse().ok()
}

impl Counter {
    fn item(&mut self, tree: &Tree, node: NodeId, style: ListStyle) -> Option<String> {
        if let Some(value) = tree.attribute(node, "value").and_then(whole) {
            self.next = value;
        }
        let written = number(style, self.next);
        self.next = self.next.saturating_add(self.step);
        if written.is_empty() {
            return None;
        }
        let is_mark = matches!(style, ListStyle::Disc | ListStyle::Circle | ListStyle::Square);
        Some(if is_mark { written } else { written + "." })
    }
}

/// How many bytes the first letter has, with the signs around it (CSS 2.1 §5.12.2), and marks on it.
fn first_letter(text: &str) -> usize {
    let is_sign = |c: char| {
        c.is_ascii_punctuation()
            || matches!(c, '\u{A1}' | '\u{AB}' | '\u{BB}' | '\u{BF}' | '\u{2010}'..='\u{2027}' | '\u{3008}'..='\u{3011}')
    };
    let mut len = 0usize;
    let mut has_letter = false;
    for c in text.chars() {
        let is_mark = matches!(c, '\u{300}'..='\u{36F}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}');
        if is_space(c) || (has_letter && !is_mark && !is_sign(c)) {
            break;
        }
        has_letter |= !is_sign(c) && !is_mark;
        len = len.saturating_add(c.len_utf8());
    }
    len
}
