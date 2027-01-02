//! What each element of a chapter looks like: from the root down, in one pass, after its children were counted.

use crate::hints::{Cells, hints};
use crate::sheets::{Sheets, sheets};
use crate::{Error, push};
use mainsheet_css::{
    Base, Content, Element, FontFace, Found, Meter, Place, Pseudo, Rules, Set, Sheet, Style,
    Styler, Walk,
};
use mainsheet_epub_syntax::{Book, Language, Node, NodeId, PartId, Tree};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Units of work for an element besides its styles: its place, and looking for one that is styled alike.
const ELEMENT_WORK: u64 = 300;
/// The most styles that are kept to be found again: then it begins anew. A chapter has some fifty.
const MAX_KEPT: usize = 4096;
/// The most rules and letters that are kept for that, of 12 bytes and of one: 12 MiB.
const MAX_KEPT_PARTS: usize = 1 << 20;
/// The most styles of a chapter: 64 MiB. The most seen are some hundreds.
const MAX_STYLES: usize = 100_000;

/// The things of an element that have a look of their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Parts {
    before: Option<u32>,
    after: Option<u32>,
    first_line: Option<u32>,
    first_letter: Option<u32>,
}

/// What an element looks like, and what is of it.
#[derive(Debug, Clone, Copy)]
pub struct Looks<'s> {
    pub style: &'s Style,
    /// What stands before all that is in it, and behind.
    pub before: Option<&'s Style>,
    pub after: Option<&'s Style>,
    pub first_line: Option<&'s Style>,
    pub first_letter: Option<&'s Style>,
}

/// A style of a [`Styled`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct StyleId(u32);

/// A chapter with its styles.
#[derive(Debug)]
pub struct Styled {
    /// Those that differ. Elements that are styled alike have the same.
    styles: Vec<Style>,
    /// That of what the root is in, which is the first of them too.
    first: Style,
    /// The style of each node, by its number; of text there is none.
    of: Vec<u32>,
    parts: BTreeMap<u32, Parts>,
    fonts: Vec<FontFace>,
    sheets: Vec<PartId>,
}

/// An element as selectors ask for it.
struct Asked<'t> {
    tree: &'t Tree,
    node: NodeId,
    name: &'t str,
    place: Place,
    language: &'t Rc<str>,
}

impl Element for Asked<'_> {
    fn tag(&self) -> &str {
        self.name
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.tree.attribute(self.node, name)
    }

    fn place(&self) -> Place {
        self.place
    }

    fn is_empty(&self) -> bool {
        self.tree.children(self.node).next().is_none()
    }

    fn language(&self) -> &str {
        self.language
    }
}

/// An element that is open.
struct Open<'t> {
    node: NodeId,
    style: u32,
    cells: Cells,
    /// In small letters.
    language: Rc<str>,
    /// How many elements are in it, and how many were met; and of each name.
    count: u32,
    met: u32,
    names: BTreeMap<&'t str, (u32, u32)>,
}

impl<'t> Open<'t> {
    fn new(tree: &'t Tree, node: NodeId, style: u32, cells: Cells, language: Rc<str>) -> Self {
        let mut open =
            Self { node, style, cells, language, count: 0, met: 0, names: BTreeMap::new() };
        for child in tree.children(node) {
            if let Some(Node::Element(_, name)) = tree.get(child) {
                open.count = open.count.saturating_add(1);
                let named = &mut open.names.entry(name).or_default().0;
                *named = named.saturating_add(1);
            }
        }
        open
    }

    /// The place of the next child, of this name.
    fn next(&mut self, name: &'t str) -> Place {
        self.met = self.met.saturating_add(1);
        let (of_name, at_of_name) = self.names.entry(name).or_default();
        *at_of_name = at_of_name.saturating_add(1);
        Place { at: self.met, of: self.count, at_of_name: *at_of_name, of_name: *of_name }
    }
}

/// What a style depends on, if no other attribute than `style` says something: the parent's, the rules, and that.
type Alike = (u32, Vec<Found>, String);

struct Making<'r> {
    rules: &'r Rules,
    styler: Styler,
    styled: Styled,
    kept: BTreeMap<Alike, (u32, Option<Parts>)>,
    kept_parts: usize,
}

