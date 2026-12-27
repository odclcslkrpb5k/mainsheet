//! Fonts whose glyphs go by numbers in a character collection (`CIDFont`, §5.11.1): where such a glyph is, and the fonts of
//! that kind that stand in for those a program only names.

use std::borrow::Cow;
use std::rc::Rc;

use mainsheet_cmap::{Characters, Width};
use mainsheet_font::type1::{self, Charstrings};
use mainsheet_font::{Fuel, truetype};
use mainsheet_raster::{Point, Transform};

use super::font::{self, entry};
use super::{fontset, glyph, put};
use crate::error::Error;
use crate::fonts::{self, Key, Shape};
use crate::machine::{Halt, Machine};
use crate::memory::Memory;
use crate::object::{DictId, Object, Part};
use crate::outlines::{self, Drawn, TrueType};

/// The category of them among the resources.
pub(super) const CID_FONT: &str = "CIDFont";

/// The key that says that a font of ours stands in for this one; no program can come upon it by chance.
const FAR_KEY: &str = "%far";

/// Draws glyph `cid` of `font`, of the `CIDFontType` `kind`, and keeps it.
pub(super) fn outline(
    m: &mut Machine<'_>,
    font: DictId,
    (number, kind): (u32, i32),
    cid: u32,
) -> Result<Rc<Shape>, Halt> {
    let units = m.fonts.units(number)?;
    let most = m.work_left().min(fonts::MAX_WORK);
    let mut fuel = Fuel::new(most);
    let characters = characters(m, font)?;
    let text = characters.as_ref().and_then(|c| c.said(cid)).and_then(char::from_u32);
    let drawn = if entry(m, font, FAR_KEY)?.is_some() {
        let width = characters.map_or(Width::Own, |c| c.width(cid));
        of_stand_in(m, text, width, &mut fuel).map_err(Halt::Error)
    } else {
        match kind {
            0 => of_type1(m, font, cid, &mut fuel),
            2 => of_truetype(m, font, number, cid, &mut fuel),
            _ => Err(Error::InvalidFont.into()),
        }
    };
    m.charge(most.saturating_sub(fuel.remaining()))?;
    let key = Object::Int(i32::try_from(cid).unwrap_or(0));
    let metrics = glyph::metrics(m, font, key)?;
    let drawn = drawn?.with(metrics);
    Ok(m.fonts.keep(number, Key::Cid(cid), drawn.glyph(&units, text), drawn.advance))
}

/// What the glyphs of `font` say, if they are of one of Adobe's collections.
fn characters(m: &mut Machine<'_>, font: DictId) -> Result<Option<Rc<Characters>>, Halt> {
    let Some(Object::Dict { id, .. }) = entry(m, font, "CIDSystemInfo")? else { return Ok(None) };
    let Some(Object::String { part, .. }) = entry(m, id, "Ordering")? else { return Ok(None) };
    // Longer names there are none.
    let name = m.memory.bytes(part.head(8)).to_vec();
    let (found, ranges) = m.fonts.faces.characters(&name);
    m.charge(u64::try_from(ranges).unwrap_or(u64::MAX).saturating_mul(16))?;
    Ok(found)
}

// --- stand-ins ---

/// `/CIDSystemInfo` for Adobe's collection `ordering`.
pub(super) fn system_info(m: &mut Machine<'_>, ordering: &[u8]) -> Result<Object, Error> {
    system_info_of(m, b"Adobe", ordering)
}

pub(super) fn system_info_of(
    m: &mut Machine<'_>,
    registry: &[u8],
    ordering: &[u8],
) -> Result<Object, Error> {
    let global = m.state.global;
    let info = m.memory.new_dict(3, global)?;
    for (name, text) in [("Registry", registry), ("Ordering", ordering)] {
        let text = Object::string(m.memory.string(text, global)?);
        put(&mut m.memory, info, name, text)?;
    }
    put(&mut m.memory, info, "Supplement", Object::Int(0))?;
    Ok(Object::dict(info))
}

/// The collection that a font called `name` is most likely of: by what the names of the fonts say that such printers have.
fn ordering_by_name(name: &[u8]) -> &'static [u8] {
    /// Parts of names, in lower case, and what they say; what says nothing is Japanese, as the first of them were.
    const SAYS: [(&[&str], &[u8]); 3] = [
        (&["song", "heiti", "fangsong", "kaiti", "simhei", "stsong", "gb1", "sinkai"], b"GB1"),
        (&["msung", "mhei", "mkai", "mingliu", "msjh", "cns1"], b"CNS1"),
        (
            &["hysmyeongjo", "hygothic", "hyrgothic", "batang", "gulim", "dotum", "korea1"],
            b"Korea1",
        ),
    ];
    let name = String::from_utf8_lossy(name.get(..128).unwrap_or(name)).to_ascii_lowercase();
    let fits = |(words, _): &&(&[&str], &[u8])| words.iter().any(|w| name.contains(w));
    SAYS.iter().find(fits).map_or(b"Japan1", |(_, ordering)| *ordering)
}

