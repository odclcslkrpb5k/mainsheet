//! TrueType fonts (`glyf` outlines): the tables a renderer needs, read from hostile data.
//!
//! A font is checked once, when it is parsed: the tables it needs must exist and lie inside the
//! data. Glyphs are read on demand, each under the caller's [`Fuel`]; a composite glyph's
//! components nest at most [`MAX_COMPOSITE_DEPTH`] deep, so a glyph that includes itself ends
//! there. Hinting instructions are skipped, never run.

use std::collections::BTreeMap;

use mainsheet_bytes::Reader;

use crate::tables::STANDARD_ORDER;
use crate::{Error, Fuel, Op, Outline, Point};

/// How deep composite glyphs may nest. Real fonts use one or two levels (an accented letter is a
/// base and an accent); a cycle is caught here.
pub const MAX_COMPOSITE_DEPTH: u32 = 8;

/// Points in one glyph, composites included: the most `maxp` allows any glyph (16 bits).
const MAX_POINTS: usize = 65_535;

// `glyf` simple-glyph flags (OpenType spec, "glyf" table).
const ON_CURVE: u8 = 0x01;
const X_SHORT: u8 = 0x02;
const Y_SHORT: u8 = 0x04;
const REPEAT: u8 = 0x08;
const X_SAME_OR_POSITIVE: u8 = 0x10;
const Y_SAME_OR_POSITIVE: u8 = 0x20;

// Composite-glyph flags.
const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
const ARGS_ARE_XY_VALUES: u16 = 0x0002;
const WE_HAVE_A_SCALE: u16 = 0x0008;
const MORE_COMPONENTS: u16 = 0x0020;
const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;
const USE_MY_METRICS: u16 = 0x0200;

/// The sfnt versions of a TrueType font: 1.0 and Apple's `true`.
pub(crate) const VERSION_1: u32 = 0x0001_0000;
pub(crate) const VERSION_TRUE: u32 = u32::from_be_bytes(*b"true");

/// The tag of a collection of fonts, instead of a version.
const COLLECTION: u32 = u32::from_be_bytes(*b"ttcf");

/// What every `head` table has at its twelfth byte.
const HEAD_MAGIC: u32 = 0x5F0F_3CF5;

/// The units an em may have (OpenType spec, `head`).
const UNITS_PER_EM: std::ops::RangeInclusive<u16> = 16..=16384;

/// The versions of `post` that name the glyphs: all in the standard order, or each.
const POST_STANDARD: u32 = 0x0001_0000;
const POST_NAMED: u32 = 0x0002_0000;

/// A table's place in the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Span {
    pub(crate) offset: usize,
    pub(crate) len: usize,
}

/// A character map the font has, by platform and encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmapKind {
    /// Platform 3, encoding 1: Unicode BMP.
    WindowsUnicode,
    /// Platform 3, encoding 0: symbol fonts, codes 0xF000–0xF0FF (or 0x00–0xFF).
    WindowsSymbol,
    /// Platform 1, encoding 0: Mac Roman codes.
    MacRoman,
    /// Platform 0 (any encoding), or platform 3 encoding 10: Unicode.
    Unicode,
}

/// Where the glyphs of a font are: in its own tables, or wherever else the caller has them.
pub trait Glyphs {
    /// The data of glyph `gid`, as `glyf` would have it; empty for one with no outline.
    ///
    /// # Errors
    /// [`Error::Malformed`] or [`Error::Truncated`] if there is none.
    fn data(&self, gid: u16) -> Result<&[u8], Error>;

    /// Its left side bearing, in font units, if anything says.
    fn bearing(&self, gid: u16) -> Option<i16>;
}

