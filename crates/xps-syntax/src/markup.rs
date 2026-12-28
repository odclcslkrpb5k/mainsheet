//! Markup as a tree: read once, checked against the schema, with markup compatibility (ECMA-376 part 3) already
//! applied and every resource found.

use crate::package::PartId;
use crate::schema::{self, Attribute, Content, Element, Type};
use crate::values;
use crate::{Dialect, Error, Meter, push, units};
use paranoid_xml::{Kind as Event, Limits, Namespace, Options, Reader, Start};
use std::cmp::Ordering;
use std::num::NonZeroU32;

/// The most elements of a page, its dictionaries' included. The most seen in an ordinary file is 17,432.
const MAX_ELEMENTS: usize = 1_000_000;
/// The most elements in each other. The most seen is 20.
const MAX_DEPTH: usize = 256;
/// The most resources of a page. The most seen is 58.
const MAX_RESOURCES: usize = 10_000;
/// The most attributes of an element: none of the schema's has more than 23, and namespaces are counted too.
const MAX_ATTRIBUTES: usize = 128;
/// The most bytes of markup of a page, its dictionaries' included. The most seen is 3 MB.
pub(crate) const MAX_MARKUP: usize = 32 << 20;
/// Units of work for each byte of markup, besides the XML reader's own: made into text, copied, and its value read
/// and checked.
const BYTE_WORK: u64 = 12;
/// Units of work for an element, and for looking in one dictionary for a name.
const ELEMENT_WORK: u64 = 100;
const LOOK_WORK: u64 = 30;

/// The most bytes of the name of a namespace that may be ignored: each is compared with every one that is asked about. The
/// longest known have some 70.
const MAX_NAMESPACE: usize = 256;
/// The most elements whose content is kept where they are ignored.
const MAX_SEEN_THROUGH: usize = 64;
/// Units of work for finding what a prefix stands for among 256.
const PREFIX_WORK: u64 = 400;

/// The namespace of markup compatibility.
const COMPATIBILITY: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// What a resource key's namespace has behind the dialect's.
const KEYS: &str = "/resourcedictionary-key";

fn refused<T>(rule: &'static str) -> Result<T, Error> {
    Err(Error::Refused(rule))
}

/// An element of a [`Tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeId(NonZeroU32);

/// A piece of the tree's text.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: u32,
    len: u32,
}

#[derive(Debug)]
struct Node {
    element: Element,
    /// The part it is written in.
    part: PartId,
    /// Its attributes, in the tree's list.
    attributes: Span,
    first: Option<NodeId>,
    next: Option<NodeId>,
}

#[derive(Debug)]
struct Said {
    attribute: Attribute,
    value: Span,
    /// The resource it names.
    resource: Option<NodeId>,
}

/// The elements of a part, and of the dictionaries it uses.
#[derive(Debug, Default)]
pub struct Tree {
    nodes: Vec<Node>,
    attributes: Vec<Said>,
    text: String,
}

/// What a property of an element is given as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'t> {
    /// As text, which is known to be what the attribute takes.
    Text(&'t str),
    /// As an element: written in its place, or a resource.
    Node(NodeId),
}

fn index(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

impl NodeId {
    /// The node with this place in the tree's list. (Counted from 1, so that no node takes no more room than one.)
    fn of(at: usize) -> Result<Self, Error> {
        number(at.saturating_add(1))
            .map(|at| Self(NonZeroU32::MIN.saturating_add(at.saturating_sub(1))))
    }

    fn index(self) -> usize {
        index(self.0.get()).saturating_sub(1)
    }
}

fn number(at: usize) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_e| Error::Limit("the size of a page"))
}

impl Tree {
    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    fn text(&self, span: Span) -> &str {
        let start = index(span.start);
        self.text.get(start..start.saturating_add(index(span.len))).unwrap_or_default()
    }

    fn said(&self, id: NodeId) -> &[Said] {
        let Some(node) = self.node(id) else { return &[] };
        let start = index(node.attributes.start);
        let end = start.saturating_add(index(node.attributes.len));
        self.attributes.get(start..end).unwrap_or_default()
    }

    /// What the element is; `None` for one of another tree.
    #[must_use]
    pub fn element(&self, id: NodeId) -> Option<Element> {
        self.node(id).map(|node| node.element)
    }