/// A font that stands in for the one called `key`, whose glyphs are of `ordering` if anything says so.
pub(super) fn stand_in(
    m: &mut Machine<'_>,
    key: Object,
    ordering: Option<&'static [u8]>,
) -> Result<Object, Halt> {
    let name = match key {
        Object::Name { id, .. } => m.memory.name_text(id).to_vec(),
        _ => Vec::new(),
    };
    let info = system_info(m, ordering.unwrap_or_else(|| ordering_by_name(&name)))?;
    let global = m.state.global;
    let id = m.memory.new_dict(9, global)?;
    let matrix = m.memory.new_array(6, global)?;
    m.write_matrix(matrix, &Transform::IDENTITY)?;
    // As high and as deep as those fonts say they are.
    let bounds = [0.0, -0.12, 1.0, 0.88].map(Object::Real);
    let bounds = m.memory.array(&bounds, global)?;
    for (name, value) in [
        ("CIDFontType", Object::Int(2)),
        ("CIDFontName", key),
        ("CIDSystemInfo", info),
        ("FontMatrix", Object::array(matrix)),
        ("FontBBox", Object::array(bounds)),
        (FAR_KEY, Object::Bool(true)),
    ] {
        put(&mut m.memory, id, name, value)?;
    }
    let font = Object::dict(id);
    font::number(m, id)?;
    Ok(font)
}

/// The glyph of the font that stands in for all others that shows `text`, as wide as those are.
fn of_stand_in(
    m: &mut Machine<'_>,
    text: Option<char>,
    width: Width,
    fuel: &mut Fuel,
) -> Result<Drawn, Error> {
    let far = m.fonts.faces.far()?;
    let kinds = [truetype::CmapKind::WindowsUnicode, truetype::CmapKind::Unicode];
    let glyph = text.and_then(|t| kinds.into_iter().find_map(|k| far.lookup(k, t.into())));
    let font = TrueType { memory: &m.memory, font: &far, directory: None, metrics: 0 };
    let drawn = font.drawn(glyph.unwrap_or(0), fuel)?;
    let wide = match width {
        Width::Own => return Ok(drawn),
        Width::Half => 0.5,
        Width::Whole => 1.0,
    };
    // Narrower if it takes more than that, and in the middle if less.
    let by = if drawn.advance.x > wide { wide / drawn.advance.x } else { 1.0 };
    let beside = (wide - drawn.advance.x * by) / 2.0;
    let drawn = drawn.under(&Transform::new(by, 0.0, 0.0, 1.0, beside, 0.0));
    let advance = Point::new(wide, 0.0);
    Ok(drawn.with(Some(outlines::Metrics { bearing: None, advance })))
}

// --- a program's own ---

/// Strings one after the other, as one: a font's data may be in several, each no longer than a string can be.
struct Pieces {
    /// Where each begins, and it.
    all: Vec<(usize, Part)>,
    length: usize,
}

impl Pieces {
    fn of(m: &mut Machine<'_>, data: Option<Object>) -> Result<Self, Halt> {
        let parts = match data {
            Some(Object::String { part, .. }) => vec![part],
            Some(Object::Array { part, .. }) => {
                m.charge(part.len().into())?;
                let part = |o: &Object| match o {
                    Object::String { part, .. } => Ok(*part),
                    _ => Err(Error::InvalidFont),
                };
                m.memory.items(part_of(data)?).iter().map(part).collect::<Result<_, _>>()?
            }
            _ => return Err(Error::InvalidFont.into()),
        };
        let mut length = 0usize;
        let mut all = Vec::new();
        for part in parts.into_iter().filter(|p| !p.is_empty()) {
            all.push((length, part));
            length = length.saturating_add(usize::try_from(part.len()).unwrap_or(usize::MAX));
        }
        Ok(Self { all, length })
    }

