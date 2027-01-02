//! The package (ECMA-376 part 2, ECMA-388 §9 and §10): the parts, what they are, and the one document they
//! make: a sequence of documents, each a sequence of pages.

use crate::markup::{Builder, NodeId, Tree};
use crate::schema::{Attribute, Element};
use crate::{Dialect, Error, Meter, names, push, units};
use mainsheet_zip::{Archive, Entry, Rules, compare_names, may_both_be};
use paranoid_xml::{Kind as Event, Limits, Namespace, Options, Reader, Start};
use std::cmp::Ordering;

/// The most pages of a file. The most seen in an ordinary one is 299.
const MAX_PAGES: usize = 100_000;
/// The most bytes of a part that says what the others are. The largest seen has some 100 KB.
pub(crate) const MAX_LIST: usize = 16 << 20;
/// The most bytes of the markup of a page, or of a dictionary: what a page may have altogether.
const MAX_MARKUP: usize = crate::markup::MAX_MARKUP;
/// Units of work for each byte of such a part, besides the XML reader's own.
pub(crate) const BYTE_WORK: u64 = 8;
/// Units of work for a part, a type or a relationship: put in order, and compared.
pub(crate) const PART_WORK: u64 = 400;
/// Units of work for each letter of a name that is looked for among all parts.
const FIND_WORK: u64 = 20;
/// The most letters of the end of a type that are looked at: the longest that is known has 69.
const MAX_TYPE: usize = 100;

/// The namespaces of `[Content_Types].xml` and of relationships.
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub(crate) const RELATIONSHIPS: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships";
/// What the name of the relationship to the start part has behind its dialect's.
const START: &str = "/fixedrepresentation";

fn refused<T>(rule: &'static str) -> Result<T, Error> {
    Err(Error::Refused(rule))
}

/// What a part is, by its content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sequence,
    Document,
    Page,
    Dictionary,
    Font,
    /// A font whose first 32 bytes are mixed with its name.
    ScrambledFont,
    Jpeg,
    Png,
    Tiff,
    JpegXr,
    Profile,
    /// Of a type that is not read, or of none.
    Other,
}

impl Kind {
    /// The kind a content type names (ECMA-388 annex D), whatever its capitals.
    fn of(name: &str) -> Self {
        // One for the whole list, on the stack: a type may be as long as the part that holds it.
        let mut lower = [0u8; MAX_TYPE];
        let Some(place) = lower.get_mut(..name.len()) else { return Self::Other };
        place.copy_from_slice(name.as_bytes());
        place.make_ascii_lowercase();
        match &*place {
            b"application/vnd.ms-package.xps-fixeddocumentsequence+xml" => Self::Sequence,
            b"application/vnd.ms-package.xps-fixeddocument+xml" => Self::Document,
            b"application/vnd.ms-package.xps-fixedpage+xml" => Self::Page,
            b"application/vnd.ms-package.xps-resourcedictionary+xml" => Self::Dictionary,
            b"application/vnd.ms-opentype" => Self::Font,
            b"application/vnd.ms-package.obfuscated-opentype" => Self::ScrambledFont,
            b"image/jpeg" => Self::Jpeg,
            b"image/png" => Self::Png,
            b"image/tiff" => Self::Tiff,
            b"image/vnd.ms-photo" => Self::JpegXr,
            b"application/vnd.ms-color.iccprofile" => Self::Profile,
            _ => Self::Other,
        }
    }
}

/// A part of the package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartId(u32);

fn index(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

fn number(at: usize) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_e| Error::Limit("the number of parts"))
}

#[derive(Debug)]
struct Part<'a> {
    name: &'a [u8],
    kind: Kind,
    /// Its pieces, in the package's list: where they begin, and how many.
    first: u32,
    count: u32,
}

/// The markup of a page, and of the dictionaries it uses.
#[derive(Debug)]
pub struct Page {
    pub tree: Tree,
    pub root: NodeId,
}