    /// The part the element is written in: what its references start from.
    #[must_use]
    pub fn part(&self, id: NodeId) -> Option<PartId> {
        self.node(id).map(|node| node.part)
    }

    /// How many bytes of text its attributes have, and some for each. They are read again whenever somebody looks at the
    /// element, and a resource is looked at as often as it is named: this is what to charge for it.
    #[must_use]
    pub fn weight(&self, id: NodeId) -> usize {
        /// What an attribute counts besides its text.
        const EACH: usize = 8;
        let own = self.said(id).iter().map(|said| index(said.value.len).saturating_add(EACH));
        own.fold(EACH, usize::saturating_add)
    }

    /// The elements in this one, in their order, `Owner.Property` ones too.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = (NodeId, Element)> + '_ {
        let mut next = self.node(id).and_then(|node| node.first);
        std::iter::from_fn(move || {
            let id = next?;
            let node = self.node(id)?;
            next = node.next;
            Some((id, node.element))
        })
    }

    /// What is said of a property: by an attribute, by the resource it names, or by an element of its own.
    #[must_use]
    pub fn value(&self, id: NodeId, attribute: Attribute) -> Option<Value<'_>> {
        if let Some(said) = self.said(id).iter().find(|said| said.attribute == attribute) {
            return Some(
                said.resource.map_or_else(|| Value::Text(self.text(said.value)), Value::Node),
            );
        }
        let holder = schema::holder(self.element(id)?, attribute)?;
        let (own, _) = self.children(id).find(|&(_, element)| element == holder)?;
        self.children(own).next().map(|(id, _)| Value::Node(id))
    }

    /// The text of an attribute, if it is said by text.
    #[must_use]
    pub fn attribute(&self, id: NodeId, attribute: Attribute) -> Option<&str> {
        match self.value(id, attribute)? {
            Value::Text(text) => Some(text),
            Value::Node(_) => None,
        }
    }

    fn add_text(&mut self, text: &str) -> Result<Span, Error> {
        let span = Span { start: number(self.text.len())?, len: number(text.len())? };
        self.text.try_reserve(text.len()).map_err(|_e| Error::OutOfMemory)?;
        self.text.push_str(text);
        Ok(span)
    }
}

/// An element that is open and is kept.
struct Open {
    id: NodeId,
    element: Element,
    content: Content,
    /// How many of its properties' places are passed.
    passed: usize,
    /// Which of its needed properties are still missing.
    needs: usize,
    /// How many others it has.
    count: u32,
    last: Option<NodeId>,
    /// Its name as a resource.
    key: Option<Span>,
    /// How many dictionaries were in sight outside it.
    scopes: usize,
}

/// What an open element of the XML is to the tree.
enum Frame {
    /// Kept: the last of the open ones.
    Kept,
    /// Not kept, but what is in it is, in its place.
    Through,
    /// `AlternateContent`: whether one of its choices was taken, and which kinds were seen.
    Choices { is_taken: bool, any_choice: bool, any_fallback: bool },
}

/// A frame, and how much compatibility there was outside it.
struct Level {
    frame: Frame,
    ignorable: usize,
    seen_through: usize,
}

/// What happens with an element that begins.
enum Fate {
    Goes(Frame),
    /// It and all in it is passed over.
    Skipped,
    /// It is kept, and the dictionary it names is read into it.
    Fetches(String),
}

/// A dictionary: names and what they stand for, in the order of the names.
type Dictionary = Vec<(Span, NodeId)>;

/// Gives the dictionary that a part names: what it names it by, to the part and its bytes.
pub(crate) type Fetch<'f> =
    dyn FnMut(PartId, &str, &mut Meter) -> Result<(PartId, Vec<u8>), Error> + 'f;

/// Reads parts into a tree.
pub(crate) struct Builder<'m, 'f> {
    dialect: Dialect,
    meter: &'m mut Meter,
    fetch: &'f mut Fetch<'f>,
    tree: Tree,
    /// Bytes of markup that may still be read.
    markup: usize,
    resources: usize,
    /// The dictionaries in sight, the nearest last.
    scopes: Vec<Dictionary>,
    /// How many of them, from the farthest, are not in sight: a dictionary that is a part of its own sees nothing of who
    /// uses it (ECMA-388 §14.2.3).
    hidden: usize,
    /// Namespaces that may be ignored, and elements in them whose content may not.
    ignorable: Vec<String>,
    seen_through: Vec<(String, String)>,
}

