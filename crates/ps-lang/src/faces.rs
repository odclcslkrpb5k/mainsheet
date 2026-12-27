//! Fonts that are read as whole files, and the character maps: what a program has brought in one piece, and what is there
//! without its doing. All of it is kept beside the program's memory, and what a program defines is counted.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_cmap::{CMap, Characters, Space};
use mainsheet_font::{cff, truetype};

use crate::error::Error;

/// Bytes of font files that are kept: more than one TrueType font of all Chinese characters has.
pub(crate) const MAX_FILES: usize = 32 << 20;

/// Ranges of all character maps of a document together, of 12 bytes each. Those of a program are never given back.
const MAX_RANGES: usize = 1 << 20;

/// Ranges of one map while a program says what is in it.
const MAX_DRAFT: usize = 100_000;

/// Droid Sans Fallback (fonts/droid/PROVENANCE): stands in for the Chinese, Japanese and Korean fonts that a printer has and
/// a program only names. It lies in the program file, of which only what is used is ever read.
static FAR: &[u8] = include_bytes!("../../../fonts/droid/DroidSansFallbackFull.ttf");

/// A TrueType font that a program has defined, in one piece.
pub(crate) type Sfnt = truetype::Font<Vec<u8>>;

/// A CFF font: one of ours, or a program's.
pub(crate) type Face = cff::Font<Cow<'static, [u8]>>;

/// Files that are kept by a number, and read again when they are wanted after there were too many.
#[derive(Debug)]
pub(crate) struct Files<T> {
    all: BTreeMap<u32, Rc<T>>,
    bytes: usize,
}

impl<T> Default for Files<T> {
    fn default() -> Self {
        Self { all: BTreeMap::new(), bytes: 0 }
    }
}

impl<T> Files<T> {
    pub(crate) fn get(&self, number: u32) -> Option<Rc<T>> {
        self.all.get(&number).cloned()
    }

    pub(crate) fn keep(&mut self, number: u32, bytes: usize, file: T) -> Rc<T> {
        // What is there of every one, however small: its tables, and its places in the maps here.
        let bytes = bytes.saturating_add(4096);
        if self.bytes.saturating_add(bytes) > MAX_FILES {
            self.all.clear();
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        let file = Rc::new(file);
        self.all.insert(number, Rc::clone(&file));
        file
    }
}

/// A map that a program is saying.
#[derive(Debug, Default)]
pub(crate) struct Draft {
    pub(crate) base: Option<Rc<CMap>>,
    spaces: Vec<Space>,
    ranges: Vec<(u32, u32, u32)>,
}

impl Draft {
    pub(crate) fn space(&mut self, low: &[u8], high: &[u8]) -> Result<(), Error> {
        self.spaces.push(Space::of(low, high).ok_or(Error::RangeCheck)?);
        self.checked()
    }

    pub(crate) fn range(&mut self, first: &[u8], last: &[u8], cid: u32) -> Result<(), Error> {
        let number = mainsheet_cmap::number;
        self.ranges.push((number(first), number(last), cid));
        self.checked()
    }

    fn checked(&self) -> Result<(), Error> {
        let count = self.spaces.len().saturating_add(self.ranges.len());
        if count > MAX_DRAFT { Err(Error::LimitCheck) } else { Ok(()) }
    }
}

/// See the module.
#[derive(Debug, Default)]
pub(crate) struct Faces {
    /// By the number of the font.
    pub(crate) sfnts: Files<Sfnt>,
    /// By a number of their own, after those of our own faces.
    pub(crate) cffs: Files<Face>,
    next: u32,
    far: Option<Rc<truetype::Font<&'static [u8]>>>,
    pub(crate) draft: Option<Draft>,
    maps: Vec<Rc<CMap>>,
    ranges: usize,
    /// Where the predefined ones among them are.
    predefined: BTreeMap<Vec<u8>, u32>,
    characters: BTreeMap<Vec<u8>, Option<Rc<Characters>>>,
}

impl Faces {
    /// A number for one more CFF font.
    pub(crate) fn number(&mut self) -> Result<u32, Error> {
        self.next = self.next.checked_add(1).ok_or(Error::LimitCheck)?;
        Ok(self.next)
    }

    pub(crate) fn far(&mut self) -> Result<Rc<truetype::Font<&'static [u8]>>, Error> {
        if self.far.is_none() {
            let font = truetype::Font::parse(FAR).map_err(|_e| Error::InvalidFont)?;
            self.far = Some(Rc::new(font));
        }
        self.far.clone().ok_or(Error::InvalidFont)
    }

    /// The map with that number.
    pub(crate) fn map(&self, number: u32) -> Option<Rc<CMap>> {
        self.maps.get(usize::try_from(number).ok()?).cloned()
    }

    fn add(&mut self, map: CMap) -> Result<u32, Error> {
        // A space of codes is a little more than a range, and what is there of every map is some more.
        let spaces = map.spaces.len().saturating_mul(2);
        self.ranges =
            self.ranges.saturating_add(map.ranges.len()).saturating_add(spaces).saturating_add(8);
        if self.ranges > MAX_RANGES {
            return Err(Error::LimitCheck);
        }
        let number = u32::try_from(self.maps.len()).map_err(|_e| Error::LimitCheck)?;
        self.maps.push(Rc::new(map));
        Ok(number)
    }

    /// The number of the map that the program has said, which writes downwards if `vertical`; none if it said none of the
    /// kind that selects glyphs. And how many ranges it has.
    pub(crate) fn finished(&mut self, vertical: bool) -> Result<Option<(u32, usize)>, Error> {
        let Some(draft) = self.draft.take() else { return Ok(None) };
        let built = CMap::build(draft.base.as_deref(), &draft.spaces, &draft.ranges, vertical);
        let Some(map) = built else { return Ok(None) };
        let ranges = map.ranges.len().saturating_add(map.spaces.len());
        Ok(Some((self.add(map)?, ranges)))
    }

    /// The number of the predefined map called `name`, if there is one and it was unpacked.
    pub(crate) fn unpacked(&self, name: &[u8]) -> Option<u32> {
        self.predefined.get(name).copied()
    }

    /// Notes `map` as the predefined one called `name`: its number.
    pub(crate) fn keep_predefined(&mut self, name: &[u8], map: CMap) -> Result<u32, Error> {
        let number = self.add(map)?;
        self.predefined.insert(name.to_vec(), number);
        Ok(number)
    }

    /// What the glyphs of Adobe's collection `ordering` say, and how many ranges that took.
    pub(crate) fn characters(&mut self, ordering: &[u8]) -> (Option<Rc<Characters>>, usize) {
        if let Some(found) = self.characters.get(ordering) {
            return (found.clone(), 0);
        }
        let made = Characters::of(ordering).map(Rc::new);
        let count = made.as_ref().map_or(0, |c| c.count());
        // Only what there is: the names a program can think of have no end.
        if made.is_some() {
            self.characters.insert(ordering.to_vec(), made.clone());
        }
        (made, count)
    }
}

/// The first Japanese printers' map in Shift-JIS has the name that says no more than that; among those of PDF is its
/// successor, which selects the same glyphs but for a few that Microsoft added.
pub(crate) fn as_known(name: &[u8]) -> &[u8] {
    match name {
        b"RKSJ-H" => b"90ms-RKSJ-H",
        b"RKSJ-V" => b"90ms-RKSJ-V",
        _ => name,
    }
}

/// The collection of Adobe's of which the predefined map `name` selects glyphs.
pub(crate) fn ordering(name: &[u8]) -> Option<&'static [u8]> {
    mainsheet_cmap::ordering(as_known(name))
}