/// A file that was found to be one XPS document.
#[derive(Debug)]
pub struct Package<'a> {
    dialect: Dialect,
    /// In the order of their names.
    parts: Vec<Part<'a>>,
    /// The pieces of all parts, those of one part together and in their order.
    pieces: Vec<Entry<'a>>,
    /// Each page's part; `None` if there is none of that name.
    pages: Vec<Option<PartId>>,
    /// The documents, each with the number of its first page, counted from 0.
    documents: Vec<(PartId, u32)>,
}

/// A part's name, which of its pieces this is, and whether it is the last.
type Piece<'n> = (&'n [u8], u32, bool);

/// `name/[3].piece` or `name/[3].last.piece`: the name, the number, and whether it is the last. An error if it is
/// neither that nor another name, but nearly.
fn piece(name: &[u8]) -> Result<Option<Piece<'_>>, Error> {
    let Some(at) = name.iter().rposition(|&b| b == b'/') else { return Ok(None) };
    let (of, last) = name.split_at_checked(at).unwrap_or((name, &[]));
    let without = |text: &'_ [u8], end: &[u8]| {
        let (text, tail) = text.split_at_checked(text.len().checked_sub(end.len())?)?;
        tail.eq_ignore_ascii_case(end).then_some(text.len())
    };
    let Some(len) = without(last, b".piece") else { return Ok(None) };
    let last = last.get(..len).unwrap_or_default();
    let Some(inner) = last.strip_prefix(b"/[") else { return Ok(None) };
    let (inner, is_last) = match without(inner, b"].last") {
        Some(len) => (inner.get(..len).unwrap_or_default(), true),
        None => (inner.strip_suffix(b"]").unwrap_or_default(), false),
    };
    let digits = str::from_utf8(inner).unwrap_or_default();
    let is_plain = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    match digits.parse() {
        Ok(number) if is_plain => Ok(Some((of, number, is_last))),
        _ => refused("a piece of a part without its number"),
    }
}

/// The parts of a zip file: pieces put together, folders left out.
fn parts<'a>(
    archive: &Archive<'a>,
    meter: &mut Meter,
) -> Result<(Vec<Part<'a>>, Vec<Entry<'a>>), Error> {
    meter.spend(units(archive.entries().len(), PART_WORK))?;
    let mut parts = Vec::new();
    let mut pieces = Vec::new();
    // Those that are pieces: of which part, which one, whether the last.
    let mut broken: Vec<(&'a [u8], u32, bool, Entry<'a>)> = Vec::new();
    for entry in archive.entries().iter().filter(|entry| !entry.is_folder()) {
        if let Some((of, at, is_last)) = piece(entry.name())? {
            push(&mut broken, (of, at, is_last, *entry))?;
            continue;
        }
        let first = number(pieces.len())?;
        push(&mut parts, Part { name: entry.name(), kind: Kind::Other, first, count: 1 })?;
        push(&mut pieces, *entry)?;
    }
    broken.sort_unstable_by(|a, b| compare_names(a.0, b.0).then(a.1.cmp(&b.1)));
    let mut wanted = 0u32;
    for (i, &(of, at, is_last, entry)) in broken.iter().enumerate() {
        let next = broken.get(i.saturating_add(1));
        let goes_on = next.is_some_and(|next| compare_names(next.0, of) == Ordering::Equal);
        if at != wanted || is_last == goes_on {
            return refused("a part whose pieces are not all there, each once");
        }
        if at == 0 {
            let first = number(pieces.len())?;
            push(&mut parts, Part { name: of, kind: Kind::Other, first, count: 0 })?;
        }
        if let Some(part) = parts.last_mut() {
            if part.name != of {
                return refused("a part whose pieces are not all there, each once");
            }
            part.count = part.count.saturating_add(1);
        }
        push(&mut pieces, entry)?;
        wanted = if is_last { 0 } else { wanted.saturating_add(1) };
    }
    if !broken.is_empty() {
        parts.sort_unstable_by(|a, b| compare_names(a.name, b.name));
        for (before, after) in parts.iter().zip(parts.iter().skip(1)) {
            may_both_be(before.name, after.name)?;
        }
    }
    Ok((parts, pieces))
}

