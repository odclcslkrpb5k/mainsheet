//! The table of contents: of EPUB 3, a chapter with lists (EPUB 3.3 §7), and of EPUB 2, a list of its own (NCX).

use crate::package::{MAX_PACKAGE, Said, attribute, read_list, words};
use crate::{
    Book, Contents, Error, Language, MAX_CHAPTER, Meter, Node, NodeId, PartId, Tree, add, owned,
    push,
};

/// The most headings, the most in each other, and the most letters of one, as in the outlines of the other formats. The
/// most headings seen are 1,900.
const MAX_HEADINGS: usize = 16_384;
const MAX_LEVELS: u32 = 32;
const MAX_LETTERS: usize = 200;
/// Units of work for finding the part that an address means.
const FOLLOW_WORK: u64 = 600;
/// Units of work for a node that is gone through, and for each byte of text.
const NODE_WORK: u64 = 30;
const BYTE_WORK: u64 = 4;

/// The namespace of the older contents (DAISY's, of 2005).
const NCX: &str = "http://www.daisy.org/z3986/2005/ncx/";

/// A line of the table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// How deep it stands, from 0.
    pub level: u32,
    pub text: String,
    /// The part it leads to, and the place in that. `None` if it leads nowhere, as some that only stand above others.
    pub to: Option<(PartId, String)>,
}

/// The headings found so far.
#[derive(Default)]
struct Headings {
    found: Vec<Heading>,
    /// How many lists or points are open.
    depth: u32,
    /// The last heading may still get text: nothing below it has begun.
    is_open: bool,
}

impl Headings {
    fn begin(&mut self) -> Result<(), Error> {
        if self.found.len() >= MAX_HEADINGS {
            return Err(Error::Limit("the number of headings"));
        }
        let level = self.depth.saturating_sub(1).min(MAX_LEVELS.saturating_sub(1));
        self.is_open = true;
        push(&mut self.found, Heading { level, text: String::new(), to: None })
    }

    /// Adds text to the last heading, each stretch of white space as one space.
    fn text(&mut self, text: &str, meter: &mut Meter) -> Result<(), Error> {
        meter.spend(crate::units(text.len(), BYTE_WORK))?;
        let Some(last) = self.found.last_mut().filter(|_| self.is_open) else { return Ok(()) };
        let mut left = MAX_LETTERS.saturating_sub(last.text.chars().count());
        for c in text.chars() {
            if left == 0 {
                break;
            }
            let c = if c.is_whitespace() { ' ' } else { c };
            if c != ' ' || !(last.text.is_empty() || last.text.ends_with(' ')) {
                add(&mut last.text, c)?;
                left = left.saturating_sub(1);
            }
        }
        Ok(())
    }

    /// The last heading leads to an address in `from`, if it does not lead anywhere yet.
    fn leads(
        &mut self,
        book: &Book<'_>,
        from: PartId,
        address: &str,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let last = self.found.last_mut().filter(|last| self.is_open && last.to.is_none());
        if let Some(last) = last {
            meter.spend(FOLLOW_WORK)?;
            if let Some((part, place)) = book.follow(from, address)? {
                last.to = Some((part, owned(place)?));
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Vec<Heading> {
        for heading in &mut self.found {
            heading.text.truncate(heading.text.trim_end().len());
        }
        // One without a word is nothing to choose.
        self.found.retain(|heading| !heading.text.is_empty());
        self.found
    }
}

impl Book<'_> {
    /// The table of contents, line by line; without any if the book has none.
    ///
    /// # Errors
    /// Why it cannot be read: the book can be read without.
    pub fn headings(&self, meter: &mut Meter) -> Result<Vec<Heading>, Error> {
        match self.contents() {
            Some(Contents::Nav(part)) => self.nav(part, meter),
            Some(Contents::Ncx(part)) => self.ncx(part, meter),
            None => Ok(Vec::new()),
        }
    }

    fn nav(&self, part: PartId, meter: &mut Meter) -> Result<Vec<Heading>, Error> {
        let data = self.read(part, MAX_CHAPTER, meter)?;
        let tree = Tree::read(&data, meter)?;
        let Some(nav) = find_nav(&tree, meter)? else { return Ok(Vec::new()) };
        let mut headings = Headings::default();
        // The nodes to go to, the next one last; and for each list the sign that it ends.
        let mut next: Vec<Option<NodeId>> = Vec::new();
        push(&mut next, Some(nav))?;
        while let Some(node) = next.pop() {
            meter.spend(NODE_WORK)?;
            let Some(node) = node else {
                headings.depth = headings.depth.saturating_sub(1);
                headings.is_open = false;
                continue;
            };
            match tree.get(node) {
                Some(Node::Text(text)) => {
                    headings.text(text, meter)?;
                    continue;
                }
                Some(Node::Element(Language::Xhtml, "ol" | "ul")) => {
                    headings.depth = headings.depth.saturating_add(1);
                    headings.is_open = false;
                    push(&mut next, None)?;
                }
                Some(Node::Element(Language::Xhtml, "li")) => headings.begin()?,
                Some(Node::Element(Language::Xhtml, "a")) => {
                    if let Some(address) = tree.attribute(node, "href") {
                        headings.leads(self, part, address, meter)?;
                    }
                }
                Some(Node::Element(..)) | None => {}
            }
            let from = next.len();
            for child in tree.children(node) {
                push(&mut next, Some(child))?;
            }
            next.get_mut(from..).unwrap_or_default().reverse();
        }
        Ok(headings.finish())
    }

    fn ncx(&self, part: PartId, meter: &mut Meter) -> Result<Vec<Heading>, Error> {
        let data = self.read(part, MAX_PACKAGE, meter)?;
        let mut headings = Headings::default();
        let mut is_label = false;
        read_list(&data, &[NCX], meter, |said, meter| match said {
            Said::Start(_, start, _) => match start.name().local {
                "navPoint" => {
                    headings.depth = headings.depth.saturating_add(1);
                    headings.begin()
                }
                "text" => {
                    is_label = headings.depth > 0;
                    Ok(())
                }
                "content" if headings.depth > 0 => {
                    let address = attribute(start, "src").unwrap_or_default();
                    headings.leads(self, part, address, meter)
                }
                _ => Ok(()),
            },
            Said::Text(text) if is_label => headings.text(text, meter),
            Said::Text(_) => Ok(()),
            Said::End(name) => {
                is_label = false;
                if name == "navPoint" {
                    headings.depth = headings.depth.saturating_sub(1);
                    headings.is_open = false;
                }
                Ok(())
            }
        })?;
        Ok(headings.finish())
    }
}

/// The `nav` that has the contents: the one that says so, or else the first.
fn find_nav(tree: &Tree, meter: &mut Meter) -> Result<Option<NodeId>, Error> {
    let mut first = None;
    let mut next = Vec::new();
    if let Some(root) = tree.root() {
        push(&mut next, root)?;
    }
    while let Some(node) = next.pop() {
        meter.spend(NODE_WORK)?;
        if tree.get(node) == Some(Node::Element(Language::Xhtml, "nav")) {
            let kinds = tree.attribute(node, "epub:type").unwrap_or_default();
            if words(kinds).any(|word| word == "toc") {
                return Ok(Some(node));
            }
            first = first.or(Some(node));
        }
        // (In the chapter's order: of two the first counts.)
        let before = next.len();
        for child in tree.children(node) {
            push(&mut next, child)?;
        }
        next.get_mut(before..).unwrap_or_default().reverse();
    }
    Ok(first)
}
