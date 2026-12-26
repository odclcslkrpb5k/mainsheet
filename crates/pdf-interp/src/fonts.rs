//! Fonts as the interpreter uses them (ISO 32000-2 §9.6): a font dictionary read once into the
//! glyph each code selects, its width, and the program that draws it. Programs embedded in the
//! document are read by `mainsheet-font`; a font that embeds none is drawn with a bundled
//! stand-in ([`crate::standin`]), and says so.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_font::cff::Font as Cff;
use mainsheet_font::encoding::{self, Base};
use mainsheet_font::truetype::{CmapKind, Font as TrueType};
use mainsheet_font::type1::Font as Type1;
use mainsheet_font::{Error, Fuel, Outline};
use mainsheet_pdf_syntax::{Dict, Document, Object, Ref};

use crate::cmap::{CMap, ToUnicode};
use crate::features::{Feature, Features};
use crate::predefined::Characters;
use crate::reading::Meaning;
use crate::standin::{Choice, Face, StandIn, Wanted, usual_order};

// Font descriptor flags (§9.8.2): symbolic, non-symbolic.
const SYMBOLIC: i64 = 1 << 2;
const NONSYMBOLIC: i64 = 1 << 5;

/// Most fuel reading a font's own advances may take, all 256 codes together: a charstring states
/// its width in its first few operators, so real fonts take under 3,000.
const WIDTHS_FUEL: u64 = 1 << 14;

/// Outline operations kept across a page's fonts: ~56 MiB at ~56 bytes an op. Glyphs past it
/// are read again when shown (and charged again).
pub(crate) const MAX_CACHED_OPS: usize = 1 << 20;

/// Glyph outlines kept per font: enough for any page's alphabet, bounded against a font that
/// cycles through thousands of glyphs.
const MAX_CACHED_GLYPHS: usize = 4096;

/// A font ready to draw: simple (Type1, `TrueType`, `MMType1`) or composite (Type0).
#[derive(Debug)]
pub(crate) struct LoadedFont {
    /// The program, parsed once: its tables are read here, never per glyph.
    program: Option<Rc<Program>>,
    kind: Kind,
    /// Outlines read, and glyphs that failed (`None`), so neither is read twice.
    outlines: RefCell<BTreeMap<Drawn, Option<Rc<Outline>>>>,
    /// What its codes say, where a page is read and not drawn.
    pub(crate) meaning: Option<Meaning>,
    /// What drawing with this font means for the page's fidelity.
    pub(crate) features: Features,
}

/// A glyph as it is drawn: its index, and for a stand-in the bits of the width it is fitted to
/// (0 for any other font, whose glyphs have one shape).
type Drawn = (u16, u64);

/// The encoding a simple font's `/Encoding` gives: a base, and differences by code.
fn read_encoding(doc: &Document<'_>, font: &Dict) -> (Option<Base>, BTreeMap<u8, Vec<u8>>) {
    let mut differences = BTreeMap::new();
    let encoding = font.get(b"Encoding").and_then(|e| doc.resolve(e).ok());
    let base = match &encoding {
        Some(Object::Name(n)) => Base::named(n.as_bytes()),
        Some(Object::Dict(d)) => {
            if let Some(Object::Array(items)) =
                d.get(b"Differences").and_then(|v| doc.resolve(v).ok())
            {
                let mut code: Option<u8> = None;
                for item in items {
                    if let Object::Int(n) = item {
                        code = u8::try_from(n).ok();
                    } else if let (Object::Name(name), Some(c)) = (&item, code) {
                        differences.insert(c, name.as_bytes().to_vec());
                        code = c.checked_add(1);
                    }
                }
            }
            d.name(b"BaseEncoding").and_then(Base::named)
        }
        _ => None,
    };
    (base, differences)
}

/// How a font's codes select glyphs and widths.
#[derive(Debug)]
enum Kind {
    /// One-byte codes: for each, its glyph and its advance (thousandths of text space).
    Simple { glyphs: Vec<Option<u16>>, widths: Vec<f64> },
    /// Type 3: glyphs are content streams, by code (from `/Encoding`'s differences into
    /// `/CharProcs`); widths in glyph space; the font's matrix and resources.
    Type3 {
        procs: Vec<Option<Object>>,
        widths: Vec<f64>,
        matrix: [f64; 6],
        resources: Option<Object>,
    },
    /// Codes from a `CMap`, through CIDs.
    Composite {
        cmap: Rc<CMap>,
        /// What its glyphs say, where that is asked and their collection is known.
        characters: Option<Rc<Characters>>,
        to_glyph: CidToGlyph,
        widths: Vec<Metrics<1>>,
        default_width: f64,
        /// Only of a font whose `CMap` writes downwards.
        vertical: Option<Vertical>,
    },
}

/// How a CID becomes a glyph index.
#[derive(Debug)]
enum CidToGlyph {
    /// The same number (`CIDToGIDMap /Identity`, the default).
    Identity,
    /// A table, two bytes a CID (`CIDToGIDMap` stream).
    Table(Vec<u8>),
    /// The CFF program's own charset (a CID-keyed CFF font).
    Program,
    /// No program: the character each code stands for (`/ToUnicode`), else the glyph number read
    /// in the usual order of a TrueType font, looked up in the stand-in.
    Character(ToUnicode),
}

