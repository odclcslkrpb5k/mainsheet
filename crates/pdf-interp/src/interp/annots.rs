//! Annotations (ISO 32000-2 §12.5), as far as a page shows them: the appearance each one carries,
//! painted over the page. Nothing here runs an action, opens a file, or fills in a form.

use std::rc::Rc;

use mainsheet_pdf_syntax::{Dict, Document, Object, Page, Ref};
use mainsheet_raster::{Exhausted, Point, Transform};

use super::looks::{Look, look};
use super::{Form, GState, Interp, XObject, number_array};
use crate::features::Feature;
use crate::layers::Layers;
use crate::resources::Resources;

// Annotation flags (§12.5.3, table 167): not shown at all; does not turn with the page; not shown on
// a screen.
const HIDDEN: i64 = 1 << 1;
const NO_ROTATE: i64 = 1 << 4;
const NO_VIEW: i64 = 1 << 5;

/// What an annotation costs before its appearance is drawn: a dictionary read, a few entries
/// resolved and a transform worked out. Measured ("many annotations", tests/scaling.rs).
const ANNOTATION_COST: u64 = 1024;

/// Fields above a field that are asked for what it inherits: a form's tree is a few levels deep,
/// and one that goes round in a circle must end.
const MAX_FIELD_DEPTH: usize = 32;

/// The narrowest an appearance's box may be, in its own units, to be scaled to its place: a
/// narrower one is left at its size, as `PDFium` leaves it, instead of growing without bound.
const LEAST_SIDE: f64 = 0.001;

/// A rectangle's corners: least x and y, then greatest.
pub(super) type Bounds = [f64; 4];

/// The corners of `rect` in order; `None` if one is not a finite number.
fn in_order([x0, y0, x1, y1]: [f64; 4]) -> Option<Bounds> {
    let rect = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
    rect.iter().all(|v| v.is_finite()).then_some(rect)
}

/// The bounds of `rect` under `by`.
fn bounds_of([x0, y0, x1, y1]: Bounds, by: &Transform) -> Bounds {
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| by.apply(Point::new(x, y)));
    corners.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |[a, b, c, d], p| {
        [a.min(p.x), b.min(p.y), c.max(p.x), d.max(p.y)]
    })
}

/// The transform that puts `from` onto `onto` (§12.5.5, algorithm 8.1): moved, and scaled along
/// each axis.
fn fitted(from: Bounds, onto: Bounds) -> Transform {
    let ([fx0, fy0, fx1, fy1], [x0, y0, x1, y1]) = (from, onto);
    let scale = |from: f64, onto: f64| if from > LEAST_SIDE { onto / from } else { 1.0 };
    let (sx, sy) = (scale(fx1 - fx0, x1 - x0), scale(fy1 - fy0, y1 - y0));
    Transform::new(sx, 0.0, 0.0, sy, x0 - fx0 * sx, y0 - fy0 * sy)
}

/// A turn by `degrees` (a page's clockwise rotation) the other way about `(x, y)`, so that what is
/// turned stands upright on the turned page.
fn upright(degrees: u16, x: f64, y: f64) -> Transform {
    let (sin, cos) = match degrees {
        90 => (1.0, 0.0),
        180 => (0.0, -1.0),
        270 => (-1.0, 0.0),
        _ => return Transform::IDENTITY,
    };
    Transform::new(1.0, 0.0, 0.0, 1.0, -x, -y)
        .then(&Transform::new(cos, sin, -sin, cos, 0.0, 0.0))
        .then(&Transform::new(1.0, 0.0, 0.0, 1.0, x, y))
}

/// The flags of the annotation `dict` (§12.5.3).
fn flags(doc: &Document<'_>, dict: &Dict) -> i64 {
    dict.get(b"F").and_then(|f| doc.resolve(f).ok()).and_then(|f| f.as_int()).unwrap_or(0)
}

/// Whether the annotation `dict` is not to be seen on a screen.
pub(crate) fn unseen(doc: &Document<'_>, layers: &mut Layers, dict: &Dict) -> bool {
    flags(doc, dict) & (HIDDEN | NO_VIEW) != 0
        || dict.get(b"OC").is_some_and(|layer| layers.hide(doc, layer))
}