fn copied(text: &str) -> Result<String, Error> {
    let mut out = String::new();
    out.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
    out.push_str(text);
    Ok(out)
}

/// Whether an attribute is one of markup compatibility.
fn is_own(attribute: &paranoid_xml::Attribute<'_, '_>) -> bool {
    attribute.name.namespace == Namespace::Uri(COMPATIBILITY)
}

/// What a prefix in a list stands for.
fn named<'r>(start: &Start<'r, '_>, prefix: &str) -> Result<&'r str, Error> {
    match start.resolve(prefix) {
        Namespace::Uri(uri) => Ok(uri),
        Namespace::None | Namespace::Undeclared => refused("a prefix that stands for nothing"),
    }
}

/// The words of a list with white space between them.
fn words(list: &str) -> impl Iterator<Item = &str> {
    list.split([' ', '\t', '\r', '\n']).filter(|word| !word.is_empty())
}

impl<'m, 'f> Builder<'m, 'f> {
    pub(crate) fn new(dialect: Dialect, meter: &'m mut Meter, fetch: &'f mut Fetch<'f>) -> Self {
        Self {
            dialect,
            meter,
            fetch,
            tree: Tree::default(),
            markup: MAX_MARKUP,
            resources: 0,
            scopes: Vec::new(),
            hidden: 0,
            ignorable: Vec::new(),
            seen_through: Vec::new(),
        }
    }

    /// Reads a part whose one element is `root`.
    pub(crate) fn read(
        mut self,
        part: PartId,
        data: &[u8],
        root: Element,
    ) -> Result<(Tree, NodeId), Error> {
        let root = self.part(part, data, root, false)?;
        Ok((self.tree, root))
    }

    fn part(
        &mut self,
        part: PartId,
        data: &[u8],
        root: Element,
        is_remote: bool,
    ) -> Result<NodeId, Error> {
        self.markup =
            self.markup.checked_sub(data.len()).ok_or(Error::Limit("the markup of a page"))?;
        self.meter.spend(units(data.len(), BYTE_WORK))?;
        let text = crate::text(data)?;
        let limits = Limits {
            max_depth: MAX_DEPTH,
            max_attributes: MAX_ATTRIBUTES,
            max_work: self.meter.left(),
            ..Limits::default()
        };
        let options = Options { limits, ..Options::default() };
        let mut reader = Reader::new(&text, options);
        let mut reading =
            Reading { part, root, is_remote, levels: Vec::new(), open: Vec::new(), found: None };
        let result = self.events(&mut reader, &mut reading);
        // Charged also if it failed. (It could use as much as was left at first, and the tree has cost some since.)
        self.meter.spend(reader.work())?;
        result?;
        reading.found.ok_or(Error::Refused("a part without its element"))
    }

