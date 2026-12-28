//! Where links and bookmarks lead (ECMA-388 §16): names that documents list for their pages, page numbers, and addresses
//! outside. Only what the lists of the documents say is looked at, so no page has to be read to find another.

use crate::names::has_scheme;
use crate::package::{BYTE_WORK, MAX_LIST, PART_WORK, RELATIONSHIPS, attribute, owned, read_list};
use crate::{
    Attribute, Dialect, Element, Error, Kind, Meter, Package, PartId, push, resolve, units,
};
use paranoid_xml::{Kind as Event, Limits, Namespace, Options, Reader};

/// The most bookmarks that are read: the longest books have some thousands, as for PDF.
const MAX_ENTRIES: usize = 1 << 14;
/// The deepest nesting of elements in the part they stand in: bookmarks are the fourth.
const MAX_DEPTH: usize = 64;
/// What the relationship to that part is called, after the namespace, which is also that of its markup.
const STRUCTURE: &str = "/documentstructure";

/// Where something leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// To the top of a page, counted from 0.
    Page(usize),
    /// To an address outside, as it is written: nothing has been checked.
    Address(String),
    /// To something that is not there, or is no page.
    Elsewhere,
}

/// A bookmark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    /// 1 for those of the first level.
    pub level: u32,
    pub title: String,
    pub target: Target,
}

/// The names that lead to pages, and which part each page is.
#[derive(Debug, Default)]
pub struct Places {
    /// In the order of the names, and for each in that of the pages.
    names: Vec<(String, u32)>,
    /// In the order of the parts.
    pages: Vec<(PartId, u32)>,
    /// Likewise the documents, each with its first page and the one after its last.
    documents: Vec<(PartId, (u32, u32))>,
}

/// A fragment without its `%XX`, if it has some and they make sense.
fn unescaped(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let mut digit = || bytes.next().and_then(|b| char::from(b).to_digit(16));
            let (high, low) = (digit()?, digit()?);
            u8::try_from(high.saturating_mul(16).saturating_add(low)).ok()?
        } else {
            byte
        };
        out.push(byte);
    }
    String::from_utf8(out).ok()
}

impl Places {
    /// The first page of this name from `from` on, below `end`.
    fn named(&self, name: &str, (from, end): (u32, u32)) -> Option<u32> {
        let at = self.names.partition_point(|(known, page)| (known.as_str(), *page) < (name, from));
        self.names
            .get(at)
            .filter(|(known, page)| known == name && *page < end)
            .map(|(_, page)| *page)
    }
}