/// Something listed under a name: a type under an extension, or under a part's name.
type Listed = Vec<(String, Kind)>;

fn sort_and_check(list: &mut Listed, meter: &mut Meter) -> Result<(), Error> {
    let letters = list.iter().fold(0usize, |sum, (name, _)| sum.saturating_add(name.len()));
    let digits = u64::from(usize::BITS.saturating_sub(list.len().leading_zeros()));
    meter.spend(units(letters, digits).saturating_add(units(list.len(), PART_WORK)))?;
    let order =
        |a: &(String, Kind), b: &(String, Kind)| compare_names(a.0.as_bytes(), b.0.as_bytes());
    list.sort_unstable_by(order);
    if list.iter().zip(list.iter().skip(1)).any(|(a, b)| order(a, b) == Ordering::Equal) {
        return refused("two types for one part, or one extension");
    }
    Ok(())
}

fn look_up(list: &Listed, name: &[u8]) -> Option<Kind> {
    let at = list.binary_search_by(|(known, _)| compare_names(known.as_bytes(), name)).ok()?;
    list.get(at).map(|&(_, kind)| kind)
}

/// The elements of a small part that has one element and simple ones in it, each given to `each`.
pub(crate) fn read_list(
    data: &[u8],
    (namespace, root, known): (&str, &str, &[&str]),
    meter: &mut Meter,
    mut each: impl FnMut(&Start<'_, '_>, &mut Meter) -> Result<(), Error>,
) -> Result<(), Error> {
    meter.spend(units(data.len(), BYTE_WORK))?;
    let text = crate::text(data)?;
    // The root, and those in it, which hold nothing.
    let limits = Limits { max_depth: 2, max_work: meter.left(), ..Limits::default() };
    let mut reader = Reader::new(&text, Options { limits, ..Options::default() });
    let mut is_inside = false;
    let result = (|| {
        while let Some(event) = reader.next_event()? {
            match event.kind {
                Event::Start(start) if is_inside => {
                    // Nothing may be added to these lists (ECMA-376 part 2, M1.21 and M1.22).
                    let is_plain =
                        |name: &paranoid_xml::Name<'_, '_>| name.namespace == Namespace::None;
                    let own = start.attributes().all(|attribute| {
                        is_plain(&attribute.name) && known.contains(&attribute.name.local)
                    });
                    if start.name().namespace != Namespace::Uri(namespace) || !own {
                        return refused("something unknown in a list of the package");
                    }
                    each(&start, meter)?;
                }
                Event::Start(start) => {
                    if !start.name().is(namespace, root) {
                        return refused("something unknown in a list of the package");
                    }
                    is_inside = true;
                }
                Event::Text(text) if text.trim_matches([' ', '\t', '\r', '\n']).is_empty() => {}
                Event::Text(_) | Event::Doctype(_) => {
                    return refused("something unknown in a list of the package");
                }
                Event::End(_) | Event::Comment(_) | Event::Instruction { .. } => {}
            }
        }
        Ok(())
    })();
    meter.spend(reader.work())?;
    result
}

pub(crate) fn attribute<'r>(start: &Start<'r, '_>, name: &str) -> Result<&'r str, Error> {
    start.attribute(None, name).ok_or(Error::Refused("a list of the package that lacks something"))
}

pub(crate) fn owned(text: &str) -> Result<String, Error> {
    let mut out = String::new();
    out.try_reserve_exact(text.len()).map_err(|_e| Error::OutOfMemory)?;
    out.push_str(text);
    Ok(out)
}

