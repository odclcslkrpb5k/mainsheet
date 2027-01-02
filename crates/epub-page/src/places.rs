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
            let address = tree.attribute(node, "href").filter(|_| is_link);
            if let Some(address) = address.map(str::trim_ascii)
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
///
/// A **spot** is a letter or a picture: how many bytes of text and how many pictures stand before it. That does not hang on how the chapter is laid
/// out, so it finds a page again when the letters have another size; and a comic has nothing but pictures.
#[derive(Debug, Default)]
pub(crate) struct Tops {
    /// Of each line and each picture: the first spot in it, and its top.
    spots: Vec<(u32, Down)>,
    boxes: BTreeMap<BoxId, Down>,
    /// The bytes of text before each picture, in the chapter's order.
    pictures: Vec<u32>,
    /// Which of them each is.
    ranks: BTreeMap<BoxId, usize>,
}

fn number(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The walk that finds it.
struct Finding<'b> {
    boxes: &'b Boxes,
    tops: Tops,
    budget: Budget,
}

impl Visit for Finding<'_> {
    fn spend(&mut self, units: usize) -> Result<(), Exhausted> {
        self.budget.spend_usize(units)
    }

    fn area(&mut self, area: &Area, place: Place, _window: &Window) -> Result<(), Exhausted> {
        let top = place.stand.down(area.top);
        self.tops.boxes.entry(area.of).or_insert(top);
        let block = self.boxes.get(area.of);
        if let Some(block) = block.filter(|block| matches!(block.inside, Inside::Picture(_))) {
            // (Of those at one place in the text the one that was met first stands first: boxes are in the chapter's order.)
            let first = self.tops.pictures.partition_point(|at| *at < block.at);
            let before = self.tops.ranks.get(&area.of).copied().unwrap_or(first);
            self.tops.spots.push((block.at.saturating_add(number(before)), top));
        }
        Ok(())
    }

    fn line(&mut self, of: &Fragment, line: &Line, place: Place) -> Result<(), Exhausted> {
        let stretches = of.stretches.get(line.stretches.clone()).unwrap_or_default();
        if let Some(first) = stretches.iter().map(|stretch| stretch.start).min() {
            let spot = self.tops.spot(first);
            self.tops.spots.push((spot, place.stand.down(line.top)));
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

    pub(crate) fn find(flow: &Flow, boxes: &Boxes) -> Self {
        let mut tops = Self::default();
        let pictures =
            boxes.blocks().filter(|(_, block)| matches!(block.inside, Inside::Picture(_)));
        let mut pictures: Vec<(u32, BoxId)> = pictures.map(|(id, block)| (block.at, id)).collect();
        pictures.sort_unstable();
        for (rank, (at, id)) in pictures.into_iter().enumerate() {
            tops.pictures.push(at);
            tops.ranks.insert(id, rank);
        }
        let mut finding = Finding { boxes, tops, budget: Budget::new(Self::WORK) };
        let look = Look { scale: 1.0, left: 0.0, top: 0.0 };
        // (Of one that is too much what was found until then is kept: links into the rest lead to its last line.)
        let _ignored = walk(flow, Window::EVERYWHERE, (look, 0.0), &mut finding);
        finding.tops.spots.sort_unstable();
        finding.tops
    }

    /// The spot of the letter at this byte of the text.
    fn spot(&self, byte: u32) -> u32 {
        byte.saturating_add(number(self.pictures.partition_point(|at| *at <= byte)))
    }

    /// How far down the line or the picture is that a spot is in.
    pub(crate) fn top_of(&self, spot: u32) -> Option<Down> {
        let behind = self.spots.partition_point(|(first, _)| *first <= spot);
        self.spots.get(behind.checked_sub(1)?).map(|(_, top)| *top)
    }

    /// The first spot from here on down: that of the highest line or picture, and not the one that the book has first, for a table's foot may stand
    /// before its rows there. Or the last spot there is.
    pub(crate) fn first_from(&self, from: Down) -> u32 {
        let below = self.spots.iter().filter(|(_, top)| *top >= from);
        let first = below.min_by_key(|(spot, top)| (*top, *spot));
        first.or(self.spots.last()).map_or(0, |(spot, _)| *spot)
    }

    /// How far down a place with a name is: that of the first thing seen in its element, or behind it if nothing is.
    pub(crate) fn of(&self, places: &Places, name: &str) -> Option<Down> {
        // As it is written, or as an address writes what is no ASCII.
        let node = places.ids.get(name).copied().or_else(|| {
            let name = String::from_utf8(crate::inline::from_percents(name)?).ok()?;
            places.ids.get(name.as_str()).copied()
        })?;
        let at = places.seen.partition_point(|(seen, _)| *seen < node);
        places.seen.get(at..)?.iter().find_map(|(_, first)| match first {
            First::Box(id) => self.boxes.get(id).copied(),
            First::Text(byte) => self.top_of(self.spot(*byte)),
        })
    }
}