/// The outline of glyph `gid` of `glyphs`, in font units.
///
/// # Errors
/// [`Error::TooDeep`] for composites nested past the limit, [`Error::Exhausted`] when the
/// fuel runs out, [`Error::Truncated`] or [`Error::Malformed`] for bad data.
pub fn outline(glyphs: &impl Glyphs, gid: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
    let mut outline = Outline::default();
    let mut points = 0usize;
    let left = left_of_origin(glyphs, gid, 0, fuel)?;
    let at = Affine { e: -left, ..Affine::IDENTITY };
    add_glyph(glyphs, gid, at, 0, fuel, &mut outline, &mut points)?;
    Ok(outline)
}

/// A parsed TrueType font over its bytes `D` (a slice, or owned bytes).
#[derive(Debug, Clone)]
pub struct Font<D> {
    data: D,
    glyf: Span,
    loca: Span,
    long_offsets: bool,
    glyphs: u16,
    units_per_em: u16,
    hmtx: Span,
    long_metrics: u16,
    cmaps: Vec<(CmapKind, Span)>,
    post: Span,
}

/// The `len` bytes at `offset` of `data`, or [`Error::Truncated`].
pub(crate) fn slice(data: &[u8], span: Span) -> Result<&[u8], Error> {
    let end = span.offset.checked_add(span.len).ok_or(Error::Truncated)?;
    data.get(span.offset..end).ok_or(Error::Truncated)
}

pub(crate) fn i16_at(r: &mut Reader<'_>) -> Result<i16, Error> {
    Ok(i16::from_be_bytes(r.array::<2>()?))
}

/// A 2.14 fixed-point number.
fn f2dot14(r: &mut Reader<'_>) -> Result<f64, Error> {
    Ok(f64::from(i16_at(r)?) / 16384.0)
}

/// The tables of a font, by name.
type Tables = Vec<([u8; 4], Span)>;

/// The version of the font with this number in a collection, or of the one font there is, and what follows it.
pub(crate) fn version(bytes: &[u8], index: u32) -> Result<(u32, Reader<'_>), Error> {
    let mut r = Reader::new(bytes);
    let mut version = r.u32_be()?;
    if version == COLLECTION {
        // The places of its fonts follow the collection's version and their count.
        r.skip(4)?;
        // (One that says it has none is read all the same if its first is there: PDF's own way.)
        if r.u32_be()? <= index && index != 0 {
            return Err(Error::Truncated);
        }
        let index = usize::try_from(index).map_err(|_e| Error::Truncated)?;
        r.skip(index.checked_mul(4).ok_or(Error::Truncated)?)?;
        let place = usize::try_from(r.u32_be()?).map_err(|_e| Error::Truncated)?;
        r.seek(place)?;
        version = r.u32_be()?;
    } else if index != 0 {
        return Err(Error::Truncated);
    }
    Ok((version, r))
}

/// The tables of a font, which are listed behind its version. Whether they lie within the data is not looked at.
pub(crate) fn directory(mut r: Reader<'_>) -> Result<Tables, Error> {
    let tables = r.u16_be()?;
    r.skip(6)?;
    let mut found = Vec::new();
    for _ in 0..tables {
        let tag = r.array::<4>()?;
        r.skip(4)?;
        let offset = usize::try_from(r.u32_be()?).map_err(|_e| Error::Truncated)?;
        let len = usize::try_from(r.u32_be()?).map_err(|_e| Error::Truncated)?;
        found.push((tag, Span { offset, len }));
    }
    Ok(found)
}

impl<D: AsRef<[u8]>> Font<D> {
    /// Parses the table directory and the tables a renderer needs.
    ///
    /// # Errors
    /// [`Error::Unsupported`] for a CFF-flavoured font; [`Error::Malformed`] or
    /// [`Error::Truncated`] when a needed table is missing or lies outside the data.
    pub fn parse(data: D) -> Result<Self, Error> {
        Self::read(data, 0, true)
    }

    /// The same, of a collection the font with this number, counted from 0.
    ///
    /// # Errors
    /// As [`Font::parse`], and [`Error::Truncated`] if there are not so many.
    pub fn parse_at(data: D, index: u32) -> Result<Self, Error> {
        Self::read(data, index, true)
    }