impl Styled {
    /// Styles a chapter by its sheets, behind `own`, the rules that count without any.
    ///
    /// # Errors
    /// Any [`Error`]. Then nothing of the chapter may be shown.
    pub fn new(
        (book, part): (&Book<'_>, PartId),
        tree: &Tree,
        (own, base): (&Rules, Base),
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let Sheets { rules, fonts, parts: sheets } =
            sheets(book, part, tree, (own, base.page), meter)?;
        let mut of = Vec::new();
        of.try_reserve_exact(tree.count()).map_err(|_e| Error::OutOfMemory)?;
        let styler = Styler::new(base);
        let first = styler.first().clone();
        let chapter = Self { styles: Vec::new(), first, of, parts: BTreeMap::new(), fonts, sheets };
        let mut making =
            Making { rules: &rules, styler, styled: chapter, kept: BTreeMap::new(), kept_parts: 0 };
        making.chapter(tree, meter)?;
        Ok(making.styled)
    }

    /// What an element looks like. `None` for text, which looks as what it is in.
    #[must_use]
    pub fn looks(&self, node: NodeId) -> Option<Looks<'_>> {
        let number = *self.of.get(node.index())?;
        let style = self.style(number)?;
        let parts = self.parts(node);
        let of = |number: Option<u32>| self.style(number?);
        Some(Looks {
            style,
            before: of(parts.before),
            after: of(parts.after),
            first_line: of(parts.first_line),
            first_letter: of(parts.first_letter),
        })
    }

    fn style(&self, number: u32) -> Option<&Style> {
        self.styles.get(usize::try_from(number).ok()?)
    }

    /// A style by its number; of another chapter's, that of what the root is in.
    #[must_use]
    pub fn style_of(&self, id: StyleId) -> &Style {
        self.style(id.0).unwrap_or(&self.first)
    }

    /// The style of an element, and its number.
    pub(crate) fn of(&self, node: NodeId) -> (StyleId, &Style) {
        let id = StyleId(self.of.get(node.index()).copied().unwrap_or(0));
        (id, self.style_of(id))
    }

    fn parts(&self, node: NodeId) -> Parts {
        let at = u32::try_from(node.index()).ok();
        at.and_then(|at| self.parts.get(&at)).copied().unwrap_or_default()
    }

    /// The styles of what stands before and behind all that is in an element.
    pub(crate) fn around(&self, node: NodeId) -> (Option<StyleId>, Option<StyleId>) {
        let Parts { before, after, .. } = self.parts(node);
        (before.map(StyleId), after.map(StyleId))
    }

    /// The style of an element's first line, if it has one of its own.
    pub(crate) fn first_line(&self, node: NodeId) -> Option<StyleId> {
        self.parts(node).first_line.map(StyleId)
    }

    pub(crate) fn first_letter(&self, node: NodeId) -> Option<StyleId> {
        self.parts(node).first_letter.map(StyleId)
    }

    /// The fonts that its sheets bring.
    #[must_use]
    pub fn fonts(&self) -> &[FontFace] {
        &self.fonts
    }

    /// The part where an address of a sheet with this number begins; without one it is of the chapter itself.
    #[must_use]
    pub fn sheet(&self, number: u32) -> Option<PartId> {
        self.sheets.get(usize::try_from(number).ok()?).copied()
    }

    /// All styles there are.
    pub fn styles(&self) -> impl Iterator<Item = &Style> + '_ {
        self.styles.iter()
    }

    /// How many styles there are.
    #[must_use]
    pub fn count(&self) -> usize {
        self.styles.len()
    }

    fn add(&mut self, style: Style) -> Result<u32, Error> {
        if self.styles.len() >= MAX_STYLES {
            return Err(Error::Limit("the number of different styles"));
        }
        let number = u32::try_from(self.styles.len()).map_err(|_e| Error::Limit("styles"))?;
        push(&mut self.styles, style)?;
        Ok(number)
    }
}

/// The number of no style, and of the chapter as a sheet: more than there can be.
const NONE: u32 = u32::MAX;