impl Package<'_> {
    /// Reads the documents once more, for the names they list.
    ///
    /// # Errors
    /// Any [`Error`]; that the documents are right is known.
    pub fn places(&self, meter: &mut Meter) -> Result<Places, Error> {
        let mut places = Places::default();
        for (page, part) in (0u32..).zip(self.pages()) {
            if let Some(part) = part {
                push(&mut places.pages, (*part, page))?;
            }
        }
        for &(document, first) in self.documents() {
            push(&mut places.documents, (document, self.document_of(first)))?;
            let data = self.read(document, MAX_LIST, meter)?;
            let list = self.build(document, &data, Element::FixedDocument, meter)?;
            for ((content, _), page) in list.tree.children(list.root).zip(first..) {
                for (targets, _) in list.tree.children(content) {
                    for (target, _) in list.tree.children(targets) {
                        meter.spend(PART_WORK)?;
                        if let Some(name) = list.tree.attribute(target, Attribute::Name) {
                            push(&mut places.names, (owned(name)?, page))?;
                        }
                    }
                }
            }
        }
        let letters =
            places.names.iter().fold(0usize, |sum, (name, _)| sum.saturating_add(name.len()));
        let count = places.names.len().saturating_add(places.pages.len());
        let digits = u64::from(usize::BITS.saturating_sub(count.leading_zeros()));
        meter.spend(units(letters.saturating_add(count), digits))?;
        places.names.sort_unstable();
        places.pages.sort_unstable();
        places.documents.sort_unstable();
        Ok(places)
    }

    /// Where `reference`, written in the part `from`, leads (§16.2).
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn target(&self, places: &Places, from: PartId, reference: &str) -> Result<Target, Error> {
        let reference = reference.trim();
        if has_scheme(reference) {
            return Ok(Target::Address(owned(reference)?));
        }
        let (path, fragment) = match reference.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (reference, None),
        };
        let part = if path.is_empty() { Some(from) } else { self.follow(from, path)? };
        let count = u32::try_from(self.pages().len()).unwrap_or(u32::MAX);
        let page = |page: u32| Target::Page(usize::try_from(page).unwrap_or(usize::MAX));
        let Some(part) = part.filter(|_| !reference.is_empty()) else {
            // Of a part that is not there, the name may be known all the same: some writers have the folder wrong.
            let named = fragment.and_then(|name| places.named(name, (0, count)));
            return Ok(named.map_or(Target::Elsewhere, page));
        };
        let known = places.pages.binary_search_by_key(&part, |(part, _)| *part).ok();
        let own = known.and_then(|at| places.pages.get(at)).map(|(_, page)| *page);
        // The document that is meant, by its pages, and the page to show if a name is not known (M9.7).
        let (range, usual) = if let Some(page) = own {
            (self.document_of(page), page)
        } else if let Ok(at) = places.documents.binary_search_by_key(&part, |(part, _)| *part) {
            let range = places.documents.get(at).map_or_default(|(_, range)| *range);
            (range, range.0)
        } else if self.kind(part) == Kind::Sequence {
            ((0, count), 0)
        } else {
            return Ok(Target::Elsewhere);
        };
        let find = |fragment: &str| {
            // A name is never a number: it begins with a letter. A number counts all pages, from 1.
            if let Ok(number) = fragment.parse::<u32>() {
                return number.checked_sub(1).filter(|page| *page < count);
            }
            // One that another document lists may be meant as well (O9.6).
            places.named(fragment, range).or_else(|| places.named(fragment, (0, count)))
        };
        let found =
            fragment.and_then(|fragment| find(fragment).or_else(|| find(&unescaped(fragment)?)));
        let found = found.unwrap_or(usual);
        Ok(if found < count { page(found) } else { Target::Elsewhere })
    }

    /// The bookmarks of all documents, one after another. A document whose bookmarks cannot be read has none: nothing of its
    /// pages hangs on them.
    ///
    /// # Errors
    /// [`Error::WorkLimit`] and [`Error::OutOfMemory`].
    pub fn bookmarks(&self, places: &Places, meter: &mut Meter) -> Result<Vec<Bookmark>, Error> {
        let mut out = Vec::new();
        for &(document, _) in self.documents() {
            let before = out.len();
            match self.bookmarks_of(document, places, &mut out, meter) {
                Ok(()) => {}
                Err(e @ (Error::WorkLimit | Error::OutOfMemory)) => return Err(e),
                Err(_) => out.truncate(before),
            }
        }
        Ok(out)
    }

    fn bookmarks_of(
        &self,
        document: PartId,
        places: &Places,
        out: &mut Vec<Bookmark>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let name = self.name(document);
        let list = match name.rsplit_once('/') {
            Some((folder, file)) => format!("/{folder}/_rels/{file}.rels"),
            None => format!("/_rels/{name}.rels"),
        };
        let list = resolve("", &list)?;
        let Some(list) = list.and_then(|name| self.find(&name)) else { return Ok(()) };
        let mut structure = None;
        let data = self.read(list, MAX_LIST, meter)?;
        let known: &[&str] = &["Id", "Type", "Target", "TargetMode"];
        read_list(&data, (RELATIONSHIPS, "Relationships", known), meter, |start, meter| {
            meter.spend(PART_WORK)?;
            let kind = attribute(start, "Type")?;
            let dialect =
                |dialect: &Dialect| kind.strip_prefix(dialect.namespace()) == Some(STRUCTURE);
            if structure.is_none() && [Dialect::Microsoft, Dialect::Open].iter().any(dialect) {
                structure = self.follow(document, attribute(start, "Target")?)?;
            }
            Ok(())
        })?;
        let Some(structure) = structure else { return Ok(()) };
        let data = self.read(structure, MAX_LIST, meter)?;
        meter.spend(units(data.len(), BYTE_WORK))?;
        let text = crate::text(&data)?;
        let limits = Limits { max_depth: MAX_DEPTH, max_work: meter.left(), ..Limits::default() };
        let mut reader = Reader::new(&text, Options { limits, ..Options::default() });
        let result = (|| {
            while let Some(event) = reader.next_event()? {
                let Event::Start(start) = event.kind else { continue };
                let is_ours = |namespace: Namespace<'_>| match namespace {
                    Namespace::Uri(uri) => uri.strip_suffix(STRUCTURE).is_some_and(|uri| {
                        [Dialect::Microsoft, Dialect::Open].iter().any(|d| d.namespace() == uri)
                    }),
                    Namespace::None | Namespace::Undeclared => false,
                };
                if start.name().local != "OutlineEntry" || !is_ours(start.name().namespace) {
                    continue;
                }
                if out.len() >= MAX_ENTRIES {
                    break;
                }
                let said = |name| start.attribute(None, name).unwrap_or_default();
                let level = said("OutlineLevel").trim().parse().unwrap_or(1u32).max(1);
                let reference = said("OutlineTarget");
                meter.spend(units(reference.len(), PART_WORK))?;
                let target = self.target(places, structure, reference)?;
                push(out, Bookmark { level, title: owned(said("Description"))?, target })?;
            }
            Ok(())
        })();
        meter.spend(reader.work())?;
        result
    }
}
