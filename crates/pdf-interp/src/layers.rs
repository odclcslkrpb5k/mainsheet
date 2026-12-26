//! Layers (optional content, ISO 32000-2 §8.11): which parts of a document are shown on a screen, by its
//! own default configuration and by what the reader has switched since; and the list of them to switch.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use mainsheet_pdf_syntax::{Dict, Document, Object, Ref};

use crate::strings::line;

/// Parts of the rules of membership (§8.11.2.2) that are looked at in one rendering: real ones have a
/// handful. When they are used up, what is asked about shows.
const MAX_RULES: u32 = 1 << 14;

/// Rules in rules, as deep as `PDFium` goes.
const MAX_DEPTH: u32 = 32;

/// Layers and headings that are listed, at most: drawings of whole buildings have some hundreds.
const MAX_LISTED: usize = 1 << 12;

/// Parts of the lists of layers that are looked at, to list them or to switch one.
const MAX_PARTS: usize = 1 << 14;

/// The characters of a layer's name that are kept: more than a line of any window shows.
const MAX_NAME: usize = 200;

/// The layers the reader has switched on or off: what they show then, whatever the document says.
#[derive(Debug, Clone, Default)]
pub struct Switched(BTreeMap<Ref, bool>);

/// A line of the list of layers, as the document orders them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// 0 for those of the first level.
    pub depth: u32,
    /// As the document has it, its white space made single spaces: nothing else has been cleaned.
    pub name: String,
    /// `None` for a heading.
    pub layer: Option<Layer>,
}

/// A layer that is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    key: Ref,
    pub shown: bool,
    /// The document wants it left as it is (`/Locked`).
    pub locked: bool,
}

/// What a document says of its layers.
#[derive(Debug, Default)]
pub(crate) struct Layers {
    /// The state of a layer that is in neither list.
    off: bool,
    listed_on: BTreeSet<Ref>,
    listed_off: BTreeSet<Ref>,
    /// Those whose own word on viewing counts, whatever the lists say (`/AS`, §8.11.4.4).
    asked: BTreeSet<Ref>,
    /// Whether what a layer's reference stands for is shown, once that was asked.
    known: BTreeMap<Ref, bool>,
    switched: Switched,
    rules: Cell<u32>,
}

impl Layers {
    pub(crate) fn of(doc: &Document<'_>, switched: &Switched) -> Self {
        let switched = switched.clone();
        let get = |dict: &Dict, key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
        let config = properties(doc).and_then(|p| get(&p, b"D"));
        let Some(config) = config.as_ref().and_then(Object::as_dict) else {
            return Self { switched, ..Self::default() };
        };
        let list = |layers: &mut BTreeSet<Ref>, from: &Dict, key: &[u8]| {
            for layer in get(from, key).as_ref().and_then(Object::as_array).unwrap_or_default() {
                if let Object::Ref(r) = layer {
                    layers.insert(*r);
                }
            }
        };
        let listed = |key: &[u8]| {
            let mut layers = BTreeSet::new();
            list(&mut layers, config, key);
            layers
        };
        let mut asked = BTreeSet::new();
        let view = |o: &Object| o.as_name() == Some(b"View");
        for event in get(config, b"AS").as_ref().and_then(Object::as_array).unwrap_or_default() {
            let Ok(Object::Dict(event)) = doc.resolve(event) else { continue };
            let categories = get(&event, b"Category");
            let categories = categories.as_ref().and_then(Object::as_array).unwrap_or_default();
            if get(&event, b"Event").as_ref().is_some_and(view) && categories.iter().any(view) {
                list(&mut asked, &event, b"OCGs");
            }
        }
        Self {
            off: get(config, b"BaseState").as_ref().and_then(Object::as_name) == Some(b"OFF"),
            listed_on: listed(b"ON"),
            listed_off: listed(b"OFF"),
            asked,
            switched,
            ..Self::default()
        }
    }

    /// Whether `content` belongs to layers that are not shown: a layer, or a rule about several.
    pub(crate) fn hide(&mut self, doc: &Document<'_>, content: &Object) -> bool {
        let Object::Ref(key) = content else { return !self.shows(doc, content, 0) };
        if let Some(shown) = self.known.get(key) {
            return !shown;
        }
        let shown = self.shows(doc, content, 0);
        self.known.insert(*key, shown);
        !shown
    }

    /// Counts one more part of a rule that is looked at; whether that is allowed.
    fn may_look(&self) -> bool {
        self.rules.set(self.rules.get().saturating_add(1));
        self.rules.get() <= MAX_RULES
    }

