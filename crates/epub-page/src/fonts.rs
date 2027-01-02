//! The fonts of a chapter: those that the book brings, and those that stand in for all others. Which font a style asks for, and
//! which of them has a character (CSS Fonts 3 §5).

mod standing;

use crate::{Error, Styled, push, spend};
use mainsheet_css::{Em, Family, FontFace, Meter, Px, Style};
use mainsheet_epub_syntax::{Book, PartId};
use paranoid_font::Face;
use paranoid_unicode::{is_ignorable, is_mark};
use standing::{FAR, SANS, SERIF, STANDING};
pub(crate) use standing::{GENERIC_MONO, GENERIC_SANS, GENERIC_SERIF};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The most bytes of a font, unpacked. One for Chinese has some 20 MiB.
const MAX_FONT: usize = 32 << 20;
/// The most bytes of all fonts of a chapter. What comes after has none.
const MAX_ALL: usize = 64 << 20;
/// The most bytes of fonts that are kept from chapter to chapter. Beyond it all are let go.
const MAX_KEPT: usize = 2 * MAX_ALL;
/// How many fonts of its own a chapter may use. The most seen is 12.
const MAX_FONTS: usize = 256;
/// Units of work for a byte of a font: its tables are found, and one pass is made over the characters it has.
const BYTE_WORK: u64 = 1;
/// Units of work to compare two names of fonts, more than once for what is found.
const NAME_WORK: u64 = 400;
/// From this weight on letters are bold, and a font that is lighter than this is made so.
const BOLD: u16 = 600;

/// The fonts of a book that were unpacked for one chapter, kept for the next: most books have the same in all. What a chapter is charged does not
/// depend on it, or the same chapter could end elsewhere by another way of coming to it.
#[derive(Debug, Default)]
pub struct KeptFonts {
    known: BTreeMap<PartId, Known>,
    bytes: usize,
}

/// What was made of a part, and what that cost.
#[derive(Debug)]
struct Known {
    /// `None` for one that is no font.
    data: Option<Rc<Vec<u8>>>,
    cost: u64,
}

impl KeptFonts {
    /// The font in a part, unpacked; `None` if there is none that can be read.
    fn get(
        &mut self,
        book: &Book<'_>,
        part: PartId,
        meter: &mut Meter,
    ) -> Result<Option<Rc<Vec<u8>>>, Error> {
        if let Some(known) = self.known.get(&part) {
            spend(meter, known.cost)?;
            return Ok(known.data.clone());
        }
        let before = meter.used();
        let data = font(book, part, meter)?.map(Rc::new);
        let cost = meter.used().saturating_sub(before);
        let len = data.as_ref().map_or(0, |data| data.len());
        if self.bytes.saturating_add(len) > MAX_KEPT {
            self.known.clear();
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(len);
        self.known.insert(part, Known { data: data.clone(), cost });
        Ok(data)
    }
}

/// The files of a chapter's own fonts.
#[derive(Debug, Default)]
pub struct FontFiles {
    files: Vec<Rc<Vec<u8>>>,
    /// What is said of each, and which file it is.
    own: Vec<(FontFace, usize)>,
}

impl FontFiles {
    /// Reads the fonts of the book that the chapter's styles name. One that cannot be read is none, as the standard has it, and
    /// another is taken.
    ///
    /// # Errors
    /// When the work is used up, or the memory.
    pub fn read(
        book: &Book<'_>,
        styled: &Styled,
        kept: &mut KeptFonts,
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let mut all = Self::default();
        if styled.fonts().is_empty() {
            return Ok(all);
        }
        let named = named(styled);
        let mut room = MAX_ALL;
        // Where each part went, or that it is no font.
        let mut read: BTreeMap<PartId, Option<usize>> = BTreeMap::new();
        for says in styled.fonts() {
            if all.own.len() >= MAX_FONTS || !named.contains(&key(&says.family)) {
                continue;
            }
            for address in &says.files {
                let Some(from) = styled.sheet(address.sheet) else { continue };
                let found = book.follow(from, &address.text).map_err(Error::Part)?;
                let Some((part, _)) = found else { continue };
                let file = if let Some(&file) = read.get(&part) {
                    file
                } else {
                    let data = kept.get(book, part, meter)?.filter(|data| data.len() <= room);
                    let file = data.is_some().then_some(all.files.len());
                    if let Some(data) = data {
                        room = room.saturating_sub(data.len());
                        push(&mut all.files, data)?;
                    }
                    read.insert(part, file);
                    file
                };
                if let Some(file) = file {
                    push(&mut all.own, (says.clone(), file))?;
                    break;
                }
            }
        }
        Ok(all)
    }
}

/// The names of all families that any style asks for.
fn named(styled: &Styled) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    let mut last: Option<Rc<[Family]>> = None;
    for style in styled.styles() {
        // (Most are their parent's, and the same list.)
        if last.as_ref().is_some_and(|last| Rc::ptr_eq(last, &style.font_family)) {
            continue;
        }
        for family in style.font_family.iter() {
            if let Family::Named(name) = family {
                named.insert(key(name));
            }
        }
        last = Some(Rc::clone(&style.font_family));
    }
    named
}

