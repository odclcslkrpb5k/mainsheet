//! Fonts as the interpreter uses them (ISO 32000-2 §9.6): a font dictionary read once into the
//! glyph each code selects, its width, and the program that draws it. Programs embedded in the
//! document are read by `mainsheet-font`; a font that embeds none is drawn with a bundled
//! substitute, and says so.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_font::cff::Font as Cff;
use mainsheet_font::encoding::{self, Base};
use mainsheet_font::truetype::{CmapKind, Font as TrueType};
use mainsheet_font::type1::Font as Type1;
use mainsheet_font::{Error, Fuel, Outline};
use mainsheet_pdf_syntax::{Dict, Document, Object, Ref};

use crate::cmap::CMap;
use crate::features::{Feature, Features};

/// The substitutes for fonts a document does not embed: Liberation (SIL OFL 1.1), metric
/// compatible with Helvetica, Times and Courier. By family (Sans, Serif, Mono), then style
/// (regular, bold, italic, bold italic).
static SUBSTITUTES: [[&[u8]; 4]; 3] = [
    [
        include_bytes!("../../../fonts/liberation/LiberationSans-Regular.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSans-Bold.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSans-Italic.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSans-BoldItalic.ttf"),
    ],
    [
        include_bytes!("../../../fonts/liberation/LiberationSerif-Regular.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSerif-Bold.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSerif-Italic.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationSerif-BoldItalic.ttf"),
    ],
    [
        include_bytes!("../../../fonts/liberation/LiberationMono-Regular.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationMono-Bold.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationMono-Italic.ttf"),
        include_bytes!("../../../fonts/liberation/LiberationMono-BoldItalic.ttf"),
    ],
];

// Font descriptor flags (§9.8.2): fixed pitch, serif, symbolic, italic, non-symbolic, force bold.
const FIXED_PITCH: i64 = 1;
const SERIF: i64 = 1 << 1;
const SYMBOLIC: i64 = 1 << 2;
const ITALIC: i64 = 1 << 6;
const NONSYMBOLIC: i64 = 1 << 5;
const FORCE_BOLD: i64 = 1 << 18;

/// A font weight from which a descriptor's `/FontWeight` counts as bold (600, semibold).
const BOLD_WEIGHT: f64 = 600.0;

/// Outline operations kept across a page's fonts: ~56 MiB at ~56 bytes an op. Glyphs past it
/// are read again when shown (and charged again).
pub(crate) const MAX_CACHED_OPS: usize = 1 << 20;

/// Glyph outlines kept per font: enough for any page's alphabet, bounded against a font that
/// cycles through thousands of glyphs.
const MAX_CACHED_GLYPHS: usize = 4096;

/// A font's program bytes: decoded from the document, or bundled.
#[derive(Debug)]
enum Bytes {
    Owned(Vec<u8>),
    Bundled(&'static [u8]),
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Bundled(b) => b,
        }
    }
}

/// A font ready to draw: simple (Type1, `TrueType`, `MMType1`) or composite (Type0).
#[derive(Debug)]
pub(crate) struct LoadedFont {
    /// The program, parsed once: its tables are read here, never per glyph.
    program: Option<Rc<Program>>,
    kind: Kind,
    /// Outlines read, and glyphs that failed (`None`), so neither is read twice.
    outlines: RefCell<BTreeMap<u16, Option<Rc<Outline>>>>,
    /// What drawing with this font means for the page's fidelity.
    pub(crate) features: Features,
}

