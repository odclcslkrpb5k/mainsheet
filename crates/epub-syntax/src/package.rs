//! The container and the package: which part is which, and in what order they are read (EPUB 3.3 §4 and §5).

use crate::names::{folder, key};
use crate::scramble::Scramble;
use crate::{Error, MAX_PART, Meter, has_own_rules, owned, push, resolve, units};
use mainsheet_zip::{Archive, Entry, Rules};
use paranoid_xml::{Kind as Event, Limits, Options, Reader, Start};

/// The most parts of a book. The most seen are 2,026.
const MAX_PARTS: usize = 65_535;
/// The most chapters in the order of reading; the same one may stand there again. The most seen are 2,014.
const MAX_CHAPTERS: usize = 10_000;
/// The most bytes of the container's own lists, and of the package. The largest package seen has 400 KB.
const MAX_LIST: usize = 1 << 20;
pub(crate) const MAX_PACKAGE: usize = 16 << 20;
/// The most parts that are looked at for one that can be shown, each the fallback of the one before it.
const MAX_FALLBACKS: usize = 16;
/// The most bytes of the book's identifier, which some fonts are scrambled with. The longest seen has 50.
const MAX_IDENTIFIER: usize = 1024;
/// Units of work for each letter of a part's name: put in one form, and compared as often as it takes to sort them.
const LETTER_WORK: u64 = 60;
/// Units of work for an element of a list, and for finding a name among all.
const ELEMENT_WORK: u64 = 100;
const FIND_WORK: u64 = 400;

/// The namespaces of the lists: of the container (EPUB 3.3 §4.2.6.3.1), the package (§5.4), what is said of the book in it
/// (Dublin Core), and what is encrypted (XML Encryption 1.1).
const CONTAINER: &str = "urn:oasis:names:tc:opendocument:xmlns:container";
const PACKAGE: &str = "http://www.idpf.org/2007/opf";
const DUBLIN_CORE: &str = "http://purl.org/dc/elements/1.1/";
const ENCRYPTION: &str = "http://www.w3.org/2001/04/xmlenc#";

/// A part of a [`Book`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartId(u32);

/// What a part is said to be. What it is not among these is not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A chapter.
    Xhtml,
    /// A drawing, which may be a chapter too.
    Svg,
    /// A picture of a kind that can be shown; its first bytes say which.
    Picture,
    Style,
    Font,
    /// The contents in the older form.
    Ncx,
    Other,
}

impl Kind {
    /// By its media type (EPUB 3.3 §3.2, and the older names that books use).
    fn of(media_type: &str) -> Self {
        let name = media_type.split(';').next().unwrap_or_default().trim();
        // It is copied, and none of these is longer.
        if name.len() > 64 {
            return Self::Other;
        }
        match name.to_ascii_lowercase().as_str() {
            // (The others are what older books say, and some tools. What is no XHTML shows when it is read.)
            "application/xhtml+xml" | "text/html" | "text/x-oeb1-document" | "application/xml" => {
                Self::Xhtml
            }
            "image/svg+xml" => Self::Svg,
            "image/jpeg" | "image/png" | "image/gif" | "image/webp" => Self::Picture,
            "text/css" => Self::Style,
            "font/ttf"
            | "font/otf"
            | "font/woff"
            | "font/woff2"
            | "application/font-sfnt"
            | "application/vnd.ms-opentype"
            | "application/font-woff"
            | "application/x-font-ttf"
            | "application/x-font-truetype"
            | "application/x-font-opentype" => Self::Font,
            "application/x-dtbncx+xml" => Self::Ncx,
            _ => Self::Other,
        }
    }

    /// Whether it can stand in the order of reading as it is.
    fn is_shown(self) -> bool {
        matches!(self, Self::Xhtml | Self::Svg | Self::Picture)
    }
}

/// One in the order of reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chapter {
    /// What is shown for it: the part itself, or the first of its fallbacks that can be. `None` if there is none.
    pub part: Option<PartId>,
    /// It is said not to belong to the order: notes, answers. It is shown where it stands all the same.
    pub is_aside: bool,
    /// Its pages are of a size of their own, and everything on them has its place.
    pub is_fixed: bool,
}