    /// The same for a font whose glyphs may be elsewhere ([`Glyphs`]): only the header has to be there.
    ///
    /// # Errors
    /// As [`Font::parse`].
    pub fn parse_header(data: D) -> Result<Self, Error> {
        Self::read(data, 0, false)
    }

    fn read(data: D, index: u32, is_whole: bool) -> Result<Self, Error> {
        let bytes = data.as_ref();
        let (version, rest) = version(bytes, index)?;
        if version != VERSION_1 && version != VERSION_TRUE {
            return Err(Error::Unsupported);
        }
        let find = directory(rest)?;
        let table = |tag: &[u8; 4]| -> Result<Span, Error> {
            let span =
                find.iter().find(|(t, _)| t == tag).map(|&(_, s)| s).ok_or(Error::Malformed)?;
            slice(bytes, span).map(|_| span)
        };
        let needed = |tag: &[u8; 4]| match table(tag) {
            Err(_) if !is_whole => Ok(Span::default()),
            found => found,
        };
        let head = table(b"head")?;
        let mut h = Reader::new(slice(bytes, head)?);
        h.skip(12)?;
        let magic = h.u32_be()?;
        h.skip(2)?;
        let units_per_em = h.u16_be()?;
        let sound = UNITS_PER_EM.contains(&units_per_em);
        if magic != HEAD_MAGIC && !sound {
            // What is here is not the header: the tables are not where they are said to be.
            return Err(Error::Malformed);
        }
        h.skip(30)?;
        let long_offsets = i16_at(&mut h)? != 0;
        // The number that `table` has after so many bytes.
        let count = |tag: &[u8; 4], after: usize| -> Result<u16, Error> {
            let span = needed(tag)?;
            if span.len == 0 && !is_whole {
                return Ok(0);
            }
            let mut r = Reader::new(slice(bytes, span)?);
            r.skip(after)?;
            Ok(r.u16_be()?)
        };
        let glyphs = count(b"maxp", 4)?;
        let long_metrics = count(b"hhea", 34)?;
        let (glyf, loca) = (needed(b"glyf")?, needed(b"loca")?);
        let hmtx = table(b"hmtx").unwrap_or_default();
        let cmaps =
            table(b"cmap").ok().and_then(|cmap| read_cmaps(bytes, cmap).ok()).unwrap_or_default();
        let post = table(b"post").unwrap_or_default();
        Ok(Self {
            data,
            glyf,
            loca,
            long_offsets,
            glyphs,
            units_per_em: if sound { units_per_em } else { 1000 },
            hmtx,
            long_metrics,
            cmaps,
            post,
        })
    }

    /// Font units per em: what a glyph's coordinates are divided by to make text space.
    #[must_use]
    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    #[must_use]
    pub fn glyph_count(&self) -> u16 {
        self.glyphs
    }