/// The substitute for the font `name` (a base-14 font or a lookalike): its program; `None` for
/// Symbol and Dingbats, which have none.
fn substitute_for(name: &[u8], flags: i64, weight: f64, angle: f64) -> Option<&'static [u8]> {
    // A subset's name starts with six capitals and a plus sign: ABCDEF+Helvetica.
    let name = match name.get(6) {
        Some(b'+') if name.iter().take(6).all(u8::is_ascii_uppercase) => {
            name.get(7..).unwrap_or(name)
        }
        _ => name,
    };
    let has = |part: &[u8]| name.windows(part.len()).any(|w| w.eq_ignore_ascii_case(part));
    if has(b"Symbol") || has(b"Dingbats") {
        return None;
    }
    let [sans, serif, mono] = &SUBSTITUTES;
    let family = if has(b"Courier") || has(b"Mono") || flags & FIXED_PITCH != 0 {
        mono
    } else if has(b"Times") || has(b"Serif") || (flags & SERIF != 0 && !has(b"Sans")) {
        serif
    } else {
        sans
    };
    let bold = has(b"Bold")
        || has(b"Black")
        || has(b"Heavy")
        || has(b"Semibold")
        || weight >= BOLD_WEIGHT
        || flags & FORCE_BOLD != 0;
    let italic = has(b"Italic") || has(b"Oblique") || flags & ITALIC != 0 || angle != 0.0;
    let [regular, bold_face, italic_face, bold_italic] = family;
    Some(match (bold, italic) {
        (false, false) => regular,
        (true, false) => bold_face,
        (false, true) => italic_face,
        (true, true) => bold_italic,
    })
}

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
    Composite { cmap: CMap, to_glyph: CidToGlyph, widths: Vec<(u32, u32, f64)>, default_width: f64 },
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
}

/// Entries one `/W` array may give: bounded against a hostile array (real ones have a few
/// thousand at most).
const MAX_WIDTH_ENTRIES: usize = 65_536;