/// The part that has the table of contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contents {
    /// A chapter with `nav` elements, of EPUB 3.
    Nav(PartId),
    /// The list of EPUB 2.
    Ncx(PartId),
}

#[derive(Debug)]
struct Part<'a> {
    entry: Entry<'a>,
    /// [`key`] of its name.
    key: String,
    kind: Kind,
    scramble: Option<Scramble>,
}

/// A book whose container and package were read.
#[derive(Debug)]
pub struct Book<'a> {
    /// In the order of their keys.
    parts: Vec<Part<'a>>,
    chapters: Vec<Chapter>,
    contents: Option<Contents>,
    identifier: String,
    /// How many packages the container has: the first counts.
    renditions: usize,
    turns_left: bool,
}

/// What the manifest says of a part.
#[derive(Debug)]
struct Item {
    id: String,
    /// `None` for one that is not in the book.
    part: Option<PartId>,
    kind: Kind,
    fallback: String,
}

fn refused<T>(rule: &'static str) -> Result<T, Error> {
    Err(Error::Refused(rule))
}

fn index(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

/// Reads a list of the book: gives each element of the namespace that `take` is told of, and the text right within it.
pub(crate) fn read_list<'n>(
    data: &[u8],
    namespaces: &[&'n str],
    meter: &mut Meter,
    mut take: impl FnMut(Said<'_, '_, 'n>, &mut Meter) -> Result<(), Error>,
) -> Result<(), Error> {
    let text = paranoid_xml::text(data)?;
    if let Some(problem) = text.problem {
        return Err(problem.into());
    }
    let limits = Limits { max_work: meter.left(), ..Limits::default() };
    let mut reader = Reader::new(&text.text, Options { limits, ..Options::default() });
    let result = (|| {
        // Whether the element that text would stand in is one that is told.
        let mut is_known = false;
        let mut depth = 0_u32;
        while let Some(event) = reader.next_event()? {
            match event.kind {
                Event::Start(start) => {
                    meter.spend(ELEMENT_WORK)?;
                    depth = depth.saturating_add(1);
                    let name = start.name();
                    let known = namespaces.iter().find(|uri| name.is(uri, name.local));
                    is_known = known.is_some();
                    if let Some(namespace) = known {
                        take(Said::Start(namespace, &start, depth), meter)?;
                    }
                }
                Event::Text(text) if is_known => take(Said::Text(&text), meter)?,
                Event::End(name) => {
                    is_known = false;
                    depth = depth.saturating_sub(1);
                    if namespaces.iter().any(|uri| name.is(uri, name.local)) {
                        take(Said::End(name.local), meter)?;
                    }
                }
                // What a document type of its own says could change what is read; one that only names another is passed
                // over, for nothing is fetched.
                Event::Doctype(_) if has_own_rules(&text.text, event.at) => {
                    return refused("a list with a document type of its own");
                }
                Event::Text(_)
                | Event::Comment(_)
                | Event::Instruction { .. }
                | Event::Doctype(_) => {}
            }
        }
        Ok(())
    })();
    // Charged also if it failed; never more than was left at first, and some was spent since.
    meter.spend(reader.work().min(meter.left()))?;
    result
}

/// What a list has.
pub(crate) enum Said<'s, 'r, 'n> {
    /// An element of this namespace, and in how many it is, itself counted.
    Start(&'n str, &'s Start<'r, 's>, u32),
    Text(&'s str),
    /// An element of this name.
    End(&'s str),
}

/// An attribute in no namespace; without white space around it.
pub(crate) fn attribute<'r>(start: &Start<'r, '_>, name: &str) -> Option<&'r str> {
    start.attribute(None, name).map(|value| value.trim_matches([' ', '\t', '\r', '\n']))
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split([' ', '\t', '\r', '\n']).filter(|word| !word.is_empty())
}

impl<'a> Book<'a> {
    /// Finds the one book in `data`: its parts and the order of its chapters.
    ///
    /// # Errors
    /// Any [`Error`]: a fault here is one of the whole book.
    pub fn open(data: &'a [u8], meter: &mut Meter) -> Result<Self, Error> {
        let archive = Archive::open(data, Rules::Epub, meter)?;
        let mut book = Self {
            parts: parts(&archive, meter)?,
            chapters: Vec::new(),
            contents: None,
            identifier: String::new(),
            renditions: 0,
            turns_left: false,
        };
        drop(archive);
        let container = book.find("META-INF/container.xml")?.ok_or(Error::NotEpub)?;
        // What an XPS document begins with: one file must not be two.
        if book.find("_rels/.rels")?.is_some() {
            return refused("a book that is a package of another kind too");
        }
        let package = book.package(container, meter)?;
        book.locks(meter)?;
        book.read_package(package, meter)?;
        Ok(book)
    }

    /// The chapters in the order they are read.
    #[must_use]
    pub fn chapters(&self) -> &[Chapter] {
        &self.chapters
    }

    #[must_use]
    pub fn contents(&self) -> Option<Contents> {
        self.contents
    }

    /// Whether the file has other versions of the book, which are not shown.
    #[must_use]
    pub fn has_others(&self) -> bool {
        self.renditions > 1
    }

    /// Whether its pages turn from right to left.
    #[must_use]
    pub fn turns_left(&self) -> bool {
        self.turns_left
    }

    fn part(&self, id: PartId) -> Option<&Part<'a>> {
        self.parts.get(index(id.0))
    }

    /// The part of this name, or of one that differs only in capitals or in how an accent is written.
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn find(&self, name: &str) -> Result<Option<PartId>, Error> {
        let key = key(name)?;
        let at = self.parts.binary_search_by(|part| part.key.as_str().cmp(&key)).ok();
        Ok(at.and_then(|at| u32::try_from(at).ok()).map(PartId))
    }

    /// The part that an address in the part `from` means, and what stands behind its `#`.
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn follow<'r>(
        &self,
        from: PartId,
        address: &'r str,
    ) -> Result<Option<(PartId, &'r str)>, Error> {
        // One that is only a place is in the part itself.
        if let Some(place) = address.strip_prefix('#') {
            return Ok(Some((from, place)));
        }
        let Some((name, place)) = resolve(folder(self.name(from)), address)? else {
            return Ok(None);
        };
        Ok(self.find(&name)?.map(|part| (part, place)))
    }

    /// The name of a part.
    #[must_use]
    pub fn name(&self, part: PartId) -> &'a str {
        let name = self.part(part).map(|part| part.entry.name());
        name.and_then(|name| str::from_utf8(name).ok()).unwrap_or_default()
    }

    #[must_use]
    pub fn kind(&self, part: PartId) -> Kind {
        self.part(part).map_or(Kind::Other, |part| part.kind)
    }

    /// Unpacks a part of at most `limit` bytes. A font that was scrambled comes as it was before.
    ///
    /// # Errors
    /// [`Error::Zip`] if it is damaged or too large, [`Error::Refused`] for a font that cannot be put right,
    /// [`Error::WorkLimit`], [`Error::OutOfMemory`].
    pub fn read(&self, part: PartId, limit: usize, meter: &mut Meter) -> Result<Vec<u8>, Error> {
        let part = self.part(part).ok_or(Error::Missing("a part"))?;
        let mut data = Archive::read(&part.entry, limit.min(MAX_PART), meter)?;
        if let Some(scramble) = part.scramble {
            meter.spend(units(self.identifier.len(), ELEMENT_WORK))?;
            scramble.undo(&self.identifier, &mut data).ok_or(Error::Refused(
                "a font that is scrambled with what the book does not have",
            ))?;
        }
        Ok(data)
    }

    /// The first package that the container names.
    fn package(&mut self, container: PartId, meter: &mut Meter) -> Result<PartId, Error> {
        let data = self.read(container, MAX_LIST, meter)?;
        let mut first = None;
        let mut count = 0usize;
        read_list(&data, &[CONTAINER], meter, |said, _| {
            let Said::Start(_, start, _) = said else { return Ok(()) };
            let is_package = start.name().local == "rootfile"
                && attribute(start, "media-type") == Some("application/oebps-package+xml");
            if is_package {
                count = count.saturating_add(1);
                if first.is_none() {
                    let path = attribute(start, "full-path");
                    first = Some(owned(path.ok_or(Error::Refused("a container without a path"))?)?);
                }
            }
            Ok(())
        })?;
        self.renditions = count;
        // Its path is a name, but some write it as an address.
        let path = first.ok_or(Error::Missing("a package in the container"))?;
        let found = match self.find(&path)? {
            None => resolve("", &path)?.map(|(name, _)| self.find(&name)).transpose()?.flatten(),
            found => found,
        };
        found.ok_or(Error::Missing("the package"))
    }

    /// Reads which parts are encrypted: fonts may be scrambled in one of two ways, and nothing else may be anything.
    fn locks(&mut self, meter: &mut Meter) -> Result<(), Error> {
        let Some(list) = self.find("META-INF/encryption.xml")? else { return Ok(()) };
        let data = self.read(list, MAX_PACKAGE, meter)?;
        // How the data now read of is encrypted, once that is known.
        let mut scramble = None;
        let mut found: Vec<(PartId, Scramble)> = Vec::new();
        read_list(&data, &[ENCRYPTION], meter, |said, meter| {
            let Said::Start(_, start, _) = said else { return Ok(()) };
            match start.name().local {
                "EncryptedData" => scramble = None,
                "EncryptionMethod" => {
                    let algorithm = attribute(start, "Algorithm").unwrap_or_default();
                    scramble = Some(Scramble::of(algorithm).ok_or(Error::Locked)?);
                }
                "CipherReference" => {
                    meter.spend(FIND_WORK)?;
                    let scramble = scramble.ok_or(Error::Locked)?;
                    let address = attribute(start, "URI").unwrap_or_default();
                    // (One that is not there is locked for nobody.)
                    let name = resolve("", address)?.map(|(name, _)| self.find(&name));
                    if let Some(part) = name.transpose()?.flatten() {
                        push(&mut found, (part, scramble))?;
                    }
                }
                // A key that somebody has to have.
                "EncryptedKey" => return Err(Error::Locked),
                _ => {}
            }
            Ok(())
        })?;
        for (part, scramble) in found {
            if let Some(part) = self.parts.get_mut(index(part.0)) {
                part.scramble = Some(scramble);
            }
        }
        Ok(())
    }

    fn read_package(&mut self, package: PartId, meter: &mut Meter) -> Result<(), Error> {
        let data = self.read(package, MAX_PACKAGE, meter)?;
        let mut found = Found { folder: folder(self.name(package)), ..Found::default() };
        read_list(&data, &[PACKAGE, DUBLIN_CORE], meter, |said, meter| match said {
            Said::Start(namespace, start, depth) => {
                found.start(self, (namespace, depth), start, meter)
            }
            Said::Text(text) => found.text(text),
            Said::End(_) => {
                found.end();
                Ok(())
            }
        })?;
        let Found { mut items, spine, identifier, nav, ncx, is_fixed, turns_left, .. } = found;
        meter.spend(units(items.len(), FIND_WORK))?;
        items.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        if items.iter().zip(items.iter().skip(1)).any(|(a, b)| a.id == b.id) {
            return refused("two parts with one mark in the package");
        }
        let of = |id: &str| {
            let at = items.binary_search_by(|item| item.id.as_str().cmp(id)).ok()?;
            items.get(at)
        };
        for item in &items {
            if let Some(part) = item.part.and_then(|part| self.parts.get_mut(index(part.0))) {
                // (It may be listed twice. As two things it would be one for this reader, and the other for that.)
                if part.kind != Kind::Other && item.kind != Kind::Other && part.kind != item.kind {
                    return refused("a part that is said to be two things");
                }
                if item.kind != Kind::Other {
                    part.kind = item.kind;
                }
            }
        }
        // Scrambled is only what is a font: a chapter so marked would be one that only some readers can read.
        for part in &self.parts {
            if part.scramble.is_some() && !matches!(part.kind, Kind::Font | Kind::Other) {
                return Err(Error::Locked);
            }
        }
        for Listed { id, is_aside, fixed } in &spine {
            meter.spend(FIND_WORK)?;
            let chain = std::iter::successors(of(id), |item| of(&item.fallback));
            let shown = chain
                .take(MAX_FALLBACKS)
                .find(|item| item.kind.is_shown() && item.part.is_some())
                .and_then(|item| item.part);
            let is_fixed = fixed.unwrap_or(is_fixed);
            push(&mut self.chapters, Chapter { part: shown, is_aside: *is_aside, is_fixed })?;
        }
        if self.chapters.is_empty() {
            return Err(Error::Missing("a chapter"));
        }
        let ncx = ncx.as_deref().and_then(of).and_then(|item| item.part);
        self.contents = nav.map(Contents::Nav).or(ncx.map(Contents::Ncx));
        self.identifier = identifier;
        self.turns_left = turns_left;
        Ok(())
    }
}

