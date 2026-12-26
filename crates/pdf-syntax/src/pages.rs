//! The page tree (ISO 32000-2 §7.7.3): pages in order, with inherited attributes.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::Error;
use crate::document::Document;
use crate::object::{Dict, Object, Ref};

/// A rectangle in default user space, normalized so that `x0 <= x1` and `y0 <= y1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    /// US Letter, the box assumed when a page names none (as other readers do).
    pub const LETTER: Self = Self { x0: 0.0, y0: 0.0, x1: 612.0, y1: 792.0 };

    /// A rectangle from an array of four numbers, each of which may itself be a reference. The
    /// length is checked before any element is resolved.
    fn from_object(
        object: &Object,
        resolve: &mut impl FnMut(&Object) -> Option<Rc<Object>>,
    ) -> Option<Self> {
        let resolved = resolve(object)?;
        let a = resolved.as_array()?;
        if a.len() != 4 {
            return None;
        }
        let n: Vec<f64> =
            a.iter().map(|e| resolve(e).and_then(|e| e.as_number())).collect::<Option<_>>()?;
        let [x0, y0, x1, y1] = <[f64; 4]>::try_from(n).ok()?;
        let r = Self { x0: x0.min(x1), y0: y0.min(y1), x1: x0.max(x1), y1: y0.max(y1) };
        // A box without an inside says nothing.
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }

    /// The overlap of two rectangles; `None` if they do not overlap.
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let r = Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }

    #[must_use]
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    #[must_use]
    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }
}

/// One page, with its inherited attributes resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The page object, if it was reached by reference (it nearly always is).
    pub reference: Option<Ref>,
    /// The page dictionary, as written (inherited attributes are in the fields below).
    pub dict: Dict,
    /// The resources, the page's own or inherited from the tree; shared, not copied, between
    /// the pages that inherit them.
    pub resources: Option<Rc<Object>>,
    pub media_box: Rect,
    /// The crop box, clipped to the media box (the media box if none or no overlap).
    pub crop_box: Rect,
    /// Clockwise rotation in degrees: 0, 90, 180 or 270.
    pub rotate: u16,
    /// The size of a default user-space unit in 1/72 inch (`/UserUnit`, 1 unless given).
    pub user_unit: f64,
}

#[derive(Clone, Default)]
struct Inherited {
    media_box: Option<Rect>,
    crop_box: Option<Rect>,
    rotate: Option<i64>,
    resources: Option<Rc<Object>>,
}