/// Entries one `/W` array may give: bounded against a hostile array (real ones have a few
/// thousand at most).
const MAX_WIDTH_ENTRIES: usize = 65_536;

/// What the CIDs from the first to the second measure, in thousandths: `N` numbers.
type Metrics<const N: usize> = (u32, u32, [f64; N]);

/// Where the middle top of a glyph lies and how far it goes along, in vertical writing, where a font does
/// not say (§9.7.4.3, `/DW2`).
const USUAL_VERTICAL: [f64; 2] = [880.0, -1000.0];

/// A CID font's measures (§9.7.4.3), sorted by first CID: `/W`, a width for each, or `/W2`, the three
/// numbers of vertical writing.
fn read_cid_metrics<const N: usize>(
    doc: &Document<'_>,
    cid_font: &Dict,
    key: &[u8],
) -> Vec<Metrics<N>> {
    let mut out = Vec::new();
    let Some(Object::Array(items)) = cid_font.get(key).and_then(|w| doc.resolve(w).ok()) else {
        return out;
    };
    let mut i = 0usize;
    // Elements may be indirect objects (§7.3.10), numbers included.
    let resolved = |o: Option<&Object>| o.and_then(|o| doc.resolve(o).ok());
    let int = |o: Option<&Object>| {
        resolved(o).and_then(|v| v.as_int()).and_then(|v| u32::try_from(v).ok())
    };
    // `N` numbers from `at` on, if all are there.
    let numbers = |of: &[Object], at: usize| -> Option<[f64; N]> {
        let own = of.get(at..at.checked_add(N)?)?;
        let read: Option<Vec<f64>> = own.iter().map(|o| resolved(Some(o))?.as_number()).collect();
        read?.try_into().ok()
    };
    while let Some(first) = int(items.get(i)) {
        match items.get(i.saturating_add(1)).map(|o| doc.resolve(o).unwrap_or(Object::Null)) {
            Some(Object::Array(ws)) => {
                // No more than the entries still allowed, however long the array.
                let room = MAX_WIDTH_ENTRIES.saturating_add(1).saturating_sub(out.len());
                for (k, one) in ws.as_chunks::<N>().0.iter().take(room).enumerate() {
                    let cid = first.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
                    if let Some(w) = numbers(one, 0) {
                        out.push((cid, cid, w));
                    }
                }
                i = i.saturating_add(2);
            }
            Some(_) => {
                let (Some(last), Some(w)) =
                    (int(items.get(i.saturating_add(1))), numbers(&items, i.saturating_add(2)))
                else {
                    break;
                };
                out.push((first, last, w));
                i = i.saturating_add(2).saturating_add(N);
            }
            None => break,
        }
        if out.len() > MAX_WIDTH_ENTRIES {
            break;
        }
    }
    out.sort_by_key(|e| e.0);
    out
}

/// What `metrics` has for `cid`.
fn metrics_of<const N: usize>(metrics: &[Metrics<N>], cid: u32) -> Option<[f64; N]> {
    let i = metrics.partition_point(|m| m.0 <= cid);
    metrics.get(i.checked_sub(1)?).filter(|m| cid <= m.1).map(|m| m.2)
}

/// How a font is written from the top down (§9.7.4.3): for ranges of CIDs, how far each goes along (up, so
/// a negative number) and where its middle top lies from its origin, and the same for all others.
#[derive(Debug)]
struct Vertical {
    metrics: Vec<Metrics<3>>,
    /// The height of the middle top, and how far along.
    usual: [f64; 2],
}

/// What a glyph written downwards measures, in thousandths: how far it goes along, and where the point that
/// stands on the line lies from its origin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Downwards {
    pub(crate) along: f64,
    pub(crate) from: (f64, f64),
}

/// A font program, parsed once.
#[derive(Debug)]
enum Program {
    TrueType(TrueType<Vec<u8>>),
    Cff(Cff<Vec<u8>>),
    Type1(Type1),
    StandIn(StandIn),
}

impl Program {
    /// The outline of `gid`, for a character `width` thousandths of an em wide in the document
    /// (which only a stand-in minds).
    fn outline(&self, gid: u16, width: f64, fuel: &mut Fuel) -> Result<Outline, Error> {
        match self {
            Self::StandIn(s) => s.outline(gid, width, fuel),
            Self::TrueType(t) => t.outline(gid, fuel),
            Self::Cff(c) => c.outline(gid, fuel),
            Self::Type1(t) => t.outline(gid, fuel),
        }
    }

    /// The program's own advance for `gid`, in thousandths of an em.
    fn advance(&self, gid: u16, fuel: &mut Fuel) -> Option<f64> {
        let [scale, ..] = self.matrix();
        let units = match self {
            Self::TrueType(t) => f64::from(t.advance(gid)?),
            Self::Cff(c) => c.advance(gid, fuel).ok()?,
            Self::Type1(t) => t.advance(gid, fuel).ok()?,
            Self::StandIn(s) => return s.advance(gid, fuel),
        };
        Some(units * scale * 1000.0).filter(|w| w.is_finite())
    }