    /// The character maps the font has, in the order it lists them.
    pub fn cmaps(&self) -> impl Iterator<Item = CmapKind> + '_ {
        self.cmaps.iter().map(|(k, _)| *k)
    }

    /// The glyph `code` maps to in the font's `kind` character map, if it has one and maps it.
    #[must_use]
    pub fn lookup(&self, kind: CmapKind, code: u32) -> Option<u16> {
        let span = self.cmaps.iter().find(|(k, _)| *k == kind)?.1;
        let gid = cmap_lookup(slice(self.data.as_ref(), span).ok()?, code)?;
        (gid != 0 && gid < self.glyphs).then_some(gid)
    }

    /// The names the font gives its glyphs, each with the first glyph that has it; empty if it gives none.
    #[must_use]
    pub fn names(&self) -> BTreeMap<&[u8], u16> {
        self.read_names().unwrap_or_default()
    }

    fn read_names(&self) -> Option<BTreeMap<&[u8], u16>> {
        let table = slice(self.data.as_ref(), self.post).ok()?;
        let mut r = Reader::new(table);
        let version = r.u32_be().ok()?;
        let standard =
            || (0..=u16::MAX).zip(&STANDARD_ORDER).map(|(gid, name)| (name.as_bytes(), gid));
        if version == POST_STANDARD {
            return Some(standard().filter(|(_, gid)| *gid < self.glyphs).collect());
        }
        if version != POST_NAMED {
            return None;
        }
        r.seek(32).ok()?;
        let count = r.u16_be().ok()?.min(self.glyphs);
        let indices: Vec<u16> = (0..count).map_while(|_| r.u16_be().ok()).collect();
        // The names that are not standard follow, each after its length.
        let own: Vec<&[u8]> = std::iter::from_fn(|| {
            let length = r.array::<1>().ok()?;
            r.take(usize::from(length[0])).ok()
        })
        .collect();
        let mut names = BTreeMap::new();
        for (gid, index) in (0..=u16::MAX).zip(indices) {
            let index = usize::from(index);
            let name = match STANDARD_ORDER.get(index) {
                Some(name) => Some(name.as_bytes()),
                None => index.checked_sub(STANDARD_ORDER.len()).and_then(|i| own.get(i)).copied(),
            };
            if let Some(name) = name {
                names.entry(name).or_insert(gid);
            }
        }
        Some(names)
    }

    /// The advance width of glyph `gid`, in font units.
    #[must_use]
    pub fn advance(&self, gid: u16) -> Option<u16> {
        let last = self.long_metrics.checked_sub(1)?;
        let index = usize::from(gid.min(last)).checked_mul(4)?;
        let table = slice(self.data.as_ref(), self.hmtx).ok()?;
        let mut r = Reader::new(table);
        r.seek(index).ok()?;
        r.u16_be().ok()
    }

    /// The byte range of glyph `gid` in `glyf`; empty for a glyph with no outline.
    fn glyph_data(&self, gid: u16) -> Result<&[u8], Error> {
        if gid >= self.glyphs {
            return Err(Error::Malformed);
        }
        let loca = slice(self.data.as_ref(), self.loca)?;
        let mut r = Reader::new(loca);
        let (start, end) = if self.long_offsets {
            r.seek(usize::from(gid).checked_mul(4).ok_or(Error::Truncated)?)?;
            (r.u32_be()?, r.u32_be()?)
        } else {
            r.seek(usize::from(gid).checked_mul(2).ok_or(Error::Truncated)?)?;
            let (a, b) = (r.u16_be()?, r.u16_be()?);
            (u32::from(a).saturating_mul(2), u32::from(b).saturating_mul(2))
        };
        if end == start {
            return Ok(&[]);
        }
        let glyf = slice(self.data.as_ref(), self.glyf)?;
        let start = usize::try_from(start).map_err(|_e| Error::Truncated)?;
        // Some subsets keep their glyphs out of order: the next entry then says nothing of where this one
        // ends. As FreeType, it is read as far as it goes, and none past the table's end.
        let rest = glyf.get(start..).unwrap_or_default();
        let len = usize::try_from(end).ok().and_then(|end| end.checked_sub(start));
        Ok(len.and_then(|len| rest.get(..len)).unwrap_or(rest))
    }

    /// The outline of glyph `gid`, in font units.
    ///
    /// # Errors
    /// [`Error::TooDeep`] for composites nested past the limit, [`Error::Exhausted`] when the
    /// fuel runs out, [`Error::Truncated`] or [`Error::Malformed`] for bad data.
    pub fn outline(&self, gid: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
        outline(self, gid, fuel)
    }

    /// The left side bearing of glyph `gid`, in font units: with its advance, or in the list of those that
    /// share the last one.
    fn side_bearing(&self, gid: u16) -> Option<i16> {
        let table = slice(self.data.as_ref(), self.hmtx).ok()?;
        let (long, gid) = (usize::from(self.long_metrics), usize::from(gid));
        // Four bytes for each of the long ones, two for the others.
        let at = match gid.checked_sub(long) {
            None => gid.checked_mul(4)?.checked_add(2)?,
            Some(rest) => long.checked_mul(4)?.checked_add(rest.checked_mul(2)?)?,
        };
        let mut r = Reader::new(table);
        r.seek(at).ok()?;
        i16_at(&mut r).ok()
    }
}