    fn shows(&self, doc: &Document<'_>, content: &Object, depth: u32) -> bool {
        if depth > MAX_DEPTH || !self.may_look() {
            return true;
        }
        let Ok(Object::Dict(dict)) = doc.resolve(content) else { return true };
        if dict.name(b"Type") != Some(b"OCMD") {
            let key = if let Object::Ref(r) = content { Some(*r) } else { None };
            return self.layer_shows(doc, &dict, key);
        }
        let get = |key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
        if let Some(rule) = get(b"VE").as_ref().and_then(Object::as_array) {
            return self.holds(doc, rule, depth.saturating_add(1));
        }
        let members = get(b"OCGs");
        let one = dict.get(b"OCGs").map_or_default(std::slice::from_ref);
        let members = members.as_ref().and_then(Object::as_array).unwrap_or(one);
        let mut shown = Vec::new();
        for member in members {
            if !self.may_look() {
                return true;
            }
            // Those that are not there do not count, and if none is, nothing is hidden.
            if matches!(doc.resolve(member), Ok(Object::Dict(_))) {
                shown.push(self.shows(doc, member, depth.saturating_add(1)));
            }
        }
        shown.is_empty()
            || match dict.name(b"P") {
                Some(b"AllOn") => shown.iter().all(|s| *s),
                Some(b"AnyOff") => shown.iter().any(|s| !*s),
                Some(b"AllOff") => shown.iter().all(|s| !*s),
                _ => shown.iter().any(|s| *s),
            }
    }

    /// Whether the expression `rule` (§8.11.2.2) holds: `And`, `Or` or `Not`, and what it is about.
    fn holds(&self, doc: &Document<'_>, rule: &[Object], depth: u32) -> bool {
        let Some((operator, about)) = rule.split_first() else { return false };
        let mut items = about.iter().map(|item| {
            if depth > MAX_DEPTH || !self.may_look() {
                return true;
            }
            match doc.resolve(item) {
                Ok(Object::Array(rule)) => self.holds(doc, &rule, depth.saturating_add(1)),
                Ok(Object::Dict(_)) => self.shows(doc, item, depth),
                _ => false,
            }
        });
        match operator.as_name() {
            Some(b"And") => !about.is_empty() && items.all(|holds| holds),
            Some(b"Or") => items.any(|holds| holds),
            Some(b"Not") => items.next().is_some_and(|holds| !holds),
            _ => false,
        }
    }

    /// Whether the one layer `dict` shows, which is `key` if it is an object of its own.
    fn layer_shows(&self, doc: &Document<'_>, dict: &Dict, key: Option<Ref>) -> bool {
        let get = |dict: &Dict, key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
        if !is_for_view(doc, dict) {
            return true;
        }
        if let Some(shown) = key.and_then(|key| self.switched.0.get(&key)) {
            return *shown;
        }
        let usage = get(dict, b"Usage");
        let view = usage.as_ref().and_then(Object::as_dict).and_then(|u| get(u, b"View"));
        let state = view.as_ref().and_then(Object::as_dict).and_then(|v| get(v, b"ViewState"));
        match state.as_ref().and_then(Object::as_name) {
            // `PDFium` and `MuPDF` believe it whether the configuration asks or not.
            Some(b"OFF") => return false,
            Some(b"ON") if key.is_some_and(|key| self.asked.contains(&key)) => return true,
            _ => {}
        }
        let Some(key) = key else { return true };
        // Off wins over on, as in `PDFium`.
        !self.listed_off.contains(&key) && (!self.off || self.listed_on.contains(&key))
    }
}

/// Whether the layer `dict` is meant for viewing (`/Intent`): one that is not hides nothing.
fn is_for_view(doc: &Document<'_>, dict: &Dict) -> bool {
    let for_view = |name: Option<&[u8]>| matches!(name, Some(b"View" | b"All"));
    match dict.get(b"Intent").and_then(|v| doc.resolve(v).ok()) {
        Some(Object::Array(names)) => names.iter().any(|n| for_view(n.as_name())),
        Some(intent) => for_view(intent.as_name()),
        None => true,
    }
}

/// The document's `/OCProperties`.
fn properties(doc: &Document<'_>) -> Option<Dict> {
    match doc.resolve(doc.catalog().ok()?.get(b"OCProperties")?) {
        Ok(Object::Dict(properties)) => Some(properties),
        _ => None,
    }
}