/// What names of fonts are compared by: capitals make no difference.
pub(crate) fn key(name: &str) -> String {
    name.to_lowercase()
}

/// The font in a part, unpacked. `None` if there is none that can be read.
fn font(book: &Book<'_>, part: PartId, meter: &mut Meter) -> Result<Option<Vec<u8>>, Error> {
    use mainsheet_epub_syntax::Error as Wrong;
    let data = match book.read(part, MAX_FONT, meter) {
        Ok(data) => data,
        Err(why @ (Wrong::WorkLimit | Wrong::OutOfMemory)) => return Err(Error::Part(why)),
        Err(_) => return Ok(None),
    };
    let data = if paranoid_woff::is_packed(&data) {
        let limits = paranoid_woff::Limits { max_bytes: MAX_FONT, max_work: meter.left() };
        let mut work = 0;
        let unpacked = paranoid_woff::unpack(&data, limits, &mut work);
        spend(meter, work.min(meter.left()))?;
        match unpacked {
            Ok(data) => data,
            Err(paranoid_woff::Error::WorkLimit) => {
                return Err(Error::Styles(mainsheet_css::Error::WorkLimit));
            }
            Err(paranoid_woff::Error::OutOfMemory) => return Err(Error::OutOfMemory),
            Err(_) => return Ok(None),
        }
    } else {
        data
    };
    let bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
    spend(meter, bytes.saturating_mul(BYTE_WORK))?;
    Ok(Face::parse(&data, 0).is_ok().then_some(data))
}

/// A font of a [`Fonts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontId(usize);

/// A font as it is used: what its family does not have is made of what it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Used {
    pub font: FontId,
    /// Its letters are drawn bolder, without being any wider.
    pub is_thickened: bool,
    /// Its letters are drawn leaning.
    pub is_slanted: bool,
}

/// The fonts that a style asks for, the first first. Behind them stand those that are there for all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FontsId(usize);

/// How high a font's letters stand in a line, at one size. Above and below are whole pixels, so that lines of one font lie evenly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Heights {
    pub above: Px,
    pub below: Px,
    /// What the font wants left free between two lines, half above and half below.
    pub gap: Px,
}

/// What styles are alike in, as far as fonts go.
type Alike = (Vec<String>, u16, bool);

/// All fonts that a chapter may be set in.
#[derive(Debug)]
pub struct Fonts<'f> {
    files: &'f FontFiles,
    /// Those that stand in, and behind them the chapter's own, each read when it is asked for. `None` is one that cannot be.
    faces: Vec<OnceCell<Option<Face<'f>>>>,
    /// Each list, and the first in it that has a space: it is asked for with each line.
    chosen: Vec<(Vec<Used>, Option<Used>)>,
    kept: BTreeMap<Alike, FontsId>,
}

impl<'f> Fonts<'f> {
    #[must_use]
    pub fn new(files: &'f FontFiles) -> Self {
        let count = STANDING.len().saturating_add(files.own.len());
        let faces = std::iter::repeat_with(OnceCell::new).take(count).collect();
        Self { files, faces, chosen: Vec::new(), kept: BTreeMap::new() }
    }