impl<D: AsRef<[u8]>> Glyphs for Font<D> {
    fn data(&self, gid: u16) -> Result<&[u8], Error> {
        self.glyph_data(gid)
    }

    fn bearing(&self, gid: u16) -> Option<i16> {
        self.side_bearing(gid)
    }
}

/// How far left of the glyph's origin its coordinates begin: its least x, as it states it, less the side
/// bearing that `hmtx` gives it. As a rule 0; where it is not, `FreeType` moves the glyph by it, and so all
/// that use it draw it there.
fn left_of_origin(
    glyphs: &impl Glyphs,
    gid: u16,
    depth: u32,
    fuel: &mut Fuel,
) -> Result<f64, Error> {
    if depth > MAX_COMPOSITE_DEPTH {
        return Err(Error::TooDeep);
    }
    fuel.spend(1)?;
    let data = glyphs.data(gid)?;
    if data.is_empty() {
        return Ok(0.0);
    }
    let mut r = Reader::new(data);
    let contours = i16_at(&mut r)?;
    let least = i16_at(&mut r)?;
    r.skip(6)?;
    let mut more = contours < 0;
    while more {
        // A part may stand for the whole in this.
        fuel.spend(1)?;
        let part = Part::read(&mut r)?;
        if part.flags & USE_MY_METRICS != 0 {
            return left_of_origin(glyphs, part.glyph, depth.saturating_add(1), fuel);
        }
        more = part.flags & MORE_COMPONENTS != 0;
    }
    Ok(glyphs.bearing(gid).map_or(0.0, |bearing| f64::from(least) - f64::from(bearing)))
}

fn add_glyph(
    glyphs: &impl Glyphs,
    gid: u16,
    at: Affine,
    depth: u32,
    fuel: &mut Fuel,
    out: &mut Outline,
    points: &mut usize,
) -> Result<(), Error> {
    if depth > MAX_COMPOSITE_DEPTH {
        return Err(Error::TooDeep);
    }
    fuel.spend(1)?;
    let data = glyphs.data(gid)?;
    if data.is_empty() {
        return Ok(());
    }
    let mut r = Reader::new(data);
    let contours = i16_at(&mut r)?;
    r.skip(8)?;
    if contours >= 0 {
        simple(&mut r, contours.unsigned_abs(), at, fuel, out, points)
    } else {
        composite(glyphs, &mut r, at, depth, fuel, out, points)
    }
}

fn composite(
    glyphs: &impl Glyphs,
    r: &mut Reader<'_>,
    at: Affine,
    depth: u32,
    fuel: &mut Fuel,
    out: &mut Outline,
    points: &mut usize,
) -> Result<(), Error> {
    loop {
        fuel.spend(1)?;
        let part = Part::read(r)?;
        add_glyph(
            glyphs,
            part.glyph,
            part.place.then(at),
            depth.saturating_add(1),
            fuel,
            out,
            points,
        )?;
        if part.flags & MORE_COMPONENTS == 0 {
            return Ok(());
        }
    }
}

/// A part of a composite glyph: which glyph, and where it goes.
struct Part {
    flags: u16,
    glyph: u16,
    place: Affine,
}

