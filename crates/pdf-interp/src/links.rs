//! Links (ISO 32000-2 §12.5.6.5): which one lies at a point of a page, and where it leads (§12.3.2,
//! §12.6.4). Nothing here follows one. Only what leads to a page of this document or to an address
//! is told apart; every other action is [`Target::Elsewhere`].

use std::collections::BTreeMap;

use mainsheet_pdf_syntax::{Dict, Document, Object, Page, Ref};
use mainsheet_raster::{Point, Transform};

use crate::interp::{annots, device, page_extent};
use crate::layers::{Layers, Switched};

/// Links of a page that are looked at: far more than fit on one, and a bound on what is kept.
const MAX_LINKS: usize = 1 << 16;

/// Nodes of the tree of named destinations looked at for one name. A sound tree takes a handful; one
/// whose nodes share their children must end.
const MAX_NODES: usize = 1 << 14;

/// Levels of that tree, which are three or four in the largest books.
const MAX_TREE_DEPTH: usize = 32;

/// The resolution at which a pixel is a point.
const POINTS: f64 = 72.0;

/// Where a link leads.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// To a page of this document, by its place in it, and how far down that page as shown, in points.
    Page { page: usize, top: f64 },
    /// To an address, as the document writes it: nothing has been checked.
    Address(Vec<u8>),
    /// To something else: another file, a program, a script, a page that is not there.
    Elsewhere,
}

/// The links of one page, in the order they are painted.
#[derive(Debug, Default)]
pub struct Links {
    /// Each one's corners, least first, in the page's own units, and its dictionary.
    links: Vec<([f64; 4], Dict)>,
    /// From points as shown to the page's own units.
    to_page: Option<Transform>,
}

impl Links {
    /// The links of `page` that can be seen on a screen.
    #[must_use]
    pub fn of(doc: &Document<'_>, page: &Page) -> Self {
        Self::switched(doc, page, &Switched::default())
    }

    /// The same, with the layers that were `switched` as they are now.
    #[must_use]
    pub fn switched(doc: &Document<'_>, page: &Page, switched: &Switched) -> Self {
        let annotations = page.dict.get(b"Annots").and_then(|a| doc.resolve(a).ok());
        let Some(Object::Array(annotations)) = annotations else { return Self::default() };
        let mut layers = Layers::of(doc, switched);
        let links = annotations
            .iter()
            .filter_map(|annotation| {
                let Ok(Object::Dict(dict)) = doc.resolve(annotation) else { return None };
                if dict.name(b"Subtype") != Some(b"Link") || annots::unseen(doc, &mut layers, &dict)
                {
                    return None;
                }
                Some((annots::rectangle(doc, &dict)?, dict))
            })
            .take(MAX_LINKS)
            .collect();
        let to_page = device(page, POINTS).and_then(|(shown, _, _)| shown.invert());
        Self { links, to_page }
    }

    /// The topmost link at `(x, y)`, in points from the top left of the page as shown.
    #[must_use]
    pub fn at(&self, x: f64, y: f64) -> Option<usize> {
        let p = self.to_page.as_ref()?.apply(Point::new(x, y));
        self.links.iter().rposition(|([x0, y0, x1, y1], _)| {
            (*x0..=*x1).contains(&p.x) && (*y0..=*y1).contains(&p.y)
        })
    }

    /// Where link `index` leads, in a document of these `pages`; `None` if there is no such link.
    #[must_use]
    pub fn target(&self, doc: &Document<'_>, pages: &[Page], index: usize) -> Option<Target> {
        let (_, link) = self.links.get(index)?;
        Some(Places::new(doc, pages).target(link).unwrap_or(Target::Elsewhere))
    }
}

/// The places of a document that links and the outline lead to.
pub(crate) struct Places<'d, 'a> {
    doc: &'d Document<'a>,
    pages: &'d [Page],
    numbers: BTreeMap<Ref, usize>,
}

impl<'d, 'a> Places<'d, 'a> {
    pub(crate) fn new(doc: &'d Document<'a>, pages: &'d [Page]) -> Self {
        let mut numbers = BTreeMap::new();
        for (index, page) in pages.iter().enumerate() {
            if let Some(reference) = page.reference {
                numbers.insert(reference, index);
            }
        }
        Self { doc, pages, numbers }
    }

    /// Where `dict`, a link or an entry of the outline, leads: its `/Dest`, else its action. `None` if
    /// it has neither.
    pub(crate) fn target(&self, dict: &Dict) -> Option<Target> {
        let place = |dest: Option<&Object>| {
            dest.and_then(|d| self.destination(d)).unwrap_or(Target::Elsewhere)
        };
        if let Some(dest) = dict.get(b"Dest") {
            return Some(place(Some(dest)));
        }
        let action = dict_at(self.doc, dict, b"A")?;
        Some(match action.name(b"S") {
            Some(b"GoTo") => place(action.get(b"D")),
            Some(b"URI") => address(self.doc, &action).map_or(Target::Elsewhere, Target::Address),
            _ => Target::Elsewhere,
        })
    }