/// The rectangle of the annotation `dict`, if it has a sound one.
pub(crate) fn rectangle(doc: &Document<'_>, dict: &Dict) -> Option<Bounds> {
    let numbers = number_array(&doc.resolve(dict.get(b"Rect")?).ok()?)?;
    in_order(<[f64; 4]>::try_from(numbers).ok()?)
}

impl Interp<'_, '_, '_> {
    /// Draws the page's annotations in the order they come, form fields last (as `PDFium`), each
    /// from the page's own transform `ctm`.
    pub(super) fn annotations(
        &mut self,
        page: &Page,
        ctm: Transform,
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        let annots = page.dict.get(b"Annots").and_then(|a| self.doc.resolve(a).ok());
        let Some(Object::Array(annots)) = annots else { return Ok(()) };
        let mut fields = Vec::new();
        for annotation in &annots {
            self.budget.spend(ANNOTATION_COST)?;
            let Ok(Object::Dict(dict)) = self.doc.resolve(annotation) else { continue };
            if dict.name(b"Subtype") == Some(b"Widget") {
                if self.is_field(&dict) {
                    fields.push(dict);
                }
            } else {
                self.annotation(page, ctm, &dict, resources)?;
            }
        }
        let stale = !fields.is_empty() && self.fields_are_stale();
        for field in &fields {
            let anew = stale && self.has_words(field);
            if anew || !self.has_appearance(field)? {
                self.field(page, ctm, field, resources)?;
            } else {
                self.annotation(page, ctm, field, resources)?;
            }
        }
        Ok(())
    }

    /// A form field with a look made from what it holds.
    fn field(
        &mut self,
        page: &Page,
        ctm: Transform,
        dict: &Dict,
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        if unseen(self.doc, &mut self.layers, dict) {
            return Ok(());
        }
        match self.field_look(dict)? {
            Some(look) => self.show_look(look, page, ctm, dict, resources),
            None => Ok(()),
        }
    }

    fn annotation(
        &mut self,
        page: &Page,
        ctm: Transform,
        dict: &Dict,
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        // A popup is a note's window, opened by hand.
        if unseen(self.doc, &mut self.layers, dict) || dict.name(b"Subtype") == Some(b"Popup") {
            return Ok(());
        }
        let Some(key) = self.appearance(dict) else {
            let look = if dict.name(b"Subtype") == Some(b"FreeText") {
                self.free_text_look(dict)?
            } else {
                look(self.doc, dict)
            };
            if let Some(look) = look {
                return self.show_look(look, page, ctm, dict, resources);
            }
            // A link shows only where the pointer is. Anything else would have been given a look by an
            // editor.
            if dict.name(b"Subtype") != Some(b"Link") {
                self.features.add(Feature::Annotations);
            }
            return Ok(());
        };
        let rect = rectangle(self.doc, dict);
        let form = self.appearance_form(key)?;
        let bbox = form.as_ref().and_then(|f| f.bbox).and_then(in_order);
        let (Some(rect), Some(form), Some(bbox)) = (rect, form, bbox) else {
            self.features.add(Feature::Damaged);
            return Ok(());
        };
        let place = fitted(bounds_of(bbox, &form.matrix), rect);
        let at = place.then(&self.turned(page, dict, rect)).then(&ctm);
        if !at.is_finite() {
            return Ok(());
        }
        self.aside(GState::new(at), false, |interp| interp.show_form(key, &form, resources))
    }

    /// What keeps the annotation `dict`, in `rect`, upright on a turned page, if it asks for that.
    fn turned(&self, page: &Page, dict: &Dict, [left, _, _, top]: Bounds) -> Transform {
        if flags(self.doc, dict) & NO_ROTATE == 0 {
            return Transform::IDENTITY;
        }
        upright(page.rotate, left, top)
    }

    /// Shows an annotation without an appearance as it would look with one.
    fn show_look(
        &mut self,
        look: Look,
        page: &Page,
        ctm: Transform,
        dict: &Dict,
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        let Look { content, bounds, resources: own } = look;
        // Written and read: once for each byte.
        self.budget.spend_usize(content.len())?;
        let own = Resources::new(self.doc, Some(&own), &mut self.budget)?;
        let form = Form {
            data: content.into_bytes(),
            matrix: Transform::IDENTITY,
            bbox: Some(bounds),
            resources: Some(Rc::new(own)),
            group: None,
        };
        let at = self.turned(page, dict, bounds).then(&ctm);
        // It is no object of the document's.
        let key = Ref { num: 0, generation: u16::MAX };
        self.aside(GState::new(at), false, |interp| interp.show_form(key, &form, resources))
    }

    /// The entry `key` of the form field `dict`, its own or the nearest parent's (§12.7.4.1).
    pub(super) fn field_entry(&self, dict: &Dict, key: &[u8]) -> Option<Object> {
        let mut parent = None;
        for _ in 0..MAX_FIELD_DEPTH {
            let field = parent.as_ref().unwrap_or(dict);
            if let Some(value) = field.get(key) {
                return self.doc.resolve(value).ok();
            }
            let Ok(Object::Dict(above)) = self.doc.resolve(field.get(b"Parent")?) else {
                return None;
            };
            parent = Some(above);
        }
        None
    }

    /// Whether the widget `dict` shows a form field: one has a type and a name. Neither oracle draws
    /// a widget that has not, whatever its appearance.
    fn is_field(&self, dict: &Dict) -> bool {
        self.field_entry(dict, b"FT").is_some() && self.field_entry(dict, b"T").is_some()
    }

    /// Whether the look of the field `dict` is made of words that it holds: any text or choice, and a push
    /// button's caption. Other buttons, and one with a picture, keep what looks they have.
    fn has_words(&self, dict: &Dict) -> bool {
        match self.field_entry(dict, b"FT").as_ref().and_then(Object::as_name) {
            Some(b"Tx" | b"Ch") => true,
            Some(b"Btn") => {
                let marks = dict.get(b"MK").and_then(|m| self.doc.resolve(m).ok());
                let marks = marks.as_ref().and_then(Object::as_dict);
                marks.is_some_and(|m| m.get(b"CA").is_some() && m.get(b"I").is_none())
                    && self.is_push_button(dict)
            }
            _ => false,
        }
    }

    /// Whether the field `dict` brings a look that can be placed: one with a box.
    fn has_appearance(&mut self, dict: &Dict) -> Result<bool, Exhausted> {
        let Some(key) = self.appearance(dict) else { return Ok(false) };
        Ok(self.appearance_form(key)?.is_some_and(|form| form.bbox.is_some()))
    }

    /// Whether the document's form asks its reader to make its fields' looks anew from their values
    /// (`/NeedAppearances`, §12.7.3).
    fn fields_are_stale(&self) -> bool {
        let asked = |form: Dict| self.doc.resolve(form.get(b"NeedAppearances")?).ok();
        matches!(self.form_dict().and_then(asked), Some(Object::Bool(true)))
    }

    /// The stream that shows `dict` when nobody points at it or presses it (`/AP /N`): one stream, or
    /// one for each state, of which `/AS` names the current; without it the field's value, or `Off`.
    fn appearance(&self, dict: &Dict) -> Option<Ref> {
        let resolve = |v: &Object| self.doc.resolve(v).ok();
        let appearances = resolve(dict.get(b"AP")?)?;
        let normal = appearances.as_dict()?.get(b"N")?;
        let stream = |object: &Object| {
            let Object::Ref(key) = object else { return None };
            matches!(resolve(object), Some(Object::Stream(_))).then_some(*key)
        };
        let Object::Dict(states) = resolve(normal)? else { return stream(normal) };
        let named =
            |dict: &Dict, key: &[u8]| resolve(dict.get(key)?)?.as_name().map(<[u8]>::to_vec);
        let value = || {
            let parent = dict.get(b"Parent").and_then(resolve);
            named(dict, b"V")
                .or_else(|| named(parent.as_ref()?.as_dict()?, b"V"))
                .filter(|v| states.get(v).is_some())
        };
        let state = named(dict, b"AS").or_else(value).unwrap_or_else(|| b"Off".to_vec());
        stream(states.get(&state)?)
    }

    /// The form at `key`, read once however many annotations show it.
    fn appearance_form(&mut self, key: Ref) -> Result<Option<Rc<Form>>, Exhausted> {
        if let Some(XObject::Form(form)) = self.xobjects.get(&key) {
            return Ok(Some(Rc::clone(form)));
        }
        let Ok(Object::Stream(stream)) = self.doc.resolve(&Object::Ref(key)) else {
            return Ok(None);
        };
        let form = self.form(&stream)?;
        self.xobjects.insert(key, XObject::Form(Rc::clone(&form)));
        Ok(Some(form))
    }
}