    fn events(&mut self, reader: &mut Reader<'_>, reading: &mut Reading) -> Result<(), Error> {
        while let Some(event) = reader.next_event()? {
            let fate = match event.kind {
                Event::Start(start) => {
                    let outside = (self.ignorable.len(), self.seen_through.len());
                    let fate = self.start(&start, reading)?;
                    Some((fate, outside))
                }
                Event::End(_) => {
                    self.end(reading)?;
                    None
                }
                Event::Text(text) => {
                    if !text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
                        return refused("text between elements");
                    }
                    None
                }
                Event::Comment(_) | Event::Instruction { .. } => None,
                Event::Doctype(_) => return refused("a document type"),
            };
            let Some((fate, (ignorable, seen_through))) = fate else { continue };
            let frame = match fate {
                Fate::Goes(frame) => frame,
                Fate::Skipped => {
                    reader.skip_element()?;
                    self.ignorable.truncate(ignorable);
                    self.seen_through.truncate(seen_through);
                    continue;
                }
                Fate::Fetches(source) => {
                    let (part, data) = (self.fetch)(reading.part, &source, self.meter)?;
                    // The last one is its own.
                    let own = self.scopes.len().saturating_sub(1);
                    let hidden = std::mem::replace(&mut self.hidden, own);
                    self.part(part, &data, Element::ResourceDictionary, true)?;
                    self.hidden = hidden;
                    Frame::Kept
                }
            };
            push(&mut reading.levels, Level { frame, ignorable, seen_through })?;
        }
        Ok(())
    }

    /// Whether this program knows the namespace.
    fn knows(&self, namespace: &str) -> bool {
        namespace == self.dialect.namespace()
            || self.is_keys(namespace)
            || matches!(namespace, paranoid_xml::XML | COMPATIBILITY)
    }

    fn is_keys(&self, namespace: &str) -> bool {
        namespace.strip_prefix(self.dialect.namespace()) == Some(KEYS)
    }

    fn may_ignore(&mut self, namespace: &str) -> Result<bool, Error> {
        self.meter.spend(units(self.ignorable.len(), LOOK_WORK))?;
        Ok(self.ignorable.iter().any(|known| known == namespace))
    }

    /// Reads which namespaces may be ignored from here on: that comes first, for it holds for the element itself.
    fn ignore(&mut self, start: &Start<'_, '_>) -> Result<(), Error> {
        for attribute in start.attributes().filter(is_own).filter(|a| a.name.local == "Ignorable") {
            for word in words(attribute.value) {
                self.meter.spend(PREFIX_WORK)?;
                let namespace = named(start, word)?;
                // Once is enough: each has to be looked through later.
                if !self.may_ignore(namespace)? {
                    if namespace.len() > MAX_NAMESPACE {
                        return Err(Error::Limit("the name of a namespace"));
                    }
                    push(&mut self.ignorable, copied(namespace)?)?;
                }
            }
        }
        Ok(())
    }

    /// Reads the other attributes of markup compatibility, on an element that is not passed over.
    fn compatibility(&mut self, start: &Start<'_, '_>) -> Result<(), Error> {
        for attribute in start.attributes().filter(is_own) {
            for word in words(attribute.value) {
                self.meter.spend(PREFIX_WORK)?;
                match attribute.name.local {
                    "Ignorable" => {}
                    "MustUnderstand" => {
                        if !self.knows(named(start, word)?) {
                            return refused("it must be understood, and is not");
                        }
                    }
                    "ProcessContent" => {
                        let Some((prefix, local)) = word.split_once(':') else {
                            return refused("a prefix that stands for nothing");
                        };
                        self.see_through(named(start, prefix)?, local)?;
                    }
                    "PreserveElements" | "PreserveAttributes" => {
                        named(start, word.split_once(':').map_or(word, |(prefix, _)| prefix))?;
                    }
                    _ => return refused("an attribute of markup compatibility that is not known"),
                }
            }
        }
        Ok(())
    }

    fn see_through(&mut self, namespace: &str, local: &str) -> Result<(), Error> {
        if !self.may_ignore(namespace)? {
            return refused("content to be kept of what is not to be ignored");
        }
        self.meter.spend(units(self.seen_through.len(), LOOK_WORK))?;
        if self.seen_through.iter().any(|(of, name)| of == namespace && name == local) {
            return Ok(());
        }
        if self.seen_through.len() >= MAX_SEEN_THROUGH {
            return Err(Error::Limit("elements whose content is kept"));
        }
        push(&mut self.seen_through, (copied(namespace)?, copied(local)?))
    }

    /// Refuses attributes on the elements of markup compatibility but its own, one that is `needed`, and those that may
    /// be ignored.
    fn only(&mut self, start: &Start<'_, '_>, needed: Option<&str>) -> Result<(), Error> {
        for attribute in start.attributes().filter(|attribute| !is_own(attribute)) {
            let is_right = match attribute.name.namespace {
                Namespace::None => Some(attribute.name.local) == needed,
                Namespace::Uri(uri) => !self.knows(uri) && self.may_ignore(uri)?,
                Namespace::Undeclared => false,
            };
            if !is_right {
                return refused("an attribute that is not known");
            }
        }
        Ok(())
    }

    fn start(&mut self, start: &Start<'_, '_>, reading: &mut Reading) -> Result<Fate, Error> {
        self.meter.spend(ELEMENT_WORK)?;
        self.ignore(start)?;
        let name = start.name();
        let namespace = match name.namespace {
            Namespace::Uri(uri) => uri,
            Namespace::None => "",
            Namespace::Undeclared => return refused("a prefix that stands for nothing"),
        };
        if matches!(reading.levels.last(), Some(Level { frame: Frame::Choices { .. }, .. })) {
            return self.choice(start, namespace, reading);
        }
        if namespace == COMPATIBILITY {
            if name.local != "AlternateContent" {
                return refused("choices out of their order");
            }
            self.compatibility(start)?;
            self.only(start, None)?;
            let frame = Frame::Choices { is_taken: false, any_choice: false, any_fallback: false };
            return Ok(Fate::Goes(frame));
        }
        if namespace != self.dialect.namespace() {
            if self.knows(namespace) || !self.may_ignore(namespace)? {
                return refused("an element that is not known");
            }
            self.meter.spend(units(self.seen_through.len(), LOOK_WORK))?;
            let kept = |(of, local): &(String, String)| {
                of == namespace && (local == name.local || local == "*")
            };
            // It and what it says are passed over, but for its content if that was asked for: also by itself.
            let had = self.seen_through.len();
            let is_kept = |builder: &Self| builder.seen_through.iter().any(kept);
            if !is_kept(self) {
                for attribute in
                    start.attributes().filter(is_own).filter(|a| a.name.local == "ProcessContent")
                {
                    for word in words(attribute.value) {
                        self.meter.spend(PREFIX_WORK)?;
                        let (prefix, local) = word.split_once(':').unwrap_or((word, ""));
                        self.see_through(named(start, prefix)?, local)?;
                    }
                }
            }
            if is_kept(self) {
                return Ok(Fate::Goes(Frame::Through));
            }
            self.seen_through.truncate(had);
            return Ok(Fate::Skipped);
        }
        let Some(element) = Element::of(name.local) else {
            return refused("an element that is not known");
        };
        self.compatibility(start)?;
        self.keep(start, element, reading)
    }

    /// An element in `AlternateContent`: whether it is the choice that is taken.
    fn choice(
        &mut self,
        start: &Start<'_, '_>,
        namespace: &str,
        reading: &mut Reading,
    ) -> Result<Fate, Error> {
        if namespace != COMPATIBILITY {
            return if self.may_ignore(namespace)? {
                Ok(Fate::Skipped)
            } else {
                refused("something between choices")
            };
        }
        let name = start.name().local;
        self.only(start, (name == "Choice").then_some("Requires"))?;
        // Of all of them, taken or not: a sample of Microsoft's (M2.42a) must fail by one that is not.
        self.compatibility(start)?;
        let can_be = name == "Fallback" || (name == "Choice" && self.can_choose(start)?);
        let Some(Level { frame: Frame::Choices { is_taken, any_choice, any_fallback }, .. }) =
            reading.levels.last_mut()
        else {
            return refused("choices out of their order");
        };
        match name {
            "Choice" if !*any_fallback => *any_choice = true,
            "Fallback" if !*any_fallback && *any_choice => *any_fallback = true,
            _ => return refused("choices out of their order"),
        }
        if *is_taken || !can_be {
            return Ok(Fate::Skipped);
        }
        *is_taken = true;
        Ok(Fate::Goes(Frame::Through))
    }

    /// Whether this program knows all that a `Choice` requires.
    fn can_choose(&mut self, start: &Start<'_, '_>) -> Result<bool, Error> {
        let mut all = true;
        let mut any = false;
        for prefix in words(start.attribute(None, "Requires").unwrap_or_default()) {
            self.meter.spend(PREFIX_WORK)?;
            any = true;
            match start.resolve(prefix) {
                Namespace::Uri(uri) => all &= self.knows(uri),
                Namespace::None | Namespace::Undeclared => {
                    return refused("a prefix that stands for nothing");
                }
            }
        }
        if any { Ok(all) } else { refused("a choice that requires nothing") }
    }

    fn keep(
        &mut self,
        start: &Start<'_, '_>,
        element: Element,
        reading: &mut Reading,
    ) -> Result<Fate, Error> {
        if self.tree.nodes.len() >= MAX_ELEMENTS {
            return Err(Error::Limit("the elements of a page"));
        }
        let id = NodeId::of(self.tree.nodes.len())?;
        self.place(id, element, reading)?;
        let first = number(self.tree.attributes.len())?;
        let key = self.attributes(start, element)?;
        let in_dictionary =
            reading.open.last().is_some_and(|open| open.element == Element::ResourceDictionary);
        if in_dictionary != key.is_some() {
            return refused("a resource without a name, or a name on what is none");
        }
        let len = number(self.tree.attributes.len())?.saturating_sub(first);
        let attributes = Span { start: first, len };
        push(
            &mut self.tree.nodes,
            Node { element, part: reading.part, attributes, first: None, next: None },
        )?;
        let scopes = self.scopes.len();
        let mut content = schema::content(element);
        let mut fate = Fate::Goes(Frame::Kept);
        if element == Element::ResourceDictionary {
            let source = self.tree.attribute(id, Attribute::Source).map(copied).transpose()?;
            if reading.is_remote && source.is_some() {
                // One that is a part of its own names no other (ECMA-388 §14.2.3.1), wherever in it that stands.
                return refused("a dictionary that names another, and is a part of its own");
            }
            // The part's own one gives its names to the dictionary that names it.
            if !(reading.is_remote && reading.open.is_empty()) {
                push(&mut self.scopes, Vec::new())?;
            }
            if let Some(source) = source {
                // It is there or here, and not both.
                content = Content { most: 0, ..content };
                fate = Fate::Fetches(source);
            }
        }
        if element == Element::Glyphs {
            let get = |attribute| self.tree.attribute(id, attribute).unwrap_or_default();
            let text = values::unicode(get(Attribute::UnicodeString)).unwrap_or_default();
            if text.is_empty() && !values::names_glyph(get(Attribute::Indices)) {
                return refused("letters that say nothing");
            }
        }
        if element == Element::PathGeometry && self.tree.attribute(id, Attribute::Figures).is_some()
        {
            content = Content { rest: &[], ..content };
        }
        let needs = content.needed.len();
        push(
            &mut reading.open,
            Open { id, element, content, passed: 0, needs, count: 0, last: None, key, scopes },
        )?;
        Ok(fate)
    }

    /// Checks that `element` may stand where it does, and hangs it there.
    fn place(&mut self, id: NodeId, element: Element, reading: &mut Reading) -> Result<(), Error> {
        let Some(open) = reading.open.last_mut() else {
            if element != reading.root || reading.found.is_some() {
                return refused("a part with another element than its own");
            }
            reading.found = Some(id);
            return Ok(());
        };
        if let Some(at) = open.content.properties.iter().position(|&property| property == element) {
            if at < open.passed || open.count > 0 {
                return refused("a property given twice, or out of its place");
            }
            let twice = schema::property(element).is_some_and(|property| {
                self.tree.said(open.id).iter().any(|said| said.attribute == property)
            });
            if twice {
                return refused("a property given twice, or out of its place");
            }
            open.passed = at.saturating_add(1);
            if open.content.needed.contains(&element) {
                open.needs = open.needs.saturating_sub(1);
            }
        } else if open.content.rest.contains(&element) && open.count < open.content.most {
            open.count = open.count.saturating_add(1);
        } else {
            return refused("an element where it may not be");
        }
        let link = match open.last {
            None => self.tree.nodes.get_mut(open.id.index()).map(|node| &mut node.first),
            Some(last) => self.tree.nodes.get_mut(last.index()).map(|node| &mut node.next),
        };
        if let Some(link) = link {
            *link = Some(id);
        }
        open.last = Some(id);
        Ok(())
    }

    /// Reads the attributes of an element; its name as a resource, if it has one.
    fn attributes(
        &mut self,
        start: &Start<'_, '_>,
        element: Element,
    ) -> Result<Option<Span>, Error> {
        let allowed = schema::attributes(element);
        let mut missing = allowed.iter().filter(|allowed| allowed.is_needed).count();
        let mut key = None;
        let mut has_language = false;
        for attribute in start.attributes() {
            let local = attribute.name.local;
            match attribute.name.namespace {
                Namespace::None => {}
                Namespace::Undeclared => return refused("a prefix that stands for nothing"),
                Namespace::Uri(COMPATIBILITY) => continue,
                Namespace::Uri(paranoid_xml::XML)
                    if local == "lang"
                        || (local == "space"
                            && matches!(attribute.value.as_ref(), "default" | "preserve")) =>
                {
                    has_language |= local == "lang";
                    continue;
                }
                Namespace::Uri(uri) if self.is_keys(uri) && local == "Key" => {
                    if !schema::content(Element::ResourceDictionary).rest.contains(&element) {
                        return refused("an attribute that is not known");
                    }
                    key = Some(self.tree.add_text(attribute.value)?);
                    continue;
                }
                Namespace::Uri(uri) => {
                    if !self.knows(uri) && self.may_ignore(uri)? {
                        continue;
                    }
                    return refused("an attribute that is not known");
                }
            }
            // The one that is allowed against the schema: two of Microsoft's own samples have it.
            if element == Element::ImageBrush && local == "Stretch" {
                continue;
            }
            let known = Attribute::of(local);
            let Some(rule) = allowed.iter().find(|allowed| Some(allowed.attribute) == known) else {
                return refused("an attribute that is not known");
            };
            if !values::check(rule.kind, attribute.value) {
                return refused("a value that cannot be read");
            }
            let resource = self.resource(element, rule.attribute, rule.kind, attribute.value)?;
            let value = self.tree.add_text(attribute.value)?;
            push(&mut self.tree.attributes, Said { attribute: rule.attribute, value, resource })?;
            missing = missing.saturating_sub(usize::from(rule.is_needed));
        }
        if missing > 0 || (element == Element::FixedPage && !has_language) {
            return refused("an attribute that must be there is not");
        }
        Ok(key)
    }

    /// The resource a value names, which must be one the attribute can take.
    fn resource(
        &mut self,
        element: Element,
        attribute: Attribute,
        kind: Type,
        value: &str,
    ) -> Result<Option<NodeId>, Error> {
        let can_be = matches!(
            kind,
            Type::Reference
                | Type::MatrixOrReference
                | Type::ColorOrReference
                | Type::GeometryOrReference
        );
        if !can_be || !values::is_reference(value) {
            return Ok(None);
        }
        let name = values::reference(value).unwrap_or_default();
        for scope in self.scopes.iter().skip(self.hidden).rev() {
            self.meter.spend(LOOK_WORK)?;
            let Ok(at) = scope.binary_search_by(|&(key, _)| self.tree.text(key).cmp(name)) else {
                continue;
            };
            let found = scope.get(at).map(|&(_, id)| id);
            let takes =
                schema::holder(element, attribute).map(|holder| schema::content(holder).rest);
            let is_right = found
                .and_then(|id| self.tree.element(id))
                .zip(takes)
                .is_some_and(|(found, takes)| takes.contains(&found));
            return if is_right {
                Ok(found)
            } else {
                refused("a resource of another kind than is asked for")
            };
        }
        refused("a resource that is not there")
    }

    fn end(&mut self, reading: &mut Reading) -> Result<(), Error> {
        let Some(level) = reading.levels.pop() else { return Ok(()) };
        self.ignorable.truncate(level.ignorable);
        self.seen_through.truncate(level.seen_through);
        match level.frame {
            Frame::Through => return Ok(()),
            Frame::Choices { any_choice, .. } => {
                return if any_choice { Ok(()) } else { refused("choices out of their order") };
            }
            Frame::Kept => {}
        }
        let Some(open) = reading.open.pop() else { return Ok(()) };
        if open.needs > 0 || open.count < open.content.least {
            return refused("an element that lacks something");
        }
        // A dictionary is in sight until the element whose it is ends.
        if open.element != Element::ResourceDictionary
            && open.element != Element::CanvasResources
            && open.element != Element::FixedPageResources
        {
            self.scopes.truncate(open.scopes);
        }
        let in_dictionary =
            reading.open.last().is_some_and(|open| open.element == Element::ResourceDictionary);
        if let Some(key) = open.key.filter(|_| in_dictionary) {
            self.name(key, open.id)?;
        }
        Ok(())
    }

    /// Puts a resource into the nearest dictionary.
    fn name(&mut self, key: Span, id: NodeId) -> Result<(), Error> {
        self.resources = self.resources.saturating_add(1);
        if self.resources > MAX_RESOURCES {
            return Err(Error::Limit("the resources of a page"));
        }
        let Some(scope) = self.scopes.last_mut() else { return Ok(()) };
        // Finding its place, and making room there.
        self.meter.spend(units(scope.len(), 1).saturating_add(LOOK_WORK))?;
        let name = self.tree.text(key);
        let mut before = |&(other, _): &(Span, NodeId)| self.tree.text(other).cmp(name);
        match scope.binary_search_by(&mut before) {
            Ok(_) => refused("two resources of one name"),
            Err(at) => {
                scope.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                // (`at` is not behind the end: the search says so.)
                if at.cmp(&scope.len()) != Ordering::Greater {
                    scope.insert(at, (key, id));
                }
                Ok(())
            }
        }
    }
}

/// The state of reading one part.
struct Reading {
    part: PartId,
    root: Element,
    is_remote: bool,
    levels: Vec<Level>,
    open: Vec<Open>,
    found: Option<NodeId>,
}