/// The entry `key` of `dict`, if it is a list; empty if not.
fn array(doc: &Document<'_>, dict: &Dict, key: &[u8]) -> Vec<Object> {
    match dict.get(key).map(|list| doc.resolve(list)) {
        Some(Ok(Object::Array(list))) => list,
        _ => Vec::new(),
    }
}

/// The document's own configuration (`/D`), and all of its layers (`/OCGs`).
fn configured(doc: &Document<'_>) -> Option<(Dict, Vec<Object>)> {
    let properties = properties(doc)?;
    let config = match properties.get(b"D").map(|d| doc.resolve(d)) {
        Some(Ok(Object::Dict(config))) => config,
        _ => Dict::default(),
    };
    Some((config, array(doc, &properties, b"OCGs")))
}

/// The layers of `doc` a reader may see to, in the document's order (`/Order`, §8.11.4.3) and as they show now,
/// with its headings between them. All there are, if it gives no order.
#[must_use]
pub fn layers(doc: &Document<'_>, switched: &Switched) -> Vec<Listed> {
    let Some((config, all)) = configured(doc) else { return Vec::new() };
    let is_ref = |o: &Object| if let Object::Ref(r) = o { Some(*r) } else { None };
    let mut list = List {
        doc,
        layers: Layers::of(doc, switched),
        locked: array(doc, &config, b"Locked").iter().filter_map(is_ref).collect(),
        parts: 0,
        listed: Vec::new(),
    };
    list.level(&array(doc, &config, b"Order"), 0, 0);
    if list.listed.is_empty() {
        list.level(&all, 0, 0);
    }
    list.listed
}

/// The list of layers as far as it has been read.
struct List<'d, 'a> {
    doc: &'d Document<'a>,
    layers: Layers,
    locked: BTreeSet<Ref>,
    parts: usize,
    listed: Vec<Listed>,
}

impl List<'_, '_> {
    /// Lists `items`, `depth` levels down; `within` counts the lists they lie in, which need not set them in.
    fn level(&mut self, items: &[Object], depth: u32, within: u32) {
        for (place, item) in items.iter().enumerate() {
            self.parts = self.parts.saturating_add(1);
            if self.parts > MAX_PARTS || self.listed.len() >= MAX_LISTED {
                return;
            }
            match self.doc.resolve(item) {
                Ok(Object::Dict(layer)) => {
                    let Object::Ref(key) = item else { continue };
                    if layer.name(b"Type") == Some(b"OCMD") || !is_for_view(self.doc, &layer) {
                        continue;
                    }
                    let name = layer.get(b"Name").and_then(|n| self.doc.resolve(n).ok());
                    let name = name.as_ref().and_then(Object::as_string).unwrap_or_default();
                    let layer = Layer {
                        key: *key,
                        shown: !self.layers.hide(self.doc, item),
                        locked: self.locked.contains(key),
                    };
                    self.listed.push(Listed {
                        depth,
                        name: line(name, MAX_NAME),
                        layer: Some(layer),
                    });
                }
                // A list within lies under what stands before it, or under the words it begins with.
                Ok(Object::Array(inner)) if within < MAX_DEPTH => {
                    let headed = matches!(inner.first(), Some(Object::String(_)));
                    let under = if headed || place == 0 { depth } else { depth.saturating_add(1) };
                    self.level(&inner, under, within.saturating_add(1));
                }
                Ok(Object::String(words)) if place == 0 => {
                    self.listed.push(Listed { depth, name: line(&words, MAX_NAME), layer: None });
                    self.level(
                        items.get(1..).unwrap_or_default(),
                        depth.saturating_add(1),
                        within.saturating_add(1),
                    );
                    return;
                }
                _ => {}
            }
        }
    }
}

impl Switched {
    /// Has `layer` shown, or not; and if it is one of a set of which one at a time shows (`/RBGroups`), hides
    /// the others. One that is locked stays as it is.
    pub fn switch(&mut self, doc: &Document<'_>, layer: Layer, shown: bool) {
        if layer.locked {
            return;
        }
        if let Some((config, _)) = configured(doc).filter(|_| shown) {
            let sets = array(doc, &config, b"RBGroups");
            let mut left = MAX_PARTS;
            for set in sets {
                let Ok(Object::Array(set)) = doc.resolve(&set) else { continue };
                left = left.saturating_sub(set.len().saturating_add(1));
                if left == 0 {
                    break;
                }
                if set.contains(&Object::Ref(layer.key)) {
                    for other in &set {
                        if let Object::Ref(other) = other {
                            self.0.insert(*other, false);
                        }
                    }
                }
            }
        }
        self.0.insert(layer.key, shown);
    }
}