/// A CID font's widths (§9.7.4.3): ranges of CIDs and their width, sorted by first CID.
fn read_cid_widths(doc: &Document<'_>, cid_font: &Dict) -> Vec<(u32, u32, f64)> {
    let mut out = Vec::new();
    let Some(Object::Array(items)) = cid_font.get(b"W").and_then(|w| doc.resolve(w).ok()) else {
        return out;
    };
    let mut i = 0usize;
    // Elements may be indirect objects (§7.3.10), numbers included.
    let resolved = |o: Option<&Object>| o.and_then(|o| doc.resolve(o).ok());
    let int = |o: Option<&Object>| {
        resolved(o).and_then(|v| v.as_int()).and_then(|v| u32::try_from(v).ok())
    };
    let number = |o: Option<&Object>| resolved(o).and_then(|v| v.as_number());
    while let Some(first) = int(items.get(i)) {
        match items.get(i.saturating_add(1)).map(|o| doc.resolve(o).unwrap_or(Object::Null)) {
            Some(Object::Array(ws)) => {
                // No more than the entries still allowed, however long the array.
                let room = MAX_WIDTH_ENTRIES.saturating_add(1).saturating_sub(out.len());
                for (k, w) in ws.iter().take(room).enumerate() {
                    let cid = first.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
                    if let Some(w) = number(Some(w)) {
                        out.push((cid, cid, w));
                    }
                }
                i = i.saturating_add(2);
            }
            Some(_) => {
                let (Some(last), Some(w)) =
                    (int(items.get(i.saturating_add(1))), number(items.get(i.saturating_add(2))))
                else {
                    break;
                };
                out.push((first, last, w));
                i = i.saturating_add(3);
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

/// A font program, parsed once.
#[derive(Debug)]
enum Program {
    TrueType(TrueType<Bytes>),
    Cff(Cff<Bytes>),
    Type1(Type1),
}

impl Program {
    fn outline(&self, gid: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
        match self {
            Self::TrueType(t) => t.outline(gid, fuel),
            Self::Cff(c) => c.outline(gid, fuel),
            Self::Type1(t) => t.outline(gid, fuel),
        }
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
        }
    }
}

/// The glyph `code` selects in a CFF program (simple font): by glyph name, from the font's
/// /Differences or named encoding, else by its own built-in encoding.
fn select_cff(
    cff: &Cff<Bytes>,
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

/// Font programs read on a page, by stream object and by how they were read (a stream shared
/// by many fonts, or named by font dictionaries that are not objects, is read once), and the
/// bytes decoded for them, for the caller to charge.
#[derive(Default)]
pub(crate) struct Programs {
    read: RefCell<BTreeMap<(Ref, Reading), Read>>,
    pub(crate) decoded: Cell<usize>,
}

/// A program read, or `None` when it could not be.
type Read = Option<Rc<Program>>;

/// How a program stream is read: the same bytes read another way are another program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reading {
    TrueType,
    /// A simple font's `FontFile3`: CFF if not CID-keyed, else OpenType.
    SimpleCff,
    CidCff,
    Type1,
}

impl Programs {
    /// The program at `key` of `descriptor`, read `how`, once per stream object.
    fn get(
        &self,
        doc: &Document<'_>,
        descriptor: Option<&Dict>,
        key: &[u8],
        how: Reading,
    ) -> Option<Rc<Program>> {
        let object = descriptor?.get(key)?;
        let id = if let Object::Ref(r) = object { Some((*r, how)) } else { None };
        if let Some(found) = id.and_then(|id| self.read.try_borrow().ok()?.get(&id).cloned()) {
            return found;
        }
        let Object::Stream(s) = doc.resolve(object).ok()? else { return None };
        let data = doc.stream_data(&s).data;
        self.decoded.set(self.decoded.get().saturating_add(data.len()));
        let program = match how {
            Reading::TrueType => TrueType::parse(Bytes::Owned(data)).ok().map(Program::TrueType),
            Reading::SimpleCff => match Cff::parse(Bytes::Owned(data.clone())) {
                Ok(c) if !c.is_cid() => Some(Program::Cff(c)),
                _ => TrueType::parse(Bytes::Owned(data)).ok().map(Program::TrueType),
            },
            Reading::CidCff => Cff::parse(Bytes::Owned(data)).ok().map(Program::Cff),
            Reading::Type1 => {
                let clear = s
                    .dict
                    .get(b"Length1")
                    .and_then(Object::as_int)
                    .and_then(|l| usize::try_from(l).ok());
                Type1::parse(&data, clear).ok().map(Program::Type1)
            }
        }
        .map(Rc::new);
        if let (Some(id), Ok(mut read)) = (id, self.read.try_borrow_mut()) {
            read.insert(id, program.clone());
        }
        program
    }
}

/// A simple font's embedded program: TrueType (`FontFile2`), CFF or OpenType (`FontFile3`), or
/// Type 1 (`FontFile`).
fn embedded_program(
    doc: &Document<'_>,
    programs: &Programs,
    descriptor: Option<&Dict>,
) -> Option<Rc<Program>> {
    programs
        .get(doc, descriptor, b"FontFile2", Reading::TrueType)
        .or_else(|| programs.get(doc, descriptor, b"FontFile3", Reading::SimpleCff))
        .or_else(|| programs.get(doc, descriptor, b"FontFile", Reading::Type1))
}

impl LoadedFont {
    /// Reads a simple font's dictionary. Never fails: what cannot be read is drawn with a
    /// substitute, or not at all, and the features say which.
    pub(crate) fn load(doc: &Document<'_>, programs: &Programs, font: &Dict) -> Self {
        let mut features = Features::default();
        let descriptor = font.get(b"FontDescriptor").and_then(|d| doc.resolve(d).ok());
        let descriptor = descriptor.as_ref().and_then(Object::as_dict);
        let number = |d: Option<&Dict>, key: &[u8]| {
            d.and_then(|d| d.get(key)).and_then(|v| doc.resolve(v).ok()).and_then(|v| v.as_number())
        };
        let flags = number(descriptor, b"Flags").map_or(0, |f| {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "flags are a 32-bit field; out-of-range values clamp"
            )]
            let f = f.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64;
            f
        });
        // The embedded program: TrueType (FontFile2), or CFF or OpenType (FontFile3).
        let embedded = embedded_program(doc, programs, descriptor);
        let base_font = font.name(b"BaseFont").unwrap_or(b"");
        let weight = number(descriptor, b"FontWeight").unwrap_or(400.0);
        let angle = number(descriptor, b"ItalicAngle").unwrap_or(0.0);
        let substitute = || {
            substitute_for(base_font, flags, weight, angle)
                .and_then(|p| TrueType::parse(Bytes::Bundled(p)).ok())
        };
        let substituted = embedded.is_none();
        let program = if let Some(p) = embedded {
            Some(p)
        } else {
            let found = substitute();
            features.add(if found.is_some() {
                Feature::FontSubstituted
            } else {
                Feature::FontMissing
            });
            found.map(|t| Rc::new(Program::TrueType(t)))
        };
        let symbolic = flags & SYMBOLIC != 0 && flags & NONSYMBOLIC == 0;
        let (base, differences) = read_encoding(doc, font);
        let mut glyphs = vec![None; 256];
        for (code, slot) in (0u8..=255).zip(glyphs.iter_mut()) {
            *slot = match program.as_deref() {
                Some(Program::TrueType(tt)) => {
                    select(tt, code, base, &differences, symbolic && !substituted, substituted)
                }
                Some(Program::Cff(c)) => select_cff(c, code, base, &differences),
                Some(Program::Type1(t)) => select_type1(t, code, base, &differences),
                None => None,
            };
        }
        // Widths: /Widths from /FirstChar, else /MissingWidth, else the program's advance (a
        // TrueType program's own; for one without metrics, the substitute's, which match the
        // base-14 font it stands for).
        let missing = number(descriptor, b"MissingWidth");
        let first = font.get(b"FirstChar").and_then(Object::as_int).unwrap_or(0);
        let listed = font.get(b"Widths").and_then(|w| doc.resolve(w).ok());
        let listed = listed.as_ref().and_then(Object::as_array);
        let metrics = match program.as_deref() {
            Some(Program::TrueType(_)) => None,
            _ if listed.is_none() => substitute(),
            _ => None,
        };
        let mut widths = vec![0.0; 256];
        for (code, slot) in (0u8..=255).zip(widths.iter_mut()) {
            let from_list = i64::from(code)
                .checked_sub(first)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| listed.and_then(|l| l.get(i)))
                .and_then(|w| doc.resolve(w).ok())
                .and_then(|w| w.as_number());
            let from_program = || {
                let Some(Program::TrueType(tt)) = program.as_deref() else { return None };
                let gid = glyphs.get(usize::from(code)).copied().flatten()?;
                Some(f64::from(tt.advance(gid)?) * 1000.0 / f64::from(tt.units_per_em()))
            };
            let from_substitute = || {
                let tt = metrics.as_ref()?;
                let gid = select(tt, code, base, &differences, false, true)?;
                Some(f64::from(tt.advance(gid)?) * 1000.0 / f64::from(tt.units_per_em()))
            };
            *slot = from_list
                .or(missing.filter(|_| listed.is_some()))
                .or_else(from_program)
                .or_else(from_substitute)
                .or(missing)
                .unwrap_or(0.0);
        }
        Self {
            program,
            kind: Kind::Simple { glyphs, widths },
            outlines: RefCell::new(BTreeMap::new()),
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
            CMap::named(n.as_bytes())?
        } else if let Object::Stream(s) = &encoding {
            CMap::parse(&doc.stream_data(s).data)?
        } else {
            return None;
        };
        if cmap.vertical {
            // Vertical writing is drawn horizontally for now.
            features.add(Feature::Text);
        }
        let descendants = font.get(b"DescendantFonts").and_then(|d| doc.resolve(d).ok())?;
        let cid_font = descendants.as_array()?.first().and_then(|d| doc.resolve(d).ok())?;
        let cid_font = cid_font.as_dict()?;
        let descriptor = cid_font.get(b"FontDescriptor").and_then(|d| doc.resolve(d).ok());
        let descriptor = descriptor.as_ref().and_then(Object::as_dict);
        let program = match cid_font.name(b"Subtype") {
            Some(b"CIDFontType2") => programs.get(doc, descriptor, b"FontFile2", Reading::TrueType),
            Some(b"CIDFontType0") => programs.get(doc, descriptor, b"FontFile3", Reading::CidCff),
            _ => None,
        };
        if program.is_none() {
            // No embedded program, and no substitute for CID fonts (CJK above all).
            features.add(Feature::FontMissing);
        }
        let to_glyph = match (
            program.as_deref(),
            cid_font.get(b"CIDToGIDMap").and_then(|m| doc.resolve(m).ok()),
        ) {
            (Some(Program::Cff(_)), _) => CidToGlyph::Program,
            (_, Some(Object::Stream(s))) => CidToGlyph::Table(doc.stream_data(&s).data),
            _ => CidToGlyph::Identity,
        };
        let default_width = cid_font
            .get(b"DW")
            .and_then(|w| doc.resolve(w).ok())
            .and_then(|w| w.as_number())
            .unwrap_or(1000.0);
        let widths = read_cid_widths(doc, cid_font);
        Some(Self {
            program,
            kind: Kind::Composite { cmap, to_glyph, widths, default_width },
            outlines: RefCell::new(BTreeMap::new()),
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
                let cid = cmap.cid(code);
                let i = widths.partition_point(|w| w.0 <= cid);
                i.checked_sub(1)
                    .and_then(|i| widths.get(i))
                    .filter(|w| cid <= w.1)
                    .map_or(*default_width, |w| w.2)
            }
        }
    }

    /// The glyph `code` selects.
    fn glyph(&self, code: u32) -> Option<u16> {
        match &self.kind {
            Kind::Simple { glyphs, .. } => {
                usize::try_from(code).ok().and_then(|c| glyphs.get(c)).copied().flatten()
            }
            Kind::Type3 { .. } => None,
            Kind::Composite { cmap, to_glyph, .. } => {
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
                }
                .filter(|&g| g != 0)
            }
        }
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
        if let Some(found) = self.outlines.try_borrow().ok()?.get(&gid) {
            return found.clone();
        }
        let read = self.program.as_deref()?.outline(gid, fuel);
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
            cache.insert(gid, outline.clone());
            *room = room.saturating_sub(size);
        }
        outline
    }
}