/// Whether a file that is no XPS document is a book, by the rules for those: most say so in their first bytes, and one that was packed by hand may not
/// (docs/plan-epub.md §5). Whether it can be read the viewer for books finds out.
#[must_use]
pub fn is_book(data: &[u8], meter: &mut Meter) -> bool {
    let Ok(archive) = Archive::open(data, Rules::Epub, meter) else { return false };
    let has = |name: &[u8]| archive.find(name).is_some();
    has(b"META-INF/container.xml") && !has(b"_rels/.rels")
}

impl<'a> Package<'a> {
    /// Finds the one document in `data`, and its pages. The pages themselves are not read.
    ///
    /// # Errors
    /// Any [`Error`]: a fault here is one of the whole file.
    pub fn open(data: &'a [u8], meter: &mut Meter) -> Result<Self, Error> {
        let archive = Archive::open(data, Rules::Opc, meter)?;
        let (parts, pieces) = parts(&archive, meter)?;
        drop(archive);
        let mut package = Self {
            dialect: Dialect::Microsoft,
            parts,
            pieces,
            pages: Vec::new(),
            documents: Vec::new(),
        };
        package.types(meter)?;
        let start = package.start(meter)?;
        // What a book in EPUB begins with (docs/plan-epub.md §5): one file must not be two.
        if package.find("META-INF/container.xml").is_some() {
            return refused("a package that is a book too");
        }
        package.find_pages(start, meter)?;
        Ok(package)
    }

    #[must_use]
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// The pages' parts, in order; `None` for one that is listed and not there.
    #[must_use]
    pub fn pages(&self) -> &[Option<PartId>] {
        &self.pages
    }

    pub(crate) fn documents(&self) -> &[(PartId, u32)] {
        &self.documents
    }

    /// The pages of the document that has this one: the first, and the one after the last.
    pub(crate) fn document_of(&self, page: u32) -> (u32, u32) {
        let after = self.documents.partition_point(|(_, first)| *first <= page);
        let first =
            |at: Option<usize>| at.and_then(|at| self.documents.get(at)).map(|known| known.1);
        let count = u32::try_from(self.pages.len()).unwrap_or(u32::MAX);
        (first(after.checked_sub(1)).unwrap_or(0), first(Some(after)).unwrap_or(count))
    }

