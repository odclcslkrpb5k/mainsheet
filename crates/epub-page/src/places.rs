//! Places in a chapter that links and contents lead to, and the links themselves: by their elements, as the page of each is known only once
//! the chapter is laid out.

use crate::flow::{Area, Down, Flow, Fragment, Line, Mark};
use crate::walk::{Look, Place, Visit, Window, walk};
use crate::{BoxId, Boxes, Error, Inside, Item, push, spend};
use mainsheet_css::Meter;
use mainsheet_epub_syntax::{Language, Node, NodeId, Tree};
use mainsheet_raster::{Budget, Exhausted};
use std::collections::BTreeMap;

/// Units of work for an element or a piece of text, and for each byte of a name.
const NODE_WORK: u64 = 60;
const BYTE_WORK: u64 = 4;
/// The longest address that is kept: past what any program takes.
const MAX_ADDRESS: usize = 4096;
/// The longest name of a place.
const MAX_NAME: usize = 1024;

/// What of an element is the first to be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    /// From this byte of the text on.
    Text(u32),
    Box(BoxId),
}

/// An element that leads somewhere: itself, the last node in it, and where to.
#[derive(Debug)]
struct Link {
    first: NodeId,
    last: NodeId,
    address: String,
}

/// The links of a chapter, and the names of places in it.
#[derive(Debug, Default)]
pub(crate) struct Places {
    ids: BTreeMap<String, NodeId>,
    links: Vec<Link>,
    /// Where each piece of text begins, and which node it is of.
    texts: Vec<(u32, NodeId)>,
    /// What is seen of each node that is itself seen, in the order of the chapter.
    seen: Vec<(NodeId, First)>,
}

fn owned(text: &str, meter: &mut Meter) -> Result<String, Error> {
    spend(meter, u64::try_from(text.len()).unwrap_or(u64::MAX).saturating_mul(BYTE_WORK))?;
    let mut out = String::new();
    out.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
    out.push_str(text);
    Ok(out)
}

impl Places {
    pub(crate) fn find(tree: &Tree, boxes: &Boxes, meter: &mut Meter) -> Result<Self, Error> {
        let mut all = Self::default();
        // The last link may still go on. (Each node stands before what is in it.)
        let mut is_open = false;
        for node in tree.nodes() {
            spend(meter, NODE_WORK)?;
            if let Some(link) = all.links.last_mut().filter(|_| is_open) {
                is_open = tree.parent(node).is_some_and(|parent| parent >= link.first);
                if is_open {
                    link.last = node;
                }
            }
            let Some(Node::Element(language, name)) = tree.get(node) else { continue };
            let is_link = language == Language::Xhtml && name == "a";
            let named = tree.attribute(node, "id");
            let named = named.or_else(|| tree.attribute(node, "name").filter(|_| is_link));
            if let Some(id) = named.filter(|id| (1..=MAX_NAME).contains(&id.len())) {
                // (Of two with one name the first is meant.)
                all.ids.entry(owned(id, meter)?).or_insert(node);
            }
            if let Some(address) = tree.attribute(node, "href").filter(|_| is_link)
                && (1..=MAX_ADDRESS).contains(&address.len())
            {
                let address = owned(address, meter)?;
                push(&mut all.links, Link { first: node, last: node, address })?;
                is_open = true;
            }
        }
        for (id, block) in boxes.blocks() {
            spend(meter, NODE_WORK)?;
            if let Some(node) = block.node {
                push(&mut all.seen, (node, First::Box(id)))?;
            }
            let Inside::Lines(items) = &block.inside else { continue };
            for item in items {
                if let Item::Text { start, from: Some((node, _)), .. } = item {
                    spend(meter, NODE_WORK)?;
                    push(&mut all.texts, (*start, *node))?;
                    push(&mut all.seen, (*node, First::Text(*start)))?;
                }
            }
        }
        all.texts.sort_unstable();
        // (Of what has several parts the first stays the first.)
        all.seen.sort_by_key(|(node, _)| *node);
        Ok(all)
    }