/// The glyph `code` selects in a TrueType program (§9.6.6.4).
fn select(
    tt: &TrueType<Bytes>,
    code: u8,
    base: Option<Base>,
    differences: &BTreeMap<u8, Vec<u8>>,
    symbolic: bool,
    substitute: bool,
) -> Option<u16> {
    let has = |k: CmapKind| tt.cmaps().any(|c| c == k);
    // The glyph name the encoding gives the code: a difference, else the base encoding (for a
    // non-symbolic font, Standard if none is named).
    let name = || -> Option<String> {
        if let Some(n) = differences.get(&code) {
            return Some(String::from_utf8_lossy(n).into_owned());
        }
        let base = base.or(if symbolic { None } else { Some(Base::Standard) })?;
        base.glyph(code).map(str::to_owned)
    };
    if substitute || (!symbolic && has(CmapKind::WindowsUnicode)) {
        if let Some(u) = name().as_deref().and_then(encoding::unicode) {
            for kind in [CmapKind::WindowsUnicode, CmapKind::Unicode] {
                if let Some(g) = tt.lookup(kind, u) {
                    return Some(g);
                }
            }
        }
        if substitute {
            return None;
        }
    }
    let mac = || {
        let mac = match (base, differences.contains_key(&code)) {
            (None, false) => Some(code),
            _ => name().as_deref().and_then(|n| Base::MacRoman.code_of(n)),
        };
        mac.and_then(|c| tt.lookup(CmapKind::MacRoman, u32::from(c)))
    };
    let windows_symbol = || {
        [0u32, 0xF000, 0xF100, 0xF200]
            .into_iter()
            .find_map(|high| tt.lookup(CmapKind::WindowsSymbol, high | u32::from(code)))
    };
    // A symbolic font tries (3,0) before (1,0); a non-symbolic one (1,0) first (§9.6.6.4).
    let found =
        if symbolic { windows_symbol().or_else(mac) } else { mac().or_else(windows_symbol) };
    if found.is_some() {
        return found;
    }
    for kind in [CmapKind::WindowsUnicode, CmapKind::Unicode] {
        if let Some(g) = tt.lookup(kind, u32::from(code)) {
            return Some(g);
        }
    }
    // No usable map: by convention the code is the glyph index.
    (tt.cmaps().next().is_none())
        .then(|| u16::from(code))
        .filter(|&g| g < tt.glyph_count() && g != 0)
}