impl Part {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let flags = r.u16_be()?;
        let glyph = r.u16_be()?;
        let (dx, dy) = if flags & ARG_1_AND_2_ARE_WORDS != 0 {
            (f64::from(i16_at(r)?), f64::from(i16_at(r)?))
        } else {
            let [a, b] = r.array::<2>()?;
            (f64::from(i8::from_be_bytes([a])), f64::from(i8::from_be_bytes([b])))
        };
        // Point-matching placement (args are point numbers) is rare; it is placed at the
        // origin rather than misread as an offset.
        let (dx, dy) = if flags & ARGS_ARE_XY_VALUES != 0 { (dx, dy) } else { (0.0, 0.0) };
        let (xx, xy, yx, yy) = if flags & WE_HAVE_A_SCALE != 0 {
            let s = f2dot14(r)?;
            (s, 0.0, 0.0, s)
        } else if flags & WE_HAVE_AN_X_AND_Y_SCALE != 0 {
            (f2dot14(r)?, 0.0, 0.0, f2dot14(r)?)
        } else if flags & WE_HAVE_A_TWO_BY_TWO != 0 {
            (f2dot14(r)?, f2dot14(r)?, f2dot14(r)?, f2dot14(r)?)
        } else {
            (1.0, 0.0, 0.0, 1.0)
        };
        let place = Affine { a: xx, b: xy, c: yx, d: yy, e: dx, f: dy };
        Ok(Self { flags, glyph, place })
    }
}

/// A 2×3 affine transform.
#[derive(Debug, Clone, Copy)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(&self, x: f64, y: f64) -> Point {
        Point::new(self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// `self` then `then`.
    fn then(&self, then: Self) -> Self {
        Self {
            a: self.a * then.a + self.b * then.c,
            b: self.a * then.b + self.b * then.d,
            c: self.c * then.a + self.d * then.c,
            d: self.c * then.b + self.d * then.d,
            e: self.e * then.a + self.f * then.c + then.e,
            f: self.e * then.b + self.f * then.d + then.f,
        }
    }
}

/// A simple glyph's contours, appended to `out` under `at`.
fn simple(
    r: &mut Reader<'_>,
    contours: u16,
    at: Affine,
    fuel: &mut Fuel,
    out: &mut Outline,
    points: &mut usize,
) -> Result<(), Error> {
    let mut ends = Vec::new();
    ends.try_reserve(usize::from(contours)).map_err(|_e| Error::Exhausted)?;
    for _ in 0..contours {
        ends.push(r.u16_be()?);
    }
    let count = match ends.last() {
        Some(&last) => usize::from(last).checked_add(1).ok_or(Error::Malformed)?,
        None => return Ok(()),
    };
    if ends.windows(2).any(|w| matches!(w, [a, b] if b <= a)) {
        return Err(Error::Malformed);
    }
    *points = points.checked_add(count).filter(|&p| p <= MAX_POINTS).ok_or(Error::Malformed)?;
    fuel.spend_usize(count)?;
    let instructions = usize::from(r.u16_be()?);
    r.skip(instructions)?;
    // Flags, with runs.
    let mut flags = Vec::with_capacity(count);
    while flags.len() < count {
        let flag = r.u8()?;
        flags.push(flag);
        if flag & REPEAT != 0 {
            let run = usize::from(r.u8()?);
            for _ in 0..run.min(count.saturating_sub(flags.len())) {
                flags.push(flag);
            }
        }
    }
    let coords = |r: &mut Reader<'_>, short: u8, same: u8| -> Result<Vec<i32>, Error> {
        let mut v = Vec::with_capacity(count);
        let mut at = 0i32;
        for &flag in &flags {
            if flag & short != 0 {
                let delta = i32::from(r.u8()?);
                at = if flag & same != 0 {
                    at.saturating_add(delta)
                } else {
                    at.saturating_sub(delta)
                };
            } else if flag & same == 0 {
                at = at.saturating_add(i32::from(i16_at(r)?));
            }
            v.push(at);
        }
        Ok(v)
    };
    let xs = coords(r, X_SHORT, X_SAME_OR_POSITIVE)?;
    let ys = coords(r, Y_SHORT, Y_SAME_OR_POSITIVE)?;
    let mut start = 0usize;
    for &end in &ends {
        let end = usize::from(end);
        let contour: Vec<(Point, bool)> = (start..=end)
            .filter_map(|i| {
                let (x, y, flag) = (xs.get(i)?, ys.get(i)?, flags.get(i)?);
                Some((at.apply(f64::from(*x), f64::from(*y)), flag & ON_CURVE != 0))
            })
            .collect();
        contour_ops(&contour, out);
        start = end.saturating_add(1);
    }
    Ok(())
}