    /// Glyph units to text space before the font size: 1/upem for TrueType, the CFF font matrix.
    fn matrix(&self) -> [f64; 6] {
        match self {
            Self::TrueType(t) => {
                let s = 1.0 / f64::from(t.units_per_em());
                [s, 0.0, 0.0, s, 0.0, 0.0]
            }
            Self::Cff(c) => c.matrix(),
            Self::Type1(t) => t.matrix(),
            Self::StandIn(_) => [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
        }
    }
}

/// The glyph `code` selects in a CFF program (simple font): by glyph name, from the font's
/// /Differences or named encoding, else by its own built-in encoding.
fn select_cff(
    cff: &Cff<Vec<u8>>,
    code: u8,
    base: Option<Base>,
    differences: &BTreeMap<u8, Vec<u8>>,
) -> Option<u16> {
    if let Some(name) = differences.get(&code) {
        return cff.glyph_by_name(name);
    }
    if let Some(name) = base.and_then(|b| b.glyph(code))
        && let Some(g) = cff.glyph_by_name(name.as_bytes())
    {
        return Some(g);
    }
    cff.glyph_by_code(code)
}

/// The glyph `code` selects in a Type 1 program: by name, as for CFF.
fn select_type1(
    t1: &Type1,
    code: u8,
    base: Option<Base>,
    differences: &BTreeMap<u8, Vec<u8>>,
) -> Option<u16> {
    if let Some(name) = differences.get(&code) {
        return t1.glyph_by_name(name);
    }
    if let Some(name) = base.and_then(|b| b.glyph(code))
        && let Some(g) = t1.glyph_by_name(name.as_bytes())
    {
        return Some(g);
    }
    t1.glyph_by_code(code)
}

/// The glyph `code` selects in a stand-in: by name, from the font's /Differences or its base
/// encoding; a symbol font by its own encoding.
fn select_stand_in(
    font: &StandIn,
    code: u8,
    base: Base,
    differences: &BTreeMap<u8, Vec<u8>>,
) -> Option<u16> {
    if let Some(name) = differences.get(&code) {
        return font.by_name(name);
    }
    font.by_name(font.own_encoding().unwrap_or(base).glyph(code)?.as_bytes())
}

/// Font programs read on a page, by stream object and by how they were read (a stream shared
/// by many fonts, or named by font dictionaries that are not objects, is read once), and the
/// bytes decoded for them, for the caller to charge.
#[derive(Default)]
pub(crate) struct Programs {
    read: RefCell<BTreeMap<(Ref, Reading), Read>>,
    pub(crate) decoded: Cell<usize>,
    /// Fuel spent reading advances, for the caller to charge.
    pub(crate) worked: Cell<u64>,
    /// The bundled fonts standing in on this page, by [`Choice::face`].
    faces: RefCell<BTreeMap<usize, Rc<Face>>>,
    /// The predefined `CMaps` this page's fonts name, and what the glyphs of their collections say.
    cmaps: RefCell<BTreeMap<Vec<u8>, Option<Rc<CMap>>>>,
    characters: RefCell<BTreeMap<Vec<u8>, Option<Rc<Characters>>>>,
}

/// A program read, or `None` when it could not be.
type Read = Option<Rc<Program>>;

/// What a program is read for: a font of one-byte codes has no use for one keyed by CIDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reading {
    Simple,
    Cid,
}

/// What a range of a `CMap` costs to unpack and to put in its place. Measured: 160 ns at most, where two
/// are laid over each other, and a few alone.
const RANGE_COST: u64 = 160;

/// What `kept` has for `name`, made by `make` the first time, with how many ranges that took.
fn once<T>(
    kept: &RefCell<BTreeMap<Vec<u8>, Option<Rc<T>>>>,
    name: &[u8],
    make: impl FnOnce() -> Option<T>,
) -> Option<Rc<T>> {
    if let Some(found) = kept.try_borrow().ok()?.get(name) {
        return found.clone();
    }
    let read = make().map(Rc::new);
    if let Ok(mut kept) = kept.try_borrow_mut() {
        kept.insert(name.to_vec(), read.clone());
    }
    read
}

impl Programs {
    /// Notes the work of handling `ranges` of a `CMap`.
    fn count_ranges(&self, ranges: usize) {
        let work = u64::try_from(ranges).unwrap_or(u64::MAX).saturating_mul(RANGE_COST);
        self.worked.set(self.worked.get().saturating_add(work));
    }

    /// The predefined `CMap` called `name`.
    fn cmap(&self, name: &[u8]) -> Option<Rc<CMap>> {
        once(&self.cmaps, name, || {
            let cmap = CMap::named(name)?;
            self.count_ranges(cmap.ranges.len());
            Some(cmap)
        })
    }

    /// What the glyphs of `cid_font` say, if it is of a collection of Adobe's that is not a font's own.
    fn characters(&self, doc: &Document<'_>, cid_font: &Dict) -> Option<Rc<Characters>> {
        let info = doc.resolve(cid_font.get(b"CIDSystemInfo")?).ok()?;
        let ordering = doc.resolve(info.as_dict()?.get(b"Ordering")?).ok()?;
        let ordering = ordering.as_string()?;
        once(&self.characters, ordering, || {
            let characters = Characters::of(ordering)?;
            self.count_ranges(characters.len());
            Some(characters)
        })
    }