    /// The place `dest` names: written out, or by a name (§12.3.2.4).
    fn destination(&self, dest: &Object) -> Option<Target> {
        let Self { doc, pages, numbers } = self;
        let given = doc.resolve(dest).ok()?;
        let written = match given.as_name().or_else(|| given.as_string()) {
            Some(name) => named(doc, name)?,
            None => given,
        };
        let place = written.as_array()?;
        let (page, shown_as) = (place.first()?, place.get(1).and_then(|o| doc.resolve(o).ok()));
        let index = if let Object::Ref(r) = page {
            *numbers.get(r)?
        } else {
            // By number, which is meant for other documents, but found.
            usize::try_from(page.as_int()?).ok()?
        };
        let page = pages.get(index)?;
        let number = |at: usize| place.get(at).and_then(|o| doc.resolve(o).ok())?.as_number();
        // Where the top of the window goes, of §12.3.2.2's table 149; none for those that show all of it.
        let (left, top) = match shown_as.as_ref().and_then(Object::as_name) {
            Some(b"XYZ") => (number(2), number(3)),
            Some(b"FitH" | b"FitBH") => (None, number(2)),
            Some(b"FitR") => (number(2), number(5)),
            _ => (None, None),
        };
        let top = top.and_then(|top| {
            let (shown, _, _) = device(page, POINTS)?;
            let (_, height) = page_extent(page)?;
            let y = shown.apply(Point::new(left.unwrap_or(page.crop_box.x0), top)).y;
            y.is_finite().then(|| y.clamp(0.0, height))
        });
        Some(Target::Page { page: index, top: top.unwrap_or(0.0) })
    }
}

fn dict_at(doc: &Document<'_>, holder: &Dict, key: &[u8]) -> Option<Dict> {
    if let Object::Dict(d) = doc.resolve(holder.get(key)?).ok()? { Some(d) } else { None }
}

fn array_at(doc: &Document<'_>, holder: &Dict, key: &[u8]) -> Option<Vec<Object>> {
    if let Object::Array(a) = doc.resolve(holder.get(key)?).ok()? { Some(a) } else { None }
}

fn string(doc: &Document<'_>, object: &Object) -> Option<Vec<u8>> {
    if let Object::String(s) = doc.resolve(object).ok()? { Some(s) } else { None }
}

/// The address of a URI action, joined to the document's base (§12.6.4.8) if it names no scheme.
fn address(doc: &Document<'_>, action: &Dict) -> Option<Vec<u8>> {
    let own = string(doc, action.get(b"URI")?)?;
    if own.contains(&b':') {
        return Some(own);
    }
    let uri = doc.catalog().ok().and_then(|catalog| dict_at(doc, &catalog, b"URI"));
    let base = uri.and_then(|uri| string(doc, uri.get(b"Base")?));
    let mut whole = base.unwrap_or_default();
    whole.extend_from_slice(&own);
    Some(whole)
}

/// The destination called `name`: from the tree of names, or the older dictionary.
fn named(doc: &Document<'_>, name: &[u8]) -> Option<Object> {
    let catalog = doc.catalog().ok()?;
    let in_tree = dict_at(doc, &catalog, b"Names")
        .and_then(|names| dict_at(doc, &names, b"Dests"))
        .and_then(|root| in_tree(doc, root, name));
    let found = in_tree.or_else(|| dict_at(doc, &catalog, b"Dests")?.get(name).cloned())?;
    let found = doc.resolve(&found).ok()?;
    match found.as_dict() {
        Some(holder) => doc.resolve(holder.get(b"D")?).ok(),
        None => Some(found),
    }
}

/// What the name tree (§7.9.6) under `root` has for `name`.
fn in_tree(doc: &Document<'_>, root: Dict, name: &[u8]) -> Option<Object> {
    let text = |o: &Object| string(doc, o);
    let mut open = vec![(Object::Dict(root), 0usize)];
    for _ in 0..MAX_NODES {
        let (node, depth) = open.pop()?;
        let Ok(Object::Dict(node)) = doc.resolve(&node) else { continue };
        let limits = array_at(doc, &node, b"Limits").unwrap_or_default();
        let (least, greatest) = (limits.first().and_then(text), limits.get(1).and_then(text));
        if least.is_some_and(|l| name < l.as_slice())
            || greatest.is_some_and(|g| name > g.as_slice())
        {
            continue;
        }
        let names = array_at(doc, &node, b"Names").unwrap_or_default();
        let entry = names
            .as_chunks::<2>()
            .0
            .iter()
            .find(|[key, _]| text(key).is_some_and(|key| key == name));
        if let Some([_, value]) = entry {
            return Some(value.clone());
        }
        if depth < MAX_TREE_DEPTH {
            let kids = array_at(doc, &node, b"Kids").unwrap_or_default();
            let spare = MAX_NODES.saturating_sub(open.len());
            // The first is looked at first.
            let kids = kids.get(..spare).unwrap_or(&kids);
            open.extend(kids.iter().rev().map(|kid| (kid.clone(), depth.saturating_add(1))));
        }
    }
    None
}