    /// A font's file, read. `None` if it cannot be, which was found out before for all that are chosen.
    #[must_use]
    pub fn face(&self, font: FontId) -> Option<&Face<'f>> {
        let cell = self.faces.get(font.0)?;
        let read = || {
            let own = || {
                let own = self.files.own.get(font.0.checked_sub(STANDING.len())?)?;
                self.files.files.get(own.1).map(|data| data.as_slice())
            };
            let data = STANDING.get(font.0).copied().or_else(own)?;
            let mut face = Face::parse(data, 0).ok()?;
            self.set(font, &mut face);
            Some(face)
        };
        cell.get_or_init(read).as_ref()
    }

    /// A font of many weights is taken at the one that was said of it, or the nearest to plain among those.
    fn set(&self, font: FontId, face: &mut Face<'f>) {
        let own = font.0.checked_sub(STANDING.len()).and_then(|own| self.files.own.get(own));
        if let Some((says, _)) = own.filter(|_| face.varies()) {
            let weight = PLAIN.clamp(*says.weight.start(), *says.weight.end());
            // (Without memory for it, the font is as it is by itself.)
            let _kept = face.set(&[(*b"wght", f64::from(weight))]);
        }
    }

    /// The file of a font.
    pub(crate) fn data(&self, font: FontId) -> Option<&'f [u8]> {
        let own = || {
            let own = self.files.own.get(font.0.checked_sub(STANDING.len())?)?;
            self.files.files.get(own.1).map(|data| data.as_slice())
        };
        STANDING.get(font.0).copied().or_else(own)
    }

    /// The fonts for a style.
    ///
    /// # Errors
    /// When the work is used up, or the memory.
    pub fn choose(&mut self, style: &Style, meter: &mut Meter) -> Result<FontsId, Error> {
        // Each name that is asked for is compared with those of all fonts.
        let pairs = style.font_family.len().saturating_mul(self.files.own.len().saturating_add(1));
        let work = u64::try_from(pairs).unwrap_or(u64::MAX).saturating_mul(NAME_WORK);
        spend(meter, work)?;
        let names: Vec<String> = style.font_family.iter().map(spoken).collect();
        self.choose_named((names, style.font_weight, style.is_italic), meter)
    }

    /// The fonts for names of families, a weight, and letters that lean or not.
    pub(crate) fn choose_named(
        &mut self,
        alike: Alike,
        meter: &mut Meter,
    ) -> Result<FontsId, Error> {
        spend(meter, NAME_WORK)?;
        if let Some(&id) = self.kept.get(&alike) {
            return Ok(id);
        }
        let (weight, is_italic) = (alike.1, alike.2);
        let mut list: Vec<Used> = Vec::new();
        for name in &alike.0 {
            if let Some(own) = self.own(name, weight, is_italic)? {
                for used in own {
                    add(&mut list, used)?;
                }
            } else if let Some(standing) = standing::family(name) {
                add(&mut list, stands_in(standing, weight, is_italic))?;
            }
        }
        // What is there for all: a book's letters, others for what those lack, and the signs of the East.
        for last in [SERIF, SANS] {
            add(&mut list, stands_in(last, weight, is_italic))?;
        }
        let far = Used { font: FontId(FAR), is_thickened: weight >= BOLD, is_slanted: is_italic };
        push(&mut list, far)?;
        let id = FontsId(self.chosen.len());
        let first = list.iter().find(|used| self.is_there(used.font, ' ')).copied();
        push(&mut self.chosen, (list, first))?;
        self.kept.insert(alike, id);
        Ok(id)
    }

    /// The fonts of a family of the book's that are the nearest to what is asked for: one, or several with characters of their
    /// own each. `None` if the book has no such family.
    fn own(&self, name: &str, weight: u16, is_italic: bool) -> Result<Option<Vec<Used>>, Error> {
        let family =
            || self.files.own.iter().enumerate().filter(|(_, own)| key(&own.0.family) == name);
        // First those that lean as is asked for, if there are any, and then by weight.
        let Some(leans) = family()
            .map(|(_, own)| own.0.is_italic)
            .reduce(|best, one| if best == is_italic { best } else { one })
        else {
            return Ok(None);
        };
        let of_style = || family().filter(move |(_, own)| own.0.is_italic == leans);
        let Some(best) = of_style().map(|(_, own)| distance(own.0.weight.clone(), weight)).min()
        else {
            return Ok(None);
        };
        let mut list = Vec::new();
        // Of two for the same characters the last one counts.
        for (number, (says, _)) in of_style() {
            if distance(says.weight.clone(), weight) != best {
                continue;
            }
            let font = FontId(STANDING.len().saturating_add(number));
            let used = Used {
                font,
                is_thickened: weight >= BOLD && *says.weight.end() < BOLD,
                is_slanted: is_italic && !says.is_italic,
            };
            push(&mut list, used)?;
        }
        list.reverse();
        Ok(Some(list))
    }

    /// How many fonts a list has.
    #[must_use]
    pub fn count(&self, fonts: FontsId) -> usize {
        self.chosen.get(fonts.0).map_or(0, |(list, _)| list.len())
    }

    /// The font for a character: the first that has it. One that none has, or that shows nothing, is the first font's.
    #[must_use]
    pub fn font_of(&self, fonts: FontsId, c: char) -> Option<Used> {
        let (list, first) = self.chosen.get(fonts.0)?;
        if c.is_whitespace() || c.is_control() || is_ignorable(c) {
            return *first;
        }
        let has = |used: &&Used| {
            self.is_there(used.font, c) && self.face(used.font).is_some_and(|face| draws(face, c))
        };
        list.iter().find(has).copied().or(*first)
    }

    /// Whether any font of the list has a character. Those that show nothing need none.
    #[must_use]
    pub fn has(&self, fonts: FontsId, c: char) -> bool {
        let list = self.chosen.get(fonts.0).map_or(&[][..], |(list, _)| list.as_slice());
        c.is_whitespace()
            || c.is_control()
            || is_ignorable(c)
            || list.iter().any(|used| {
                self.is_there(used.font, c)
                    && self.face(used.font).is_some_and(|face| draws(face, c))
            })
    }

    /// Whether a font is for a character, by what its sheet says, and can be read.
    fn is_there(&self, font: FontId, c: char) -> bool {
        let own = font.0.checked_sub(STANDING.len()).and_then(|own| self.files.own.get(own));
        let characters = own.map_or(&[][..], |own| own.0.characters.as_slice());
        let is_for = characters.is_empty() || {
            let behind = characters.partition_point(|all| *all.start() <= u32::from(c));
            let last = behind.checked_sub(1).and_then(|at| characters.get(at));
            last.is_some_and(|all| all.contains(&c.into()))
        };
        is_for && self.face(font).is_some()
    }

    /// Whether a mark goes with the letter before it in that one's font.
    #[must_use]
    pub fn goes_along(&self, before: Used, c: char) -> bool {
        (is_mark(c) || is_ignorable(c))
            && self.face(before.font).is_some_and(|face| is_ignorable(c) || face.glyph(c).is_some())
    }

    /// The heights of a font in a line, at a size.
    #[must_use]
    pub fn heights(&self, font: FontId, size: Em) -> Heights {
        let Some(face) = self.face(font) else { return Heights::default() };
        let metrics = face.metrics();
        let at =
            |units: i16| f64::from(units) * size.pixels() / f64::from(face.units_per_em().max(1));
        Heights {
            // (A font may say anything, even that its letters end below where they begin.)
            above: Px::new(at(metrics.ascent).round().max(0.0)),
            below: Px::new((-at(metrics.descent)).round().max(0.0)),
            gap: Px::new(at(metrics.line_gap)),
        }
    }

    /// The font of a list whose heights count for a line of it, whatever stands in it: the first that has a space.
    #[must_use]
    pub fn first(&self, fonts: FontsId) -> Option<Used> {
        self.font_of(fonts, ' ')
    }
}