    /// The bundled fonts for what `wanted` describes. Each is read once a page, and charged as a
    /// document's own would be.
    fn stand_in(&self, wanted: &Wanted<'_>) -> Option<Rc<Program>> {
        let choice = Choice::of(wanted);
        let kept = self.faces.try_borrow().ok()?.get(&choice.face).cloned();
        let face = if let Some(face) = kept {
            face
        } else {
            let (face, size) = Face::read(choice.face)?;
            self.decoded.set(self.decoded.get().saturating_add(size));
            let face = Rc::new(face);
            self.faces.try_borrow_mut().ok()?.insert(choice.face, Rc::clone(&face));
            face
        };
        Some(Rc::new(Program::StandIn(StandIn::new(face, choice))))
    }

    /// The program embedded for a font (`descriptor`'s `FontFile`, `FontFile2` or `FontFile3`), read once
    /// per stream object. What kind it is, its bytes say: the key it is under is wrong too often.
    fn embedded(
        &self,
        doc: &Document<'_>,
        descriptor: Option<&Dict>,
        how: Reading,
    ) -> Option<Rc<Program>> {
        let keys: [&[u8]; 3] = [b"FontFile2", b"FontFile3", b"FontFile"];
        keys.into_iter().find_map(|key| self.get(doc, descriptor?.get(key)?, how))
    }

    /// The program that `object` holds.
    fn get(&self, doc: &Document<'_>, object: &Object, how: Reading) -> Option<Rc<Program>> {
        let id = if let Object::Ref(r) = object { Some((*r, how)) } else { None };
        if let Some(found) = id.and_then(|id| self.read.try_borrow().ok()?.get(&id).cloned()) {
            return found;
        }
        let Object::Stream(s) = doc.resolve(object).ok()? else { return None };
        let data = doc.stream_data(&s).data;
        self.decoded.set(self.decoded.get().saturating_add(data.len()));
        let program = match data.as_slice() {
            // A Type 1 font as text, or in the segments of a PFB file.
            [b'%', b'!', ..] | [0x80, ..] => {
                let clear = s.dict.get(b"Length1").and_then(Object::as_int);
                let clear = clear.and_then(|l| usize::try_from(l).ok());
                Type1::parse(&data, clear).ok().map(Program::Type1)
            }
            // CFF, in an OpenType font or by itself: its major version comes first.
            [b'O', b'T', b'T', b'O', ..] | [1, ..] => match Cff::parse(data) {
                Ok(c) if how == Reading::Cid || !c.is_cid() => Some(Program::Cff(c)),
                _ => None,
            },
            _ => TrueType::parse(data).ok().map(Program::TrueType),
        };
        let program = program.map(Rc::new);
        if let (Some(id), Ok(mut read)) = (id, self.read.try_borrow_mut()) {
            read.insert(id, program.clone());
        }
        program
    }
}

/// What `font` (a simple font, or a composite one's CID font) says of the font it means, for
/// choosing a stand-in.
fn wanted<'a>(doc: &Document<'_>, font: &'a Dict, descriptor: Option<&Dict>) -> Wanted<'a> {
    let number = |key: &[u8]| doc.resolve(descriptor?.get(key)?).ok()?.as_number();
    let flags = number(b"Flags").map_or(0, |f| {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "flags are a 32-bit field; out-of-range values clamp"
        )]
        let f = f.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64;
        f
    });
    Wanted {
        name: font.name(b"BaseFont").unwrap_or(b""),
        flags,
        weight: number(b"FontWeight"),
        stem: number(b"StemV"),
        angle: number(b"ItalicAngle"),
    }
}