impl Making<'_> {
    fn chapter(&mut self, tree: &Tree, meter: &mut Meter) -> Result<(), Error> {
        let mut walk = Walk::new(self.rules)?;
        let mut open: Vec<Open<'_>> = Vec::new();
        let first = self.styler.first().clone();
        let first = self.styled.add(first)?;
        let mut sets = Vec::new();
        for node in tree.nodes() {
            while open.last().is_some_and(|open| Some(open.node) != tree.parent(node)) {
                walk.leave();
                open.pop();
            }
            let Some(Node::Element(tongue, name)) = tree.get(node) else {
                self.styled.of.push(NONE);
                continue;
            };
            meter
                .spend(ELEMENT_WORK)
                .map_err(|_e| Error::Styles(mainsheet_css::Error::WorkLimit))?;
            let root = Place { at: 1, of: 1, at_of_name: 1, of_name: 1 };
            let place = open.last_mut().map_or(root, |parent| parent.next(name));
            let (parent, mut cells, mut language) =
                open.last().map_or((first, Cells::default(), Rc::from("")), |up| {
                    (up.style, up.cells, Rc::clone(&up.language))
                });
            if let Some(own) =
                tree.attribute(node, "xml:lang").or_else(|| tree.attribute(node, "lang"))
            {
                let letters = u64::try_from(own.len()).unwrap_or(u64::MAX);
                meter
                    .spend(letters)
                    .map_err(|_e| Error::Styles(mainsheet_css::Error::WorkLimit))?;
                language = Rc::from(own.to_ascii_lowercase());
            }
            let mut found =
                walk.enter(&Asked { tree, node, name, place, language: &language }, meter)?;
            self.rules.sort(&mut found);
            // What a name means by itself it means in XHTML alone, whatever a book's rules say of it.
            let is_known = tongue != Language::Other;
            if !is_known {
                self.rules.keep_books(&mut found);
            }
            hints(tree, node, if is_known { name } else { "" }, cells, &mut sets);
            let mut said = String::new();
            if let Some(text) = tree.attribute(node, "style") {
                said.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
                said.push_str(text);
            }
            let (style, parts) = self.style((parent, found, said), &sets, meter)?;
            if open.is_empty()
                && let Some(style) = self.styled.style(style)
            {
                self.styler.set_root(style);
            }
            if let Some(parts) = parts {
                let at = u32::try_from(node.index()).map_err(|_e| Error::Limit("elements"))?;
                self.styled.parts.insert(at, parts);
            }
            self.styled.of.push(style);
            if name == "table" && is_known {
                cells = Cells::of(tree, node);
            }
            push(&mut open, Open::new(tree, node, style, cells, language))?;
        }
        Ok(())
    }

    /// The number of an element's style, and those of its parts: of one that was made before, if it says nothing itself.
    fn style(
        &mut self,
        alike: Alike,
        hints: &[Set],
        meter: &mut Meter,
    ) -> Result<(u32, Option<Parts>), Error> {
        let is_common = hints.is_empty();
        if is_common && let Some(made) = self.kept.get(&alike) {
            return Ok(*made);
        }
        let (parent, found, said) = &alike;
        let said = Sheet::attribute(said, NONE, meter)?;
        let up = self.styled.style(*parent).unwrap_or(self.styler.first());
        let style = self.styler.style(up, self.rules.sets(found, None, hints, &said), meter)?;
        let mut parts = Parts::default();
        for (pseudo, slot) in [
            (Pseudo::Before, &mut parts.before),
            (Pseudo::After, &mut parts.after),
            (Pseudo::FirstLine, &mut parts.first_line),
            (Pseudo::FirstLetter, &mut parts.first_letter),
        ] {
            if !found.iter().any(|found| found.pseudo == Some(pseudo)) {
                continue;
            }
            let of =
                self.styler.style(&style, self.rules.sets(found, Some(pseudo), &[], &[]), meter)?;
            // Before and behind there is only what is said to be.
            let is_box = matches!(pseudo, Pseudo::Before | Pseudo::After);
            if !is_box || of.content != Content::None {
                *slot = Some(self.styled.add(of)?);
            }
        }
        let parts = Some(parts).filter(|parts| *parts != Parts::default());
        let made = (self.styled.add(style)?, parts);
        if is_common {
            let parts = alike.1.len().saturating_add(alike.2.len());
            self.kept_parts = self.kept_parts.saturating_add(parts);
            if self.kept.len() >= MAX_KEPT || self.kept_parts > MAX_KEPT_PARTS {
                self.kept.clear();
                self.kept_parts = parts;
            }
            self.kept.insert(alike, made);
        }
        Ok(made)
    }
}
