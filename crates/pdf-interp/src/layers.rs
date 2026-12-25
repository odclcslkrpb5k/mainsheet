//! Layers (optional content, ISO 32000-2 §8.11): which parts of a document are shown on a screen, by its
//! own default configuration. Nobody can switch one on or off here.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use mainsheet_pdf_syntax::{Dict, Document, Object, Ref};

/// Parts of the rules of membership (§8.11.2.2) that are looked at in one rendering: real ones have a
/// handful. When they are used up, what is asked about shows.
const MAX_RULES: u32 = 1 << 14;

/// Rules in rules, as deep as `PDFium` goes.
const MAX_DEPTH: u32 = 32;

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
    rules: Cell<u32>,
}

impl Layers {
    pub(crate) fn of(doc: &Document<'_>) -> Self {
        let get = |dict: &Dict, key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
        let properties = doc.catalog().ok().and_then(|c| get(&c, b"OCProperties"));
        let default = properties.as_ref().and_then(Object::as_dict).and_then(|p| get(p, b"D"));
        let Some(config) = default.as_ref().and_then(Object::as_dict) else {
            return Self::default();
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
        // One that is not meant for viewing hides nothing.
        let for_view = |name: Option<&[u8]>| matches!(name, Some(b"View" | b"All"));
        let meant = match get(dict, b"Intent") {
            Some(Object::Array(names)) => names.iter().any(|n| for_view(n.as_name())),
            Some(intent) => for_view(intent.as_name()),
            None => true,
        };
        if !meant {
            return true;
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