impl Document<'_> {
    /// Every page, in document order.
    ///
    /// # Errors
    /// [`Error::NoPages`] if the catalog has no page tree; [`Error::TooLarge`] past the page
    /// limit. Damaged branches of the tree (cycles, kids that are not pages) are skipped. Where the tree leads
    /// to no page, the file is searched for them.
    pub fn pages(&self) -> Result<Vec<Page>, Error> {
        let reached = self.reached_pages();
        if matches!(&reached, Ok(pages) if !pages.is_empty())
            || matches!(reached, Err(Error::TooLarge))
        {
            return reached;
        }
        if self.search_again() {
            match self.reached_pages() {
                Ok(pages) if pages.is_empty() => {}
                Err(Error::NoPages | Error::NoCatalog) => {}
                again => return again,
            }
        }
        let found = self.lost_pages()?;
        if found.is_empty() { reached } else { Ok(found) }
    }

    /// The pages that a search of the file met, which no tree leads to.
    fn lost_pages(&self) -> Result<Vec<Page>, Error> {
        let mut walk = Walk { pages: Vec::new(), seen: BTreeSet::new(), memo: BTreeMap::new() };
        for page in self.scanned_pages() {
            self.walk(&Object::Ref(page), &Inherited::default(), 0, &mut walk)?;
        }
        Ok(walk.pages)
    }

    /// The pages that the catalog's tree leads to.
    fn reached_pages(&self) -> Result<Vec<Page>, Error> {
        let catalog = self.catalog()?;
        let root = catalog.get(b"Pages").cloned().ok_or(Error::NoPages)?;
        // A walk that saw the table rebuilt mixed two views of the document: walk once more,
        // wholly under the rebuilt table (it is rebuilt at most once).
        for _ in 0..2 {
            let epoch = self.epoch();
            let mut walk = Walk { pages: Vec::new(), seen: BTreeSet::new(), memo: BTreeMap::new() };
            self.walk(&root, &Inherited::default(), 0, &mut walk)?;
            if self.epoch() == epoch {
                return Ok(walk.pages);
            }
        }
        Err(Error::BadXref)
    }

    fn walk(
        &self,
        node: &Object,
        inherited: &Inherited,
        depth: usize,
        walk: &mut Walk,
    ) -> Result<(), Error> {
        if depth > self.limits().max_depth {
            return Ok(());
        }
        // Every node visited is paid for, reached by reference or written directly: a tree of
        // direct dictionaries that share one /Kids array cannot be walked exponentially.
        if !self.meter().work(64) {
            return Err(Error::TooLarge);
        }
        let reference = if let Object::Ref(r) = node {
            if !walk.seen.insert(r.num) {
                return Ok(()); // a cycle, or a page listed twice: once is enough
            }
            Some(*r)
        } else {
            None
        };
        let Ok(Object::Dict(dict)) = self.resolve(node) else { return Ok(()) };
        let mut here = inherited.clone();
        // Attribute values reached by reference are read once per walk: a thousand pages that
        // share one `/MediaBox 5 0 R` parse object 5 once.
        let mut resolve = |o: &Object| walk.resolve(self, o);
        if let Some(b) = dict.get(b"MediaBox").and_then(|o| Rect::from_object(o, &mut resolve)) {
            here.media_box = Some(b);
        }
        if let Some(b) = dict.get(b"CropBox").and_then(|o| Rect::from_object(o, &mut resolve)) {
            here.crop_box = Some(b);
        }
        if let Some(r) = dict.get(b"Rotate").and_then(&mut resolve).and_then(|o| o.as_int()) {
            here.rotate = Some(r);
        }
        if let Some(res) = dict.get(b"Resources") {
            here.resources = Some(Rc::new(res.clone()));
        }
        // /Kids is read only for a tree node (a leaf's is ignored), through the walk's memo.
        let kind = dict.name(b"Type");
        let is_tree = kind == Some(b"Pages") || (kind.is_none() && dict.get(b"Kids").is_some());
        if is_tree {
            let Some(kids) = dict.get(b"Kids").and_then(|k| walk.resolve(self, k)) else {
                return Ok(());
            };
            let Object::Array(kids) = kids.as_ref() else { return Ok(()) };
            for kid in kids {
                self.walk(kid, &here, depth.saturating_add(1), walk)?;
            }
            return Ok(());
        }
        if walk.pages.len() >= self.limits().max_pages {
            return Err(Error::TooLarge);
        }
        let media_box = here.media_box.unwrap_or(Rect::LETTER);
        let crop_box = here.crop_box.and_then(|c| c.intersect(&media_box)).unwrap_or(media_box);
        let rotate = here.rotate.unwrap_or(0).rem_euclid(360);
        // Only multiples of 90 are meaningful; others are rounded down, as other readers do.
        let rotate = u16::try_from(rotate.saturating_sub(rotate.rem_euclid(90))).unwrap_or(0);
        // Not inheritable (§14.11.2); a non-positive or absurd value is ignored.
        let user_unit = dict
            .get(b"UserUnit")
            .and_then(|o| walk.resolve(self, o))
            .and_then(|o| o.as_number())
            .filter(|u| *u > 0.0 && *u <= 75_000.0)
            .unwrap_or(1.0);
        let resources = here.resources;
        walk.pages.push(Page {
            reference,
            dict,
            resources,
            media_box,
            crop_box,
            rotate,
            user_unit,
        });
        Ok(())
    }
}

/// The state of one walk of the page tree.
struct Walk {
    pages: Vec<Page>,
    /// Tree nodes visited, so a cycle or a repeated kid is walked once.
    seen: BTreeSet<u32>,
    /// Attribute objects already resolved, by object number, shared rather than copied: a
    /// thousand pages naming one large object cost one parse and no copies.
    memo: BTreeMap<u32, Option<Rc<Object>>>,
}

impl Walk {
    fn resolve(&mut self, document: &Document<'_>, object: &Object) -> Option<Rc<Object>> {
        let Object::Ref(r) = object else { return Some(Rc::new(object.clone())) };
        if let Some(known) = self.memo.get(&r.num) {
            return known.clone();
        }
        let value = document.resolve(object).ok().map(Rc::new);
        self.memo.insert(r.num, value.clone());
        value
    }
}