    /// The `count` bytes from `at` on.
    fn bytes<'m>(&self, memory: &'m Memory, at: usize, count: usize) -> Option<Cow<'m, [u8]>> {
        let end = at.checked_add(count).filter(|end| *end <= self.length)?;
        let first = self.all.partition_point(|(begins, _)| *begins <= at).checked_sub(1)?;
        let mut out = Vec::new();
        for (begins, part) in self.all.get(first..)?.iter().take_while(|(b, _)| *b < end) {
            let length = usize::try_from(part.len()).ok()?;
            let from = at.saturating_sub(*begins).min(length);
            let to = end.saturating_sub(*begins).min(length);
            let of = u32::try_from(to.checked_sub(from)?).ok()?;
            let piece = memory.bytes(part.part(u32::try_from(from).ok()?, of)?);
            if piece.len() == count {
                return Some(Cow::Borrowed(piece));
            }
            out.extend_from_slice(piece);
        }
        Some(Cow::Owned(out))
    }

    /// The number of `size` bytes at `at`.
    fn number(&self, memory: &Memory, at: usize, size: usize) -> Option<usize> {
        if size == 0 {
            return Some(0);
        }
        // Four bytes are the most that anything here has.
        let bytes = self.bytes(memory, at, size.min(4))?;
        usize::try_from(mainsheet_cmap::number(&bytes)).ok()
    }
}

fn part_of(object: Option<Object>) -> Result<Part, Error> {
    match object {
        Some(Object::Array { part, .. }) => Ok(part),
        _ => Err(Error::InvalidFont),
    }
}

/// The number that `font` has under `name`, or `usual`.
fn size(m: &mut Machine<'_>, font: DictId, name: &str, usual: usize) -> Result<usize, Error> {
    match entry(m, font, name)? {
        Some(Object::Int(value)) => usize::try_from(value).map_err(|_e| Error::InvalidFont),
        _ => Ok(usual),
    }
}

/// Where the subroutines of a font are.
enum Subroutines {
    None,
    /// Strings in an array.
    Array(Part),
    /// In the font's data: where the list of their places is, how long each entry is, and how many there are.
    Listed {
        at: usize,
        size: usize,
        count: usize,
    },
}

/// One of the fonts that a font with a character collection is made of.
struct Program<'m> {
    memory: &'m Memory,
    data: &'m Pieces,
    subroutines: Subroutines,
    skip: Option<usize>,
}

impl Program<'_> {
    fn plain(&self, bytes: &[u8]) -> Vec<u8> {
        type1::charstring(bytes, self.skip).into_owned()
    }
}

impl Charstrings for Program<'_> {
    fn subroutine(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        match self.subroutines {
            Subroutines::None => None,
            Subroutines::Array(part) => {
                let found = self.memory.item(part, u32::try_from(index).ok()?)?;
                let Object::String { part, .. } = found else { return None };
                Some(Cow::Owned(self.plain(self.memory.bytes(part))))
            }
            Subroutines::Listed { at, size, count } => {
                let at = at.checked_add(index.checked_mul(size)?).filter(|_| index < count)?;
                let from = self.data.number(self.memory, at, size)?;
                let to = self.data.number(self.memory, at.checked_add(size)?, size)?;
                let bytes = self.data.bytes(self.memory, from, to.checked_sub(from)?)?;
                Some(Cow::Owned(self.plain(&bytes)))
            }
        }
    }

    /// Accents are made of two glyphs by their names, and there are none here.
    fn named(&self, _name: &[u8]) -> Option<Cow<'_, [u8]>> {
        None
    }
}