    /// The link that a node is in.
    pub(crate) fn link_of(&self, node: NodeId) -> Option<usize> {
        let behind = self.links.partition_point(|link| link.first <= node);
        let at = behind.checked_sub(1)?;
        self.links.get(at).filter(|link| node <= link.last).map(|_| at)
    }

    /// The link that the letter at this byte of the text is in.
    pub(crate) fn link_at(&self, byte: u32) -> Option<usize> {
        let behind = self.texts.partition_point(|(start, _)| *start <= byte);
        self.link_of(self.texts.get(behind.checked_sub(1)?)?.1)
    }

    /// Where a link leads, as it is written.
    pub(crate) fn address(&self, link: usize) -> Option<&str> {
        self.links.get(link).map(|link| link.address.as_str())
    }
}

/// How far down everything in a chapter stands.
#[derive(Debug, Default)]
pub(crate) struct Tops {
    /// Of each line: with which byte of the text it begins, and its top.
    lines: Vec<(u32, Down)>,
    boxes: BTreeMap<BoxId, Down>,
}

/// The walk that finds it.
struct Finding {
    tops: Tops,
    budget: Budget,
}

impl Visit for Finding {
    fn spend(&mut self, units: usize) -> Result<(), Exhausted> {
        self.budget.spend_usize(units)
    }

    fn area(&mut self, area: &Area, place: Place, _window: &Window) -> Result<(), Exhausted> {
        self.tops.boxes.entry(area.of).or_insert(place.stand.down(area.top));
        Ok(())
    }

    fn line(&mut self, of: &Fragment, line: &Line, place: Place) -> Result<(), Exhausted> {
        let stretches = of.stretches.get(line.stretches.clone()).unwrap_or_default();
        if let Some(first) = stretches.iter().map(|stretch| stretch.start).min() {
            self.tops.lines.push((first, place.stand.down(line.top)));
        }
        Ok(())
    }

    fn mark(&mut self, _mark: &Mark, _place: Place) -> Result<(), Exhausted> {
        Ok(())
    }
}

impl Tops {
    /// The work it may take: what lays a chapter out has gone over the same.
    const WORK: u64 = 1 << 30;

    pub(crate) fn find(flow: &Flow) -> Self {
        let mut finding = Finding { tops: Self::default(), budget: Budget::new(Self::WORK) };
        let look = Look { scale: 1.0, left: 0.0, top: 0.0 };
        // (Of one that is too much what was found until then is kept: links into the rest lead to its last line.)
        let _ignored = walk(flow, Window::EVERYWHERE, (look, 0.0), &mut finding);
        finding.tops.lines.sort_unstable();
        finding.tops
    }

    /// How far down the line is that a byte of the text is in.
    pub(crate) fn line_with(&self, byte: u32) -> Option<Down> {
        let behind = self.lines.partition_point(|(first, _)| *first <= byte);
        self.lines.get(behind.checked_sub(1)?).map(|(_, top)| *top)
    }

    /// The first byte of all lines from here on down; or that of the last line there is.
    pub(crate) fn first_from(&self, from: Down) -> u32 {
        let below =
            self.lines.iter().filter(|(_, top)| *top >= from).map(|(first, _)| *first).min();
        below.or_else(|| self.lines.last().map(|(first, _)| *first)).unwrap_or(0)
    }

    /// How far down a place with a name is: that of the first thing seen in its element, or behind it if nothing is.
    pub(crate) fn of(&self, places: &Places, name: &str) -> Option<Down> {
        let node = *places.ids.get(name)?;
        let at = places.seen.partition_point(|(seen, _)| *seen < node);
        places.seen.get(at..)?.iter().find_map(|(_, first)| match first {
            First::Box(id) => self.boxes.get(id).copied(),
            First::Text(byte) => self.line_with(*byte),
        })
    }
}