/// Whether a font has a character. For a hyphen that keeps a line together the plain one is as good (as [`Face::shape`] has it).
fn draws(face: &Face<'_>, c: char) -> bool {
    face.glyph(c).is_some() || (c == '\u{2011}' && face.glyph('\u{2010}').is_some())
}

/// Each font once, however often it is named: so a list is no longer than there are fonts.
fn add(list: &mut Vec<Used>, used: Used) -> Result<(), Error> {
    if list.iter().any(|old| old.font == used.font) { Ok(()) } else { push(list, used) }
}

/// The weight of plain letters.
const PLAIN: u16 = 400;

/// A family by the name that it is looked for under.
fn spoken(family: &Family) -> String {
    match family {
        Family::Named(name) => key(name),
        // No page names a font so, as a name has no space before it.
        Family::Serif => String::from(standing::GENERIC_SERIF),
        Family::SansSerif => String::from(standing::GENERIC_SANS),
        Family::Monospace => String::from(standing::GENERIC_MONO),
        Family::Cursive | Family::Fantasy => String::new(),
    }
}

/// One of the four fonts of a family that stands in.
fn stands_in(family: usize, weight: u16, is_italic: bool) -> Used {
    let bold = usize::from(weight >= BOLD);
    // In the order of `STANDING`: plain, bold, italic, both.
    let font = family.saturating_add(bold).saturating_add(if is_italic { 2 } else { 0 });
    Used { font: FontId(font), is_thickened: false, is_slanted: false }
}

/// How far a font's weight is from the one that is asked for, in the order in which they are to be tried (CSS Fonts 3 §5.2): first
/// by kind, then by how far.
fn distance(has: std::ops::RangeInclusive<u16>, asked: u16) -> (u8, u16) {
    /// From 400 to 500 the one stands for the other first.
    const MEDIUM: u16 = 500;
    let (least, most) = (*has.start(), *has.end());
    if has.contains(&asked) {
        return (0, 0);
    }
    let is_heavier = least > asked;
    let far = if is_heavier { least.saturating_sub(asked) } else { asked.saturating_sub(most) };
    let kind = if (PLAIN..=MEDIUM).contains(&asked) {
        match (is_heavier, least <= MEDIUM) {
            (true, true) => 1,
            (false, _) => 2,
            (true, false) => 3,
        }
    } else if (asked > MEDIUM) == is_heavier {
        1
    } else {
        2
    };
    (kind, far)
}