    /// The part of this name, as [`crate::resolve`] gives it.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<PartId> {
        let at =
            self.parts.binary_search_by(|part| compare_names(part.name, name.as_bytes())).ok()?;
        u32::try_from(at).ok().map(PartId)
    }

    /// The part that `reference` names in the part `from`.
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn follow(&self, from: PartId, reference: &str) -> Result<Option<PartId>, Error> {
        Ok(names::resolve(self.name(from), reference)?.and_then(|name| self.find(&name)))
    }

    /// The name of a part, without the first `/`.
    #[must_use]
    pub fn name(&self, part: PartId) -> &'a str {
        self.parts
            .get(index(part.0))
            .and_then(|part| str::from_utf8(part.name).ok())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn kind(&self, part: PartId) -> Kind {
        self.parts.get(index(part.0)).map_or(Kind::Other, |part| part.kind)
    }

    /// Unpacks a part of at most `limit` bytes.
    ///
    /// # Errors
    /// [`Error::Zip`] if it is damaged or too large, [`Error::WorkLimit`], [`Error::OutOfMemory`].
    pub fn read(&self, part: PartId, limit: usize, meter: &mut Meter) -> Result<Vec<u8>, Error> {
        let part = self.parts.get(index(part.0)).ok_or(Error::Missing("a part"))?;
        let first = index(part.first);
        let pieces =
            self.pieces.get(first..first.saturating_add(index(part.count))).unwrap_or_default();
        if let [entry] = pieces {
            return Ok(Archive::read(entry, limit, meter)?);
        }
        let size = pieces.iter().fold(0usize, |sum, entry| sum.saturating_add(entry.size()));
        if size > limit {
            return Err(mainsheet_zip::Error::Limit("the size of an entry").into());
        }
        let mut out = Vec::new();
        out.try_reserve_exact(size).map_err(|_e| Error::OutOfMemory)?;
        for entry in pieces {
            // Copied once more.
            meter.spend(units(entry.size(), 1))?;
            out.extend_from_slice(&Archive::read(entry, limit, meter)?);
        }
        Ok(out)
    }

    /// Reads `[Content_Types].xml`, and gives every part its kind.
    fn types(&mut self, meter: &mut Meter) -> Result<(), Error> {
        let list = self.find("[Content_Types].xml").ok_or(Error::NotXps)?;
        let data = self.read(list, MAX_LIST, meter)?;
        let (mut extensions, mut names) = (Listed::new(), Listed::new());
        read_list(
            &data,
            (TYPES, "Types", &["Extension", "PartName", "ContentType"]),
            meter,
            |start, meter| {
                meter.spend(PART_WORK)?;
                let kind = Kind::of(attribute(start, "ContentType")?);
                match start.name().local {
                    "Default" => {
                        push(&mut extensions, (owned(attribute(start, "Extension")?)?, kind))
                    }
                    "Override" => {
                        let name = names::resolve("", attribute(start, "PartName")?)?;
                        push(
                            &mut names,
                            (name.ok_or(Error::Refused("a type for what is no part"))?, kind),
                        )
                    }
                    _ => refused("something unknown in a list of the package"),
                }
            },
        )?;
        sort_and_check(&mut extensions, meter)?;
        sort_and_check(&mut names, meter)?;
        for part in &mut self.parts {
            let file = part.name.rsplit(|&b| b == b'/').next().unwrap_or_default();
            let extension = file.iter().rposition(|&b| b == b'.').map(|at| at.saturating_add(1));
            let extension = extension.and_then(|at| file.get(at..));
            let by_extension = || extension.and_then(|extension| look_up(&extensions, extension));
            part.kind = look_up(&names, part.name).or_else(by_extension).unwrap_or(Kind::Other);
        }
        Ok(())
    }

    /// The start part, of which there is one, and by it the dialect.
    fn start(&mut self, meter: &mut Meter) -> Result<PartId, Error> {
        let list = self.find("_rels/.rels").ok_or(Error::NotXps)?;
        let data = self.read(list, MAX_LIST, meter)?;
        let mut ids: Listed = Vec::new();
        let mut found: Option<(Dialect, Option<String>)> = None;
        read_list(
            &data,
            (RELATIONSHIPS, "Relationships", &["Id", "Type", "Target", "TargetMode"]),
            meter,
            |start, meter| {
                meter.spend(PART_WORK)?;
                if start.name().local != "Relationship" {
                    return refused("something unknown in a list of the package");
                }
                push(&mut ids, (owned(attribute(start, "Id")?)?, Kind::Other))?;
                let (kind, target) = (attribute(start, "Type")?, attribute(start, "Target")?);
                let is_inside = match start.attribute(None, "TargetMode") {
                    None | Some("Internal") => true,
                    Some("External") => false,
                    Some(_) => return refused("something unknown in a list of the package"),
                };
                let is_start =
                    |dialect: &Dialect| kind.strip_prefix(dialect.namespace()) == Some(START);
                let Some(dialect) = [Dialect::Microsoft, Dialect::Open].into_iter().find(is_start)
                else {
                    return Ok(());
                };
                if found.is_some() {
                    return refused("two documents in one file");
                }
                found = Some((dialect, if is_inside { names::resolve("", target)? } else { None }));
                Ok(())
            },
        )?;
        // (Names of relationships do differ by capitals. Two that differ in nothing else are asking for trouble all the same.)
        sort_and_check(&mut ids, meter).map_err(|e| {
            if matches!(e, Error::Refused(_)) {
                Error::Refused("two relationships of one name")
            } else {
                e
            }
        })?;
        let (dialect, target) = found.ok_or(Error::NotXps)?;
        self.dialect = dialect;
        target.and_then(|name| self.find(&name)).ok_or(Error::Missing("the start of the document"))
    }

    /// Reads a part of markup that lists others, and gives `each` what it lists.
    fn listing(
        &self,
        part: PartId,
        (kind, root): (Kind, Element),
        meter: &mut Meter,
        mut each: impl FnMut(Option<PartId>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.kind(part) != kind {
            return refused("a part that is not of the type it has to be");
        }
        let data = self.read(part, MAX_LIST, meter)?;
        let page = self.build(part, &data, root, meter)?;
        for (id, _) in page.tree.children(page.root) {
            let source = page.tree.attribute(id, Attribute::Source).unwrap_or_default();
            // Its name is made of both, and compared with as many as there are binary digits in their number.
            let letters = source.len().saturating_add(self.name(part).len());
            meter.spend(units(letters, FIND_WORK))?;
            each(self.follow(part, source)?)?;
        }
        Ok(())
    }

    pub(crate) fn build(
        &self,
        part: PartId,
        data: &[u8],
        root: Element,
        meter: &mut Meter,
    ) -> Result<Page, Error> {
        let mut fetch = |from: PartId, source: &str, meter: &mut Meter| {
            let part =
                self.follow(from, source)?.ok_or(Error::Missing("a dictionary of resources"))?;
            if self.kind(part) != Kind::Dictionary {
                return refused("a part that is not of the type it has to be");
            }
            Ok((part, self.read(part, MAX_MARKUP, meter)?))
        };
        let builder = Builder::new(self.dialect, meter, &mut fetch);
        let (tree, root) = builder.read(part, data, root)?;
        Ok(Page { tree, root })
    }

    fn find_pages(&mut self, start: PartId, meter: &mut Meter) -> Result<(), Error> {
        let mut documents = Vec::new();
        self.listing(start, (Kind::Sequence, Element::FixedDocumentSequence), meter, |document| {
            push(&mut documents, document.ok_or(Error::Missing("a document of the sequence"))?)
        })?;
        check_once(&documents)?;
        let mut pages = Vec::new();
        let mut firsts = Vec::new();
        for &document in &documents {
            push(&mut firsts, (document, number(pages.len())?))?;
            self.listing(document, (Kind::Document, Element::FixedDocument), meter, |page| {
                if pages.len() >= MAX_PAGES {
                    return Err(Error::Limit("the number of pages"));
                }
                push(&mut pages, page)
            })?;
        }
        let mut there = Vec::new();
        for page in pages.iter().flatten() {
            push(&mut there, *page)?;
        }
        meter.spend(units(there.len(), PART_WORK))?;
        check_once(&there)?;
        self.pages = pages;
        self.documents = firsts;
        Ok(())
    }

    /// Reads the markup of a page, counted from 0, with the dictionaries it uses.
    ///
    /// # Errors
    /// Any [`Error`]: a fault here is one of this page only.
    pub fn page(&self, number: usize, meter: &mut Meter) -> Result<Page, Error> {
        let part = self.pages.get(number).copied().flatten().ok_or(Error::Missing("the page"))?;
        if self.kind(part) != Kind::Page {
            return refused("a part that is not of the type it has to be");
        }
        let data = self.read(part, MAX_MARKUP, meter)?;
        self.build(part, &data, Element::FixedPage, meter)
    }
}

/// Refuses a part that is listed twice: a small file could have pages without end.
fn check_once(parts: &[PartId]) -> Result<(), Error> {
    let mut sorted = Vec::new();
    sorted.try_reserve_exact(parts.len()).map_err(|_e| Error::OutOfMemory)?;
    sorted.extend_from_slice(parts);
    sorted.sort_unstable();
    if sorted.iter().zip(sorted.iter().skip(1)).any(|(a, b)| a == b) {
        return refused("a page or a document that is listed twice");
    }
    Ok(())
}