impl LoadedFont {
    /// Reads a simple font's dictionary. Never fails: what cannot be read is drawn with a
    /// stand-in, or not at all, and the features say which.
    pub(crate) fn load(doc: &Document<'_>, programs: &Programs, font: &Dict) -> Self {
        let mut features = Features::default();
        let descriptor = font.get(b"FontDescriptor").and_then(|d| doc.resolve(d).ok());
        let descriptor = descriptor.as_ref().and_then(Object::as_dict);
        let wanted = wanted(doc, font, descriptor);
        // The embedded program: TrueType (FontFile2), or CFF or OpenType (FontFile3).
        let program = programs.embedded(doc, descriptor, Reading::Simple).or_else(|| {
            features.add(Feature::FontSubstituted);
            programs.stand_in(&wanted)
        });
        let symbolic = wanted.flags & SYMBOLIC != 0 && wanted.flags & NONSYMBOLIC == 0;
        let (base, differences) = read_encoding(doc, font);
        // What a font that is not embedded means by a code where it names no encoding: Standard,
        // or for one called symbolic that has no /Encoding at all, WinAnsi (as PDFium).
        let unnamed = if symbolic && font.get(b"Encoding").is_none() {
            Base::WinAnsi
        } else {
            Base::Standard
        };
        let selector = if let Some(Program::TrueType(program)) = program.as_deref() {
            let names = OnceCell::new();
            Some(Selector { program, base, differences: &differences, symbolic, names })
        } else {
            None
        };
        let mut glyphs = vec![None; 256];
        for (code, slot) in (0u8..=255).zip(glyphs.iter_mut()) {
            *slot = match program.as_deref() {
                Some(Program::TrueType(_)) => selector.as_ref().and_then(|s| s.glyph(code)),
                Some(Program::Cff(c)) => select_cff(c, code, base, &differences),
                Some(Program::Type1(t)) => select_type1(t, code, base, &differences),
                Some(Program::StandIn(s)) => {
                    select_stand_in(s, code, base.unwrap_or(unnamed), &differences)
                }
                None => None,
            };
        }
        // Widths: /Widths from /FirstChar, else /MissingWidth, else the program's own advance.
        let missing =
            descriptor.and_then(|d| d.get(b"MissingWidth")).and_then(|w| doc.resolve(w).ok());
        let missing = missing.and_then(|w| w.as_number());
        let first = font.get(b"FirstChar").and_then(Object::as_int).unwrap_or(0);
        let listed = font.get(b"Widths").and_then(|w| doc.resolve(w).ok());
        let listed = listed.as_ref().and_then(Object::as_array);
        let mut fuel = Fuel::new(WIDTHS_FUEL);
        let mut widths = vec![0.0; 256];
        for (code, slot) in (0u8..=255).zip(widths.iter_mut()) {
            let from_list = i64::from(code)
                .checked_sub(first)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| listed.and_then(|l| l.get(i)))
                .and_then(|w| doc.resolve(w).ok())
                .and_then(|w| w.as_number());
            let glyph = glyphs.get(usize::from(code)).copied().flatten();
            // A stand-in without the glyph leaves a space's room.
            let glyph = glyph.or_else(|| match program.as_deref() {
                Some(Program::StandIn(s)) if listed.is_none() => s.by_unicode(u32::from(b' ')),
                _ => None,
            });
            let mut from_program = || program.as_deref()?.advance(glyph?, &mut fuel);
            *slot = from_list
                .or(missing.filter(|_| listed.is_some()))
                .or_else(&mut from_program)
                .or(missing)
                .unwrap_or(0.0);
        }
        let spent = WIDTHS_FUEL.saturating_sub(fuel.remaining());
        programs.worked.set(programs.worked.get().saturating_add(spent));
        Self {
            program,
            kind: Kind::Simple { glyphs, widths },
            outlines: RefCell::new(BTreeMap::new()),
            meaning: None,
            features,
        }
    }

    /// Reads a composite (Type0) font: its `CMap` and its one descendant CID font. `None` when its
    /// `CMap` is not one this renderer has (a predefined CJK `CMap`), so its codes cannot be split.
    pub(crate) fn load_composite(
        doc: &Document<'_>,
        programs: &Programs,
        font: &Dict,
    ) -> Option<Self> {
        let mut features = Features::default();
        let encoding = font.get(b"Encoding").and_then(|e| doc.resolve(e).ok())?;
        let cmap = if let Object::Name(n) = &encoding {
            programs.cmap(n.as_bytes())?
        } else if let Object::Stream(s) = &encoding {
            let cmap = CMap::parse(&doc.stream_data(s).data)?;
            programs.count_ranges(cmap.ranges.len());
            Rc::new(cmap)
        } else {
            return None;
        };
        let descendants = font.get(b"DescendantFonts").and_then(|d| doc.resolve(d).ok())?;
        let cid_font = descendants.as_array()?.first().and_then(|d| doc.resolve(d).ok())?;
        let cid_font = cid_font.as_dict()?;
        let descriptor = cid_font.get(b"FontDescriptor").and_then(|d| doc.resolve(d).ok());
        let descriptor = descriptor.as_ref().and_then(Object::as_dict);
        let embedded = programs.embedded(doc, descriptor, Reading::Cid);
        let program = embedded.or_else(|| {
            features.add(Feature::FontSubstituted);
            programs.stand_in(&wanted(doc, cid_font, descriptor))
        });
        // A stand-in is asked for a character, not for a glyph.
        let characters = matches!(program.as_deref(), Some(Program::StandIn(_)));
        let characters = if characters { programs.characters(doc, cid_font) } else { None };
        let to_glyph = match (
            program.as_deref(),
            cid_font.get(b"CIDToGIDMap").and_then(|m| doc.resolve(m).ok()),
        ) {
            // One with charset of its own goes by that; any other by the map, if there is one.
            (Some(Program::Cff(c)), Some(Object::Stream(s))) if c.is_wrapped() || !c.is_cid() => {
                CidToGlyph::Table(doc.stream_data(&s).data)
            }
            (Some(Program::Cff(_)), _) => CidToGlyph::Program,
            (Some(Program::StandIn(_)), _) => {
                let said = font.get(b"ToUnicode").and_then(|t| doc.resolve(t).ok());
                CidToGlyph::Character(match said {
                    Some(Object::Stream(s)) => {
                        let data = doc.stream_data(&s).data;
                        programs.decoded.set(programs.decoded.get().saturating_add(data.len()));
                        ToUnicode::parse(&data)
                    }
                    _ => ToUnicode::default(),
                })
            }
            (_, Some(Object::Stream(s))) => CidToGlyph::Table(doc.stream_data(&s).data),
            _ => CidToGlyph::Identity,
        };
        let default_width = cid_font
            .get(b"DW")
            .and_then(|w| doc.resolve(w).ok())
            .and_then(|w| w.as_number())
            .unwrap_or(1000.0);
        let widths = read_cid_metrics(doc, cid_font, b"W");
        let vertical = cmap.vertical.then(|| {
            let usual = cid_font.get(b"DW2").and_then(|w| doc.resolve(w).ok());
            let usual = usual.as_ref().and_then(Object::as_array).unwrap_or_default();
            let usual: Vec<f64> = usual.iter().filter_map(Object::as_number).collect();
            Vertical {
                metrics: read_cid_metrics(doc, cid_font, b"W2"),
                usual: <[f64; 2]>::try_from(usual).unwrap_or(USUAL_VERTICAL),
            }
        });
        Some(Self {
            program,
            kind: Kind::Composite { cmap, characters, to_glyph, widths, default_width, vertical },
            outlines: RefCell::new(BTreeMap::new()),
            meaning: None,
            features,
        })
    }

    /// Reads a Type 3 font: its glyph procedures by code, widths and matrix. `None` without a
    /// usable font matrix (a singular or non-finite one would place glyphs nowhere).
    pub(crate) fn load_type3(doc: &Document<'_>, font: &Dict) -> Option<Self> {
        let matrix = font.get(b"FontMatrix").and_then(|m| doc.resolve(m).ok())?;
        let values: Vec<f64> = matrix.as_array()?.iter().filter_map(Object::as_number).collect();
        let matrix =
            <[f64; 6]>::try_from(values).ok().filter(|m| m.iter().all(|v| v.is_finite()))?;
        let [a, b, c, d, _, _] = matrix;
        if a * d - b * c == 0.0 {
            return None;
        }
        let procs_dict = font.get(b"CharProcs").and_then(|p| doc.resolve(p).ok());
        let procs_dict = procs_dict.as_ref().and_then(Object::as_dict);
        let (_, differences) = read_encoding(doc, font);
        let mut procs = vec![None; 256];
        for (code, name) in &differences {
            if let (Some(slot), Some(proc)) =
                (procs.get_mut(usize::from(*code)), procs_dict.and_then(|d| d.get(name)))
            {
                *slot = Some(proc.clone());
            }
        }
        let first = font.get(b"FirstChar").and_then(Object::as_int).unwrap_or(0);
        let listed = font.get(b"Widths").and_then(|w| doc.resolve(w).ok());
        let listed = listed.as_ref().and_then(Object::as_array);
        let mut widths = vec![0.0; 256];
        for (code, slot) in (0i64..=255).zip(widths.iter_mut()) {
            *slot = code
                .checked_sub(first)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| listed.and_then(|l| l.get(i)))
                .and_then(|w| doc.resolve(w).ok())
                .and_then(|w| w.as_number())
                .unwrap_or(0.0);
        }
        Some(Self {
            program: None,
            kind: Kind::Type3 { procs, widths, matrix, resources: font.get(b"Resources").cloned() },
            outlines: RefCell::new(BTreeMap::new()),
            meaning: None,
            features: Features::default(),
        })
    }

    /// For a Type 3 font: the glyph procedure `code` names (a stream object), and the font's
    /// resources.
    pub(crate) fn type3(&self, code: u32) -> Option<(Option<&Object>, Option<&Object>)> {
        let Kind::Type3 { procs, resources, .. } = &self.kind else { return None };
        let proc = usize::try_from(code).ok().and_then(|c| procs.get(c)).and_then(Option::as_ref);
        Some((proc, resources.as_ref()))
    }

    /// The next code of `bytes` and its length: a byte for a simple font, the `CMap`'s split for
    /// a composite one.
    pub(crate) fn next_code(&self, bytes: &[u8]) -> (u32, usize) {
        match &self.kind {
            Kind::Simple { .. } | Kind::Type3 { .. } => {
                (bytes.first().map_or(0, |&b| u32::from(b)), 1)
            }
            Kind::Composite { cmap, .. } => cmap.next_code(bytes),
        }
    }

    /// The advance of `code`, in thousandths of an em of text space.
    pub(crate) fn width(&self, code: u32) -> f64 {
        match &self.kind {
            Kind::Simple { widths, .. } => {
                usize::try_from(code).ok().and_then(|c| widths.get(c)).copied().unwrap_or(0.0)
            }
            // Glyph-space widths, made text space (thousandths) through the font matrix.
            Kind::Type3 { widths, matrix, .. } => {
                usize::try_from(code).ok().and_then(|c| widths.get(c)).copied().unwrap_or(0.0)
                    * matrix[0]
                    * 1000.0
            }
            Kind::Composite { cmap, widths, default_width, .. } => {
                metrics_of(widths, cmap.cid(code)).map_or(*default_width, |[width]| width)
            }
        }
    }

    /// What `code` measures if the font is written downwards.
    pub(crate) fn downwards(&self, code: u32) -> Option<Downwards> {
        let Kind::Composite { cmap, vertical: Some(vertical), .. } = &self.kind else {
            return None;
        };
        let [height, along] = vertical.usual;
        let [along, x, y] = metrics_of(&vertical.metrics, cmap.cid(code)).unwrap_or([
            along,
            self.width(code) / 2.0,
            height,
        ]);
        Some(Downwards { along, from: (x, y) })
    }

    /// This font with what its codes say, read from its dictionary `font`.
    pub(crate) fn meaning_read(
        mut self,
        doc: &Document<'_>,
        programs: &Programs,
        font: &Dict,
    ) -> Self {
        if let Kind::Composite { characters: characters @ None, .. } = &mut self.kind {
            let below = font.get(b"DescendantFonts").and_then(|d| doc.resolve(d).ok());
            let below = below.as_ref().and_then(Object::as_array).and_then(<[Object]>::first);
            let below = below.and_then(|d| doc.resolve(d).ok());
            *characters =
                below.as_ref().and_then(Object::as_dict).and_then(|d| programs.characters(doc, d));
        }
        let mut own = BTreeMap::new();
        if let Kind::Simple { .. } = self.kind {
            let names: Box<dyn Iterator<Item = (&[u8], u16)>> = match self.program.as_deref() {
                Some(Program::Cff(c)) => Box::new(c.names()),
                Some(Program::Type1(t)) => Box::new(t.names()),
                Some(Program::TrueType(_) | Program::StandIn(_)) | None => Box::new([].into_iter()),
            };
            for (name, glyph) in names {
                own.insert(glyph, name.to_vec());
            }
        }
        let own = |code| own.get(&self.glyph(u32::from(code))?).cloned();
        self.meaning = Some(Meaning::of(doc, font, &read_encoding(doc, font), own));
        self
    }

    /// The letters `code` stands for, by what the font says (`meaning`), or by the usual order of glyphs
    /// if it is not in the document.
    pub(crate) fn letters(&self, meaning: &Meaning, code: u32) -> Vec<char> {
        meaning.letters(code, |code| {
            let Kind::Composite { cmap, characters, to_glyph, .. } = &self.kind else {
                return None;
            };
            let cid = cmap.cid(code);
            match (characters, to_glyph) {
                (Some(characters), _) => characters.said(cid),
                (None, CidToGlyph::Character(_)) => usual_order(cid),
                _ => None,
            }
        })
    }

    /// The glyph `code` selects.
    fn glyph(&self, code: u32) -> Option<u16> {
        match &self.kind {
            Kind::Simple { glyphs, .. } => {
                usize::try_from(code).ok().and_then(|c| glyphs.get(c)).copied().flatten()
            }
            Kind::Type3 { .. } => None,
            Kind::Composite { cmap, characters, to_glyph, .. } => {
                let cid = cmap.cid(code);
                match to_glyph {
                    CidToGlyph::Identity => u16::try_from(cid).ok(),
                    CidToGlyph::Table(t) => {
                        let at = usize::try_from(cid).ok()?.checked_mul(2)?;
                        let [hi, lo] = [*t.get(at)?, *t.get(at.checked_add(1)?)?];
                        Some(u16::from_be_bytes([hi, lo]))
                    }
                    CidToGlyph::Program => match self.program.as_deref() {
                        Some(Program::Cff(c)) => c.glyph_by_cid(u16::try_from(cid).ok()?),
                        _ => None,
                    },
                    CidToGlyph::Character(said) => match self.program.as_deref() {
                        Some(Program::StandIn(s)) => {
                            let known = || match characters {
                                Some(characters) => characters.said(cid),
                                None => usual_order(cid),
                            };
                            s.by_unicode(said.character(code).or_else(known)?)
                        }
                        _ => None,
                    },
                }
            }
        }
    }

    /// Whether the font has a glyph of its own for `code`.
    pub(crate) fn shows(&self, code: u32) -> bool {
        self.glyph(code).is_some_and(|glyph| glyph != 0)
    }

    /// How far below and above the line the letters of a stand-in reach, in parts of their size.
    pub(crate) fn stand_in_reach(&self) -> Option<(f64, f64)> {
        match self.program.as_deref()? {
            Program::StandIn(s) => s.reach(),
            Program::TrueType(_) | Program::Cff(_) | Program::Type1(_) => None,
        }
    }

    /// Whether a stand-in has no glyph for `code`, a character the document's own font had.
    /// (Codes up to the space's, and a composite font's first three glyphs, show nothing.)
    pub(crate) fn lacks(&self, code: u32) -> bool {
        let first = if let Kind::Composite { .. } = self.kind { 3 } else { 33 };
        matches!(self.program.as_deref(), Some(Program::StandIn(_)))
            && code >= first
            && self.glyph(code).is_none()
    }

    /// Glyph units to text space, before the font size and horizontal scaling.
    pub(crate) fn matrix(&self) -> [f64; 6] {
        if let Kind::Type3 { matrix, .. } = &self.kind {
            return *matrix;
        }
        self.program.as_deref().map_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0], Program::matrix)
    }

    /// The outline `code` draws, read once and kept; `None` for a code with no glyph or one
    /// that failed (kept too: a failing glyph is not read again). `room` is the page's
    /// allowance of cached outline operations, shared by every font: what is kept is bounded
    /// by it, not by the budget (an op is ~56 bytes and costs as little as one unit).
    pub(crate) fn outline(
        &self,
        code: u32,
        fuel: &mut Fuel,
        room: &mut usize,
    ) -> Option<Rc<Outline>> {
        let gid = self.glyph(code)?;
        let program = self.program.as_deref()?;
        let width = if let Program::StandIn(_) = program { self.width(code) } else { 0.0 };
        let drawn = (gid, width.to_bits());
        if let Some(found) = self.outlines.try_borrow().ok()?.get(&drawn) {
            return found.clone();
        }
        let read = program.outline(gid, width, fuel);
        // Fuel that ran out says nothing about the glyph: not kept as a failure.
        let outline = match read {
            Ok(o) => Some(Rc::new(o)),
            Err(Error::Exhausted) => return None,
            Err(_) => None,
        };
        let size = outline.as_ref().map_or(1, |o| o.ops.len().max(1));
        if *room >= size
            && let Ok(mut cache) = self.outlines.try_borrow_mut()
            && cache.len() < MAX_CACHED_GLYPHS
        {
            cache.insert(drawn, outline.clone());
            *room = room.saturating_sub(size);
        }
        outline
    }
}