fn midpoint(a: Point, b: Point) -> Point {
    Point::new(f64::midpoint(a.x, b.x), f64::midpoint(a.y, b.y))
}

/// One contour of on- and off-curve points as outline operations. Two off-curve points in a
/// row imply an on-curve point midway; a contour may start off the curve.
fn contour_ops(points: &[(Point, bool)], out: &mut Outline) {
    let (Some(&(first, first_on)), Some(&(last, last_on))) = (points.first(), points.last()) else {
        return;
    };
    // The start: the first on-curve point, or the last one, or between the first and last.
    let (start, rest): (Point, &[(Point, bool)]) = if first_on {
        (first, points.split_first().map_or(&[], |(_, rest)| rest))
    } else if last_on {
        (last, points.split_last().map_or(&[], |(_, rest)| rest))
    } else {
        (midpoint(first, last), points)
    };
    out.ops.push(Op::MoveTo(start));
    let mut control: Option<Point> = None;
    for &(p, on) in rest {
        match (control, on) {
            (None, true) => out.ops.push(Op::LineTo(p)),
            (None, false) => control = Some(p),
            (Some(c), true) => {
                out.ops.push(Op::QuadTo(c, p));
                control = None;
            }
            (Some(c), false) => {
                out.ops.push(Op::QuadTo(c, midpoint(c, p)));
                control = Some(p);
            }
        }
    }
    // Back to the start: a curve if a control point is pending; a straight line is the close.
    if let Some(c) = control {
        out.ops.push(Op::QuadTo(c, start));
    }
    out.ops.push(Op::Close);
}

/// The character maps listed in `cmap`, of the kinds a renderer uses, first of each kind.
fn read_cmaps(data: &[u8], cmap: Span) -> Result<Vec<(CmapKind, Span)>, Error> {
    let table = slice(data, cmap)?;
    let mut r = Reader::new(table);
    r.skip(2)?;
    let count = r.u16_be()?;
    let mut found: Vec<(CmapKind, Span)> = Vec::new();
    for _ in 0..count {
        let (platform, encoding) = (r.u16_be()?, r.u16_be()?);
        let offset = usize::try_from(r.u32_be()?).map_err(|_e| Error::Truncated)?;
        let kind = match (platform, encoding) {
            (3, 1) => CmapKind::WindowsUnicode,
            (3, 0) => CmapKind::WindowsSymbol,
            (1, 0) => CmapKind::MacRoman,
            (0, _) | (3, 10) => CmapKind::Unicode,
            _ => continue,
        };
        if found.iter().any(|(k, _)| *k == kind) {
            continue;
        }
        let at = cmap.offset.checked_add(offset).ok_or(Error::Truncated)?;
        let len = cmap.len.checked_sub(offset).ok_or(Error::Truncated)?;
        found.push((kind, Span { offset: at, len }));
    }
    Ok(found)
}