/// Glyph `cid` of a font of `CIDFontType` 0: charstrings, each with a font of its own out of `FDArray`.
fn of_type1(m: &mut Machine<'_>, font: DictId, cid: u32, fuel: &mut Fuel) -> Result<Drawn, Halt> {
    if let Some(face) = fontset::face(m, font)? {
        let cid = u16::try_from(cid).map_err(|_e| Error::InvalidFont)?;
        let drawn = outlines::of_cff(&face, face.glyph_by_cid(cid).unwrap_or(0), fuel)?;
        return Ok(drawn);
    }
    let of_font = size(m, font, "FDBytes", 0)?;
    if of_font > 4 {
        return Err(Error::InvalidFont.into());
    }
    let cid = usize::try_from(cid).map_err(|_e| Error::InvalidFont)?;
    let directory = entry(m, font, "GlyphDirectory")?;
    let (number, bytes, data) = if directory.is_some() {
        let found = in_directory(m, directory, cid).or_else(|| in_directory(m, directory, 0));
        let bytes = found.map(|part| m.memory.bytes(part).to_vec()).ok_or(Error::InvalidFont)?;
        let (number, glyph) = bytes.split_at_checked(of_font).ok_or(Error::InvalidFont)?;
        let number = usize::try_from(mainsheet_cmap::number(number)).unwrap_or(0);
        (number, glyph.to_vec(), Pieces { all: Vec::new(), length: 0 })
    } else {
        let data = entry(m, font, "GlyphData")?;
        let data = Pieces::of(m, data)?;
        let of_place = size(m, font, "GDBytes", 0)?;
        let map = size(m, font, "CIDMapOffset", 0)?;
        let count = size(m, font, "CIDCount", 0)?;
        let each = of_font.saturating_add(of_place);
        // Which font, where the glyph begins, and where the next one does; nothing for one that is not there.
        let place = |cid: usize| {
            let at = map.checked_add(cid.checked_mul(each)?).filter(|_| cid < count)?;
            let number = data.number(&m.memory, at, of_font)?;
            let from = data.number(&m.memory, at.checked_add(of_font)?, of_place)?;
            let next = at.checked_add(each)?.checked_add(of_font)?;
            let to = data.number(&m.memory, next, of_place)?;
            Some((number, from, to.checked_sub(from)?)).filter(|(.., length)| *length > 0)
        };
        let found = place(cid).or_else(|| place(0)).ok_or(Error::InvalidFont)?;
        let (number, from, length) = found;
        let bytes = data.bytes(&m.memory, from, length).ok_or(Error::InvalidFont)?.into_owned();
        (number, bytes, data)
    };
    fuel.spend(u64::try_from(bytes.len()).unwrap_or(u64::MAX)).map_err(|_e| Error::InvalidFont)?;
    let fonts = part_of(entry(m, font, "FDArray")?)?;
    let number = u32::try_from(number).unwrap_or(u32::MAX);
    let Some(Object::Dict { id: of, .. }) = m.memory.item(fonts, number) else {
        return Err(Error::InvalidFont.into());
    };
    let Some(Object::Dict { id: private, .. }) = entry(m, of, "Private")? else {
        return Err(Error::InvalidFont.into());
    };
    let skip = glyph::skip(entry(m, private, "lenIV")?)?;
    let subroutines = match entry(m, private, "Subrs")? {
        Some(Object::Array { part, .. }) => Subroutines::Array(part),
        _ => match size(m, private, "SubrCount", 0)? {
            0 => Subroutines::None,
            count => Subroutines::Listed {
                at: size(m, private, "SubrMapOffset", 0)?,
                size: size(m, private, "SDBytes", 0)?,
                count,
            },
        },
    };
    let matrix = font::matrix(m, of)?;
    let program = Program { memory: &m.memory, data: &data, subroutines, skip };
    let plain = program.plain(&bytes);
    Ok(outlines::of_charstring(&program, &plain, fuel)?.under(&matrix))
}

fn in_directory(m: &Machine<'_>, directory: Option<Object>, at: usize) -> Option<Part> {
    let at = u32::try_from(at).ok()?;
    let found = match directory? {
        Object::Dict { id, .. } => m.memory.peek(id, Object::Int(i32::try_from(at).ok()?)),
        Object::Array { part, .. } => m.memory.item(part, at),
        _ => None,
    };
    if let Some(Object::String { part, .. }) = found { Some(part) } else { None }
}

/// Glyph `cid` of a font of `CIDFontType` 2: a TrueType font, and a map to its glyphs.
fn of_truetype(
    m: &mut Machine<'_>,
    font: DictId,
    number: u32,
    cid: u32,
    fuel: &mut Fuel,
) -> Result<Drawn, Halt> {
    let map = entry(m, font, "CIDMap")?;
    let glyph = match map {
        None | Some(Object::Null) => Some(cid),
        Some(Object::Int(offset)) => cid.checked_add_signed(offset),
        Some(Object::Dict { id, .. }) => {
            let key = Object::Int(i32::try_from(cid).unwrap_or(-1));
            match m.memory.get(id, key) {
                Some(Object::Int(glyph)) => u32::try_from(glyph).ok(),
                _ => None,
            }
        }
        _ => {
            let each = size(m, font, "GDBytes", 2)?;
            let pieces = Pieces::of(m, map)?;
            let at = usize::try_from(cid).ok().and_then(|c| c.checked_mul(each));
            at.and_then(|at| pieces.number(&m.memory, at, each)).and_then(|g| u32::try_from(g).ok())
        }
    };
    let glyph = glyph.and_then(|g| u16::try_from(g).ok()).unwrap_or(0);
    glyph::of_truetype(m, font, number, glyph, fuel)
}
