//! A resource dictionary (ISO 32000-2 §7.8.3), indexed once: a page or form can name thousands
//! of resources and use them thousands of times, and a lookup must not cost a scan each time.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_pdf_syntax::{Document, Object};
use mainsheet_raster::{Budget, Exhausted};

use crate::colour::Space;
use crate::features::Features;
use crate::interp::StateParams;

/// A colour space read from the resources, and what it used that is not drawn exactly.
type SpaceEntry = (Rc<Space>, Features);

/// The categories the interpreter looks things up in, by name.
#[derive(Debug, Default)]
pub(crate) struct Resources {
    xobject: BTreeMap<Vec<u8>, Object>,
    ext_g_state: BTreeMap<Vec<u8>, Object>,
    colour_space: BTreeMap<Vec<u8>, Object>,
    font: BTreeMap<Vec<u8>, Object>,
    /// Colour spaces and graphics states already read, by name: an operator that names one a
    /// million times reads it once.
    spaces: RefCell<BTreeMap<Vec<u8>, SpaceEntry>>,
    states: RefCell<BTreeMap<Vec<u8>, Rc<StateParams>>>,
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

    pub(crate) fn cached_space(&self, name: &[u8]) -> Option<(Rc<Space>, Features)> {
        self.spaces.borrow().get(name).cloned()
    }

    pub(crate) fn cache_space(&self, name: &[u8], space: Rc<Space>, features: Features) {
        self.spaces.borrow_mut().insert(name.to_vec(), (space, features));
    }

    pub(crate) fn cached_state(&self, name: &[u8]) -> Option<Rc<StateParams>> {
        self.states.borrow().get(name).cloned()
    }

    pub(crate) fn cache_state(&self, name: &[u8], params: Rc<StateParams>) {
        self.states.borrow_mut().insert(name.to_vec(), params);
    }
}
