//! A resource dictionary (ISO 32000-2 §7.8.3), indexed once: a page or form can name thousands
//! of resources and use them thousands of times, and a lookup must not cost a scan each time.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_pdf_syntax::{Document, Object};
use mainsheet_raster::{Budget, Exhausted};

use crate::colour::Space;
use crate::features::Features;
use crate::interp::{PatternKind, StateParams};
use crate::shading::Shading;

/// A colour space read from the resources, and what it used that is not drawn exactly.
type SpaceEntry = (Rc<Space>, Features);

/// A shading read from the resources, `None` if it cannot be drawn.
pub(crate) type ShadingEntry = (Option<Rc<Shading>>, Features);

/// What was read under one name, in each category that is worth keeping.
#[derive(Debug, Default, Clone)]
struct Cached {
    space: Option<SpaceEntry>,
    state: Option<Rc<StateParams>>,
    shading: Option<ShadingEntry>,
    pattern: Option<PatternEntry>,
}

/// A pattern read from the resources, `None` if it cannot be drawn.
pub(crate) type PatternEntry = (Option<PatternKind>, Features);

/// The categories the interpreter looks things up in, by name.
#[derive(Debug, Default)]
pub(crate) struct Resources {
    xobject: BTreeMap<Vec<u8>, Object>,
    ext_g_state: BTreeMap<Vec<u8>, Object>,
    colour_space: BTreeMap<Vec<u8>, Object>,
    font: BTreeMap<Vec<u8>, Object>,
    shading: BTreeMap<Vec<u8>, Object>,
    pattern: BTreeMap<Vec<u8>, Object>,
    properties: BTreeMap<Vec<u8>, Object>,
    /// What was already read, by name: an operator that names something a million times reads
    /// it once. One map for every category, borrowed fallibly (a miss reads again): each map
    /// type and each plain borrow would add its own ways to panic.
    cache: RefCell<BTreeMap<Vec<u8>, Cached>>,
}

impl Resources {
    /// The index of `object`, a resource dictionary or a reference to one. Each entry costs a
    /// unit of `budget`.
    pub(crate) fn new(
        doc: &Document<'_>,
        object: Option<&Object>,
        budget: &mut Budget,
    ) -> Result<Self, Exhausted> {
        let mut out = Self::default();
        let Some(object) = object else { return Ok(out) };
        let Ok(Object::Dict(dict)) = doc.resolve(object) else { return Ok(out) };
        for (key, target) in [
            (&b"XObject"[..], &mut out.xobject),
            (b"ExtGState", &mut out.ext_g_state),
            (b"ColorSpace", &mut out.colour_space),
            (b"Font", &mut out.font),
            (b"Shading", &mut out.shading),
            (b"Pattern", &mut out.pattern),
            (b"Properties", &mut out.properties),
        ] {
            let Some(category) = dict.get(key) else { continue };
            let Ok(Object::Dict(entries)) = doc.resolve(category) else { continue };
            budget.spend_usize(entries.len())?;
            // Later entries win, as in a dictionary lookup.
            for (name, value) in entries.0 {
                target.insert(name.0, value);
            }
        }
        Ok(out)
    }

    pub(crate) fn xobject(&self, name: &[u8]) -> Option<&Object> {
        self.xobject.get(name)
    }

    pub(crate) fn ext_g_state(&self, name: &[u8]) -> Option<&Object> {
        self.ext_g_state.get(name)
    }

    pub(crate) fn font(&self, name: &[u8]) -> Option<&Object> {
        self.font.get(name)
    }

    pub(crate) fn colour_space(&self, name: &[u8]) -> Option<&Object> {
        self.colour_space.get(name)
    }

    pub(crate) fn shading(&self, name: &[u8]) -> Option<&Object> {
        self.shading.get(name)
    }

    pub(crate) fn pattern(&self, name: &[u8]) -> Option<&Object> {
        self.pattern.get(name)
    }

    /// What a marked content's name stands for.
    pub(crate) fn property(&self, name: &[u8]) -> Option<&Object> {
        self.properties.get(name)
    }

    fn cached(&self, name: &[u8]) -> Option<Cached> {
        self.cache.try_borrow().ok()?.get(name).cloned()
    }

    /// Keeps what `read` holds under `name`, beside what is kept there already.
    fn keep(&self, name: &[u8], read: Cached) {
        let Ok(mut cache) = self.cache.try_borrow_mut() else { return };
        let mut entry = cache.get(name).cloned().unwrap_or_default();
        entry.space = read.space.or(entry.space);
        entry.state = read.state.or(entry.state);
        entry.shading = read.shading.or(entry.shading);
        entry.pattern = read.pattern.or(entry.pattern);
        cache.insert(name.to_vec(), entry);
    }

    pub(crate) fn cached_shading(&self, name: &[u8]) -> Option<ShadingEntry> {
        self.cached(name)?.shading
    }

    pub(crate) fn cache_shading(&self, name: &[u8], entry: ShadingEntry) {
        self.keep(name, Cached { shading: Some(entry), ..Cached::default() });
    }

    pub(crate) fn cached_pattern(&self, name: &[u8]) -> Option<PatternEntry> {
        self.cached(name)?.pattern
    }

    pub(crate) fn cache_pattern(&self, name: &[u8], entry: PatternEntry) {
        self.keep(name, Cached { pattern: Some(entry), ..Cached::default() });
    }

    pub(crate) fn cached_space(&self, name: &[u8]) -> Option<SpaceEntry> {
        self.cached(name)?.space
    }

    pub(crate) fn cache_space(&self, name: &[u8], space: Rc<Space>, features: Features) {
        self.keep(name, Cached { space: Some((space, features)), ..Cached::default() });
    }

    pub(crate) fn cached_state(&self, name: &[u8]) -> Option<Rc<StateParams>> {
        self.cached(name)?.state
    }

    pub(crate) fn cache_state(&self, name: &[u8], params: Rc<StateParams>) {
        self.keep(name, Cached { state: Some(params), ..Cached::default() });
    }
}