/// The encoding of a simple TrueType font (§9.6.6.4): what its dictionary says, and what its program has.
struct Selector<'a> {
    program: &'a TrueType<Vec<u8>>,
    base: Option<Base>,
    differences: &'a BTreeMap<u8, Vec<u8>>,
    symbolic: bool,
    /// The names its glyphs have, looked for only where its character maps do not suffice.
    names: OnceCell<BTreeMap<&'a [u8], u16>>,
}

impl Selector<'_> {
    fn has(&self, kind: CmapKind) -> bool {
        self.program.cmaps().any(|c| c == kind)
    }

    /// The name of the glyph that the encoding gives `code`: a difference, else the base encoding (for a
    /// non-symbolic font, Standard if none is named).
    fn name(&self, code: u8) -> Option<String> {
        if let Some(n) = self.differences.get(&code) {
            return Some(String::from_utf8_lossy(n).into_owned());
        }
        let base = self.base.or(if self.symbolic { None } else { Some(Base::Standard) })?;
        base.glyph(code).map(str::to_owned)
    }

    /// The glyph `code` selects.
    fn glyph(&self, code: u8) -> Option<u16> {
        let unicode = self.has(CmapKind::WindowsUnicode) || self.has(CmapKind::Unicode);
        // One that is called symbolic and yet names an encoding goes by that, if its program can.
        let says = matches!(self.base, Some(Base::WinAnsi | Base::MacRoman));
        let by_name = !self.symbolic || (says && self.differences.is_empty() && unicode);
        let name = self.name(code);
        if by_name && let Some(u) = name.as_deref().and_then(encoding::unicode) {
            let kinds = [CmapKind::WindowsUnicode, CmapKind::Unicode];
            if let Some(g) = kinds.into_iter().find_map(|kind| self.program.lookup(kind, u)) {
                return Some(g);
            }
        }
        // Its symbols may be found by the characters they are named after.
        let named_symbol = || {
            let u = name.as_deref().and_then(encoding::unicode).filter(|_| !self.symbolic)?;
            self.program.lookup(CmapKind::WindowsSymbol, u)
        };
        let mac = || {
            let mac = match (self.base, self.differences.contains_key(&code)) {
                (None, false) => Some(code),
                _ => name.as_deref().and_then(|n| Base::MacRoman.code_of(n)),
            };
            mac.and_then(|c| self.program.lookup(CmapKind::MacRoman, u32::from(c)))
        };
        let windows_symbol = || {
            [0u32, 0xF000, 0xF100, 0xF200].into_iter().find_map(|high| {
                self.program.lookup(CmapKind::WindowsSymbol, high | u32::from(code))
            })
        };
        // A symbolic font tries (3,0) before (1,0); a non-symbolic one (1,0) first (§9.6.6.4).
        let mapped = if self.symbolic {
            windows_symbol().or_else(mac)
        } else {
            mac().or_else(named_symbol).or_else(windows_symbol)
        };
        let by_its_name = || {
            let names = self.names.get_or_init(|| self.program.names());
            names.get(name.as_deref()?.as_bytes()).copied().filter(|g| *g != 0)
        };
        let by_code = || {
            let kinds = [CmapKind::WindowsUnicode, CmapKind::Unicode];
            kinds.into_iter().find_map(|kind| self.program.lookup(kind, u32::from(code)))
        };
        // No usable map: by convention the code is the glyph index.
        let as_it_is = || {
            let none = self.program.cmaps().next().is_none();
            none.then(|| u16::from(code)).filter(|&g| g < self.program.glyph_count() && g != 0)
        };
        // The first glyph is what a font shows for a code it has nothing for.
        mapped.or_else(by_its_name).or_else(by_code).or_else(as_it_is).or(Some(0))
    }
}