/// One in the spine.
#[derive(Debug)]
struct Listed {
    id: String,
    is_aside: bool,
    /// Whether its pages are fixed, if it says so itself.
    fixed: Option<bool>,
}

/// What the text now read of is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Wanted {
    #[default]
    Nothing,
    Identifier,
    Layout,
}

/// A list of a package, right within it: what stands elsewhere is none of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum List {
    #[default]
    None,
    Manifest,
    Spine,
}

/// What the package was found to say so far.
#[derive(Debug, Default)]
struct Found<'n> {
    folder: &'n str,
    items: Vec<Item>,
    spine: Vec<Listed>,
    /// The mark of the identifier that counts, and that identifier.
    unique: String,
    identifier: String,
    nav: Option<PartId>,
    /// The mark of the older contents.
    ncx: Option<String>,
    is_fixed: bool,
    turns_left: bool,
    /// In which of the package's lists the next item stands.
    within: List,
    has_spine: bool,
    wanted: Wanted,
    layout: String,
}

impl Found<'_> {
    fn start(
        &mut self,
        book: &Book<'_>,
        (namespace, depth): (&str, u32),
        start: &Start<'_, '_>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        /// How deep the lists of a package are, and what is in them.
        const LIST: u32 = 2;
        const ITEM: u32 = 3;
        let said = |name: &str| attribute(start, name).unwrap_or_default();
        self.wanted = Wanted::Nothing;
        if depth == LIST {
            self.within = match (namespace, start.name().local) {
                (PACKAGE, "manifest") => List::Manifest,
                (PACKAGE, "spine") => List::Spine,
                _ => List::None,
            };
        }
        match (namespace, start.name().local) {
            (DUBLIN_CORE, "identifier")
                if self.identifier.is_empty() && said("id") == self.unique =>
            {
                self.wanted = Wanted::Identifier;
            }
            (PACKAGE, "package") => self.unique = owned(said("unique-identifier"))?,
            (PACKAGE, "meta") => {
                // Of one with `refines` it is said of something else than the whole book.
                if said("property") == "rendition:layout"
                    && start.attribute(None, "refines").is_none()
                {
                    self.wanted = Wanted::Layout;
                    self.layout.clear();
                }
                // As books for Apple's and Amazon's readers had it before there was a standard.
                if said("name") == "fixed-layout" && said("content") == "true" {
                    self.is_fixed = true;
                }
            }
            (PACKAGE, "item") if depth == ITEM && self.within == List::Manifest => {
                self.item(book, start, meter)?;
            }
            (PACKAGE, "spine") if depth == LIST => {
                if std::mem::replace(&mut self.has_spine, true) {
                    return refused("a package with two orders of reading");
                }
                self.turns_left = said("page-progression-direction") == "rtl";
                self.ncx = start.attribute(None, "toc").map(owned).transpose()?;
            }
            (PACKAGE, "itemref") if depth == ITEM && self.within == List::Spine => {
                if self.spine.len() >= MAX_CHAPTERS {
                    return Err(Error::Limit("the number of chapters"));
                }
                let fixed = words(said("properties")).find_map(|word| match word {
                    "rendition:layout-pre-paginated" => Some(true),
                    "rendition:layout-reflowable" => Some(false),
                    _ => None,
                });
                let is_aside = said("linear") == "no";
                push(&mut self.spine, Listed { id: owned(said("idref"))?, is_aside, fixed })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn item(
        &mut self,
        book: &Book<'_>,
        start: &Start<'_, '_>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        if self.items.len() >= MAX_PARTS {
            return Err(Error::Limit("the number of parts"));
        }
        meter.spend(FIND_WORK)?;
        let said = |name: &str| attribute(start, name).unwrap_or_default();
        let name = resolve(self.folder, said("href"))?.map(|(name, _)| name);
        let part = name.map(|name| book.find(&name)).transpose()?.flatten();
        if self.nav.is_none() && words(said("properties")).any(|word| word == "nav") {
            self.nav = part;
        }
        let kind = Kind::of(said("media-type"));
        // (What has something else for who cannot show it is what it says, and no chapter under an older name.)
        let is_plain = said("media-type").trim().eq_ignore_ascii_case("application/xhtml+xml");
        let has_other = kind == Kind::Xhtml && !is_plain && !said("fallback").is_empty();
        let kind = if has_other { Kind::Other } else { kind };
        let (id, fallback) = (owned(said("id"))?, owned(said("fallback"))?);
        push(&mut self.items, Item { id, part, kind, fallback })
    }

    fn text(&mut self, text: &str) -> Result<(), Error> {
        let to = match self.wanted {
            Wanted::Nothing => return Ok(()),
            Wanted::Identifier => &mut self.identifier,
            Wanted::Layout => &mut self.layout,
        };
        if to.len().saturating_add(text.len()) > MAX_IDENTIFIER {
            return Err(Error::Limit("the length of the identifier"));
        }
        to.try_reserve(text.len()).map_err(|_e| Error::OutOfMemory)?;
        to.push_str(text);
        Ok(())
    }

    fn end(&mut self) {
        if self.wanted == Wanted::Layout {
            self.is_fixed = self.layout.trim() == "pre-paginated";
        }
        self.wanted = Wanted::Nothing;
    }
}

/// The parts of the book: every entry that is no folder, in the order of their keys. Two of one key are refused, and so is
/// a name that is a file's and a folder's.
fn parts<'a>(archive: &Archive<'a>, meter: &mut Meter) -> Result<Vec<Part<'a>>, Error> {
    let entries = archive.entries();
    if entries.len() > MAX_PARTS {
        return Err(Error::Limit("the number of parts"));
    }
    let letters = entries.iter().fold(0usize, |sum, entry| sum.saturating_add(entry.name().len()));
    meter.spend(units(letters, LETTER_WORK))?;
    let mut parts = Vec::new();
    parts.try_reserve_exact(entries.len()).map_err(|_e| Error::OutOfMemory)?;
    for entry in entries {
        // (The zip reader let no other pass.)
        let name = str::from_utf8(entry.name()).unwrap_or_default();
        let key = key(name.strip_suffix('/').unwrap_or(name))?;
        parts.push(Part { entry: *entry, key, kind: Kind::Other, scramble: None });
    }
    parts.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    for (before, after) in parts.iter().zip(parts.iter().skip(1)) {
        match after.key.strip_prefix(before.key.as_str()) {
            Some("") => return refused("two parts of one name"),
            // What is in a folder may stand behind the folder.
            Some(rest) if rest.starts_with('\0') && !before.entry.is_folder() => {
                return refused("a name that is a file's and a folder's");
            }
            _ => {}
        }
    }
    parts.retain(|part| !part.entry.is_folder());
    Ok(parts)
}