/// The glyph a subtable maps `code` to (formats 0, 4, 6 and 12); `None` if it maps nothing.
pub(crate) fn cmap_lookup(table: &[u8], code: u32) -> Option<u16> {
    let mut r = Reader::new(table);
    match r.u16_be().ok()? {
        0 => {
            r.skip(4).ok()?;
            let glyphs = r.take(256).ok()?;
            glyphs.get(usize::try_from(code).ok()?).map(|&g| u16::from(g))
        }
        4 => format4(table, u16::try_from(code).ok()?),
        6 => {
            r.skip(4).ok()?;
            let (first, count) = (r.u16_be().ok()?, r.u16_be().ok()?);
            let index = u16::try_from(code).ok()?.checked_sub(first).filter(|&i| i < count)?;
            r.skip(usize::from(index).checked_mul(2)?).ok()?;
            r.u16_be().ok()
        }
        12 => {
            r.skip(10).ok()?;
            let groups = usize::try_from(r.u32_be().ok()?).ok()?;
            let body = r.take(groups.checked_mul(12)?).ok()?;
            let group = |i: usize| -> Option<(u32, u32, u32)> {
                let mut g = Reader::new(body);
                g.seek(i.checked_mul(12)?).ok()?;
                Some((g.u32_be().ok()?, g.u32_be().ok()?, g.u32_be().ok()?))
            };
            // Groups are sorted by start code: a binary search finds the one holding `code`.
            let (mut low, mut high) = (0usize, groups);
            while low < high {
                let mid = low.midpoint(high);
                let (start, end, glyph) = group(mid)?;
                if code < start {
                    high = mid;
                } else if code > end {
                    low = mid.checked_add(1)?;
                } else {
                    return u16::try_from(glyph.checked_add(code.checked_sub(start)?)?).ok();
                }
            }
            None
        }
        _ => None,
    }
}

/// How many steps [`cmap_lookup`] takes at most, beyond a few: of the format that may have to be gone through from end to
/// end, as many as it has segments, and twice.
pub(crate) fn cmap_steps(table: &[u8]) -> usize {
    let count = || {
        let mut r = Reader::new(table);
        if r.u16_be().ok()? != 4 {
            return None;
        }
        r.skip(4).ok()?;
        Some(usize::from(r.u16_be().ok()?))
    };
    // (It says twice their number.)
    count().unwrap_or(0).saturating_mul(4)
}

/// Format 4: segments of codes, each mapped by a delta or through an array of glyphs.
fn format4(table: &[u8], code: u16) -> Option<u16> {
    let mut r = Reader::new(table);
    r.skip(6).ok()?;
    let segments = usize::from(r.u16_be().ok()? / 2);
    r.skip(6).ok()?;
    let ends_at = r.position();
    let starts_at = ends_at.checked_add(segments.checked_mul(2)?)?.checked_add(2)?;
    let deltas_at = starts_at.checked_add(segments.checked_mul(2)?)?;
    let ranges_at = deltas_at.checked_add(segments.checked_mul(2)?)?;
    let word = |at: usize| -> Option<u16> {
        let mut w = Reader::new(table);
        w.seek(at).ok()?;
        w.u16_be().ok()
    };
    let segment = |i: usize| -> Option<(u16, u16)> {
        let i2 = i.checked_mul(2)?;
        Some((word(starts_at.checked_add(i2)?)?, word(ends_at.checked_add(i2)?)?))
    };
    // The first segment whose end is at or past `code` (ends are sorted).
    let (mut low, mut high) = (0usize, segments);
    while low < high {
        let mid = low.midpoint(high);
        if word(ends_at.checked_add(mid.checked_mul(2)?)?)? < code {
            low = mid.checked_add(1)?;
        } else {
            high = mid;
        }
    }
    let holds = |i: usize| segment(i).is_some_and(|(start, end)| (start..=end).contains(&code));
    // Some are not sorted: then every one is looked at.
    let sorted = || {
        let ends = (0..segments).map_while(|i| Some(segment(i)?.1));
        ends.is_sorted()
    };
    let found = if low < segments && holds(low) {
        low
    } else if sorted() {
        return None;
    } else {
        (0..segments).find(|i| holds(*i))?
    };
    let i2 = found.checked_mul(2)?;
    let start = word(starts_at.checked_add(i2)?)?;
    let delta = word(deltas_at.checked_add(i2)?)?;
    let offset_at = ranges_at.checked_add(i2)?;
    let range = word(offset_at)?;
    if range == 0 {
        return Some(code.wrapping_add(delta));
    }
    // idRangeOffset counts bytes from its own position to the glyph array entry.
    let at = offset_at
        .checked_add(usize::from(range))?
        .checked_add(usize::from(code.checked_sub(start)?).checked_mul(2)?)?;
    let glyph = word(at)?;
    (glyph != 0).then(|| glyph.wrapping_add(delta))
}
