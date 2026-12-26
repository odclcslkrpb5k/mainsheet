//! Stand-ins for the fonts a document names but does not embed.
//!
//! The choice is `PDFium`'s, with `PDFium`'s own fonts, so such text can be judged against it pixel
//! by pixel. The 14 standard fonts, and Arial, Courier New and Times New Roman under any of their
//! spellings, have a font each, drawn as it is. Any other name gets one of two multiple-master
//! fonts, sans or serif, set to the weight the font's descriptor states and, glyph by glyph, to
//! the width the document gives each character: the text then fills the space it was laid out for.
//! A character those fonts lack (they hold Latin ones) is drawn from Liberation, narrowed if it
//! would not fit; and one that Liberation lacks too, as Chinese, Japanese and Korean ones, from Droid Sans
//! Fallback in the same way.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_font::cff::Font as Cff;
use mainsheet_font::encoding::{self, Base};
use mainsheet_font::truetype::{CmapKind, Font as TrueType};
use mainsheet_font::type1::Font as Type1;
use mainsheet_font::{Error, Fuel, Op, Outline, Point};

/// The bundled fonts, by [`Face`]: the standard 14 (sans, serif, fixed; each regular, bold,
/// italic, bold italic; then the two symbol fonts), and the two multiple-master ones.
pub(crate) static FACES: [&[u8]; 16] = [
    include_bytes!("../../../fonts/foxit/FoxitSans.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSansBold.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSansItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSansBoldItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSerif.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSerifBold.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSerifItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSerifBoldItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitFixed.cff"),
    include_bytes!("../../../fonts/foxit/FoxitFixedBold.cff"),
    include_bytes!("../../../fonts/foxit/FoxitFixedItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitFixedBoldItalic.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSymbol.cff"),
    include_bytes!("../../../fonts/foxit/FoxitDingbats.cff"),
    include_bytes!("../../../fonts/foxit/FoxitSansMM.pfb"),
    include_bytes!("../../../fonts/foxit/FoxitSerifMM.pfb"),
];

/// Where in [`FACES`] the symbol fonts and the multiple-master ones are.
pub(crate) const SYMBOL: usize = 12;
pub(crate) const DINGBATS: usize = 13;
pub(crate) const GENERIC_SANS: usize = 14;
pub(crate) const GENERIC_SERIF: usize = 15;

/// Liberation (SIL OFL 1.1), for the characters the fonts above lack: by family and style, in the
/// order of [`FACES`].
pub(crate) static WIDE: [&[u8]; 12] = [
    include_bytes!("../../../fonts/liberation/LiberationSans-Regular.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSans-Bold.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSans-Italic.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSerif-Regular.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSerif-Bold.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSerif-Italic.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationMono-Regular.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationMono-Bold.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationMono-Italic.ttf"),
    include_bytes!("../../../fonts/liberation/LiberationMono-BoldItalic.ttf"),
];

/// Droid Sans Fallback (Apache 2.0): 5 MB, for the characters that Liberation lacks as well. A page of it is
/// brought into memory when a glyph on it is drawn, and none of it before a document needs one
/// (tests/lazy.rs).
pub(crate) static FAR: &[u8] = include_bytes!("../../../fonts/droid/DroidSansFallbackFull.ttf");

/// Where each source's glyphs begin among the numbers this module gives out: the chosen font's own first, of
/// which none has 4096, then Liberation's, of which none has 4096 either, then Droid's 57,063, which end short
/// of 65,536 (tests/standin.rs).
pub(crate) const WIDE_FROM: u16 = 0x1000;
pub(crate) const FAR_FROM: u16 = 0x2000;

/// Which font a glyph number is of, and its number there.
#[derive(Debug, Clone, Copy)]
enum Source {
    Own(u16),
    Wide(u16),
    Far(u16),
}

impl Source {
    fn of(gid: u16) -> Self {
        match (gid.checked_sub(FAR_FROM), gid.checked_sub(WIDE_FROM)) {
            (Some(far), _) => Self::Far(far),
            (None, Some(wide)) => Self::Wide(wide),
            (None, None) => Self::Own(gid),
        }
    }
}

// Font descriptor flags (§9.8.2): serif, italic, force bold.
const SERIF: i64 = 1 << 1;
const ITALIC: i64 = 1 << 6;
const FORCE_BOLD: i64 = 1 << 18;

/// A regular and a bold font's weight, on the scale of `/FontWeight`.
const REGULAR: f64 = 400.0;
const BOLD: f64 = 700.0;

/// The heaviest weight a descriptor may state for a font named bold without being taken for a
/// mistake (a medium weight): many writers give every font the same stem.
const MEDIUM: f64 = 500.0;

/// The weights a descriptor may ask for; `PDFium` takes any other for a mistake, and draws regular.
const WEIGHTS: std::ops::RangeInclusive<f64> = 200.0..=800.0;

/// The slant of an italic whose descriptor states no angle, in degrees: Helvetica Oblique's.
const USUAL_SLANT: f64 = 12.0;

/// The steepest slant drawn, in degrees: `PDFium`'s table ends here.
const MAX_SLANT: f64 = 30.0;

/// What a font dictionary says of the font it does not embed.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Wanted<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) flags: i64,
    /// `/FontWeight`, and `/StemV`, from which a weight can be told.
    pub(crate) weight: Option<f64>,
    pub(crate) stem: Option<f64>,
    /// `/ItalicAngle`: degrees, negative for a slant to the right.
    pub(crate) angle: Option<f64>,
}

/// A multiple-master font's setting: its weight, and the slant given to it (the tangent).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Design {
    weight: f64,
    slant: f64,
}

/// Which fonts stand in: an entry of [`FACES`], how it is set, and an entry of [`WIDE`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Choice {
    pub(crate) face: usize,
    design: Option<Design>,
    wide: usize,
}

/// The place of a style within its family: regular, bold, italic, bold italic.
fn style(bold: bool, italic: bool) -> usize {
    usize::from(bold) | usize::from(italic) << 1
}

/// The standard font `name` (lower case, no spaces) is, or is a spelling of: a family, one of its
/// styles, and a comma, a hyphen or nothing between.
fn standard(name: &[u8]) -> Option<usize> {
    // Each family by the names fonts give it, the longer before its prefixes, and where its styles
    // start in FACES.
    const FAMILIES: [(&[u8], usize); 11] = [
        (b"helvetica", 0),
        (b"arialmt", 0),
        (b"arial", 0),
        (b"timesnewromanpsmt", 4),
        (b"timesnewromanps", 4),
        (b"timesnewroman", 4),
        (b"times", 4),
        (b"couriernewpsmt", 8),
        (b"couriernewps", 8),
        (b"couriernew", 8),
        (b"courier", 8),
    ];
    match name {
        b"symbol" | b"symbolmt" => return Some(SYMBOL),
        b"zapfdingbats" => return Some(DINGBATS),
        _ => {}
    }
    FAMILIES.iter().find_map(|(family, at)| {
        let rest = name.strip_prefix(*family)?;
        let rest = rest.strip_prefix(b"std").unwrap_or(rest);
        let rest = rest.strip_prefix(b",").or_else(|| rest.strip_prefix(b"-")).unwrap_or(rest);
        let style = match rest.strip_suffix(b"mt").unwrap_or(rest) {
            b"" | b"roman" | b"regular" => style(false, false),
            b"bold" => style(true, false),
            b"italic" | b"oblique" => style(false, true),
            b"bolditalic" | b"boldoblique" => style(true, true),
            _ => return None,
        };
        at.checked_add(style)
    })
}

impl Choice {
    pub(crate) fn of(wanted: &Wanted<'_>) -> Self {
        // A subset's name starts with six capitals and a plus sign: ABCDEF+Helvetica.
        let name = match wanted.name.split_at_checked(6) {
            Some((tag, [b'+', rest @ ..])) if tag.iter().all(u8::is_ascii_uppercase) => rest,
            _ => wanted.name,
        };
        let name: Vec<u8> =
            name.iter().filter(|b| **b != b' ').map(u8::to_ascii_lowercase).collect();
        if let Some(face) = standard(&name) {
            // A symbol font's missing characters are looked for in plain sans.
            let wide = if face < WIDE.len() { face } else { 0 };
            return Self { face, design: None, wide };
        }
        let has = |part: &[u8]| name.windows(part.len()).any(|w| w == part);
        if has(b"dingbats") {
            return Self { face: DINGBATS, design: None, wide: 0 };
        }
        let serif = wanted.flags & SERIF != 0;
        // A stem's width tells the weight (as PDFium reads it: 5 to the unit, 4 for a heavy one).
        let from_stem = |v: f64| if v < 140.0 { v * 5.0 } else { v * 4.0 + 140.0 };
        let stated = wanted.weight.filter(|w| *w > 0.0).or(wanted.stem.map(from_stem));
        let bold = has(b"bold") || has(b"black") || has(b"heavy") || wanted.flags & FORCE_BOLD != 0;
        let named = if bold { BOLD } else { REGULAR };
        let weight =
            stated.filter(|w| WEIGHTS.contains(w) && !(bold && *w <= MEDIUM)).unwrap_or(named);
        let italic = has(b"italic") || has(b"oblique") || wanted.flags & ITALIC != 0;
        let angle = match wanted.angle {
            Some(a) if a < 0.0 => -a,
            _ if italic => USUAL_SLANT,
            _ => 0.0,
        };
        let family = if serif { 4usize } else { 0 };
        Self {
            face: if serif { GENERIC_SERIF } else { GENERIC_SANS },
            design: Some(Design { weight, slant: angle.min(MAX_SLANT).to_radians().tan() }),
            wide: family.saturating_add(style(weight >= BOLD, angle > 0.0)),
        }
    }
}

/// A bundled font's program.
#[derive(Debug)]
enum Program {
    Cff(Cff<&'static [u8]>),
    Type1(Type1),
}

/// A bundled font, parsed once a page, and its glyphs by Unicode value.
#[derive(Debug)]
pub(crate) struct Face {
    program: Program,
    by_unicode: BTreeMap<u32, u16>,
}

impl Face {
    /// Entry `at` of [`FACES`], and the size of its data; `None` for no such entry.
    pub(crate) fn read(at: usize) -> Option<(Self, usize)> {
        let data = *FACES.get(at)?;
        let program = match Cff::parse(data) {
            Ok(c) => Program::Cff(c),
            Err(_) => Program::Type1(Type1::parse(data, None).ok()?),
        };
        let unicode = |(name, gid): (&[u8], u16)| {
            Some((encoding::unicode(std::str::from_utf8(name).ok()?)?, gid))
        };
        let by_unicode = match &program {
            Program::Cff(c) => c.names().filter_map(unicode).collect(),
            Program::Type1(t) => t.names().filter_map(unicode).collect(),
        };
        Some((Self { program, by_unicode }, data.len()))
    }
}

/// The character drawn alike that the bundled fonts hold in place of `u`.
fn alike(u: u32) -> Option<u32> {
    Some(match u {
        // The no-break space, and the soft and the other hyphens.
        0xA0 => 0x20,
        0xAD | 0x2010 | 0x2011 => 0x2D,
        // The macron accent, the bullet operator, mu, the division slash, Delta and Omega: each
        // has a twin under another number.
        0x2C9 => 0xAF,
        0x2219 => 0xB7,
        0x3BC => 0xB5,
        0x2215 => 0x2044,
        0x394 => 0x2206,
        0x3A9 => 0x2126,
        _ => return None,
    })
}

/// What follows Mac Roman's characters in [`usual_order`], from glyph 224: the end of Apple's
/// standard glyph set (the order `post` format 1 names glyphs in).
const AFTER_MAC_ROMAN: &str = "ŁłŠšŽž¦ÐðÝýÞþ−×¹²³½¼¾₣ĞğİŞşĆćČčđ";

/// The character at glyph `gid` of Arial, Times New Roman and their kin: the way to read a
/// composite font that shows glyph numbers and says nothing of their meaning. The order is that
/// of Apple's standard set (glyph 3 is the space, printable ASCII follows, then Mac Roman's upper
/// half) without its no-break space and its apple. The widths of all 253 in two corpus documents
/// that list Arial's (issue9084.pdf, issue20453.pdf) agree with it.
pub(crate) fn usual_order(gid: u32) -> Option<u32> {
    // Mac Roman's no-break space is 0xCA and its apple 0xF0, so the glyphs at and after 172 and
    // 209 are one and two codes further on.
    let code = match gid {
        3..=97 => return gid.checked_add(0x20 - 3),
        98..=171 => gid.checked_add(0x80 - 98)?,
        172..=208 => gid.checked_add(0xCB - 172)?,
        209..=223 => gid.checked_add(0xF1 - 209)?,
        _ => {
            let at = usize::try_from(gid.checked_sub(224)?).ok()?;
            return AFTER_MAC_ROMAN.chars().nth(at).map(u32::from);
        }
    };
    Base::MacRoman.glyph(u8::try_from(code).ok()?).and_then(encoding::unicode)
}

/// The fonts standing in for one of the document's.
#[derive(Debug)]
pub(crate) struct StandIn {
    face: Rc<Face>,
    choice: Choice,
    /// Liberation, read when a character first needs it.
    wide: OnceCell<Option<TrueType<&'static [u8]>>>,
    /// Droid, likewise.
    far: OnceCell<Option<TrueType<&'static [u8]>>>,
}

impl StandIn {
    pub(crate) fn new(face: Rc<Face>, choice: Choice) -> Self {
        Self { face, choice, wide: OnceCell::new(), far: OnceCell::new() }
    }

    /// A symbol font's own encoding, which holds whatever the document says; `None` for a font
    /// of letters.
    pub(crate) fn own_encoding(&self) -> Option<Base> {
        match self.choice.face {
            SYMBOL => Some(Base::Symbol),
            DINGBATS => Some(Base::ZapfDingbats),
            _ => None,
        }
    }

    fn wide(&self) -> Option<&TrueType<&'static [u8]>> {
        let read = || TrueType::parse(*WIDE.get(self.choice.wide)?).ok();
        self.wide.get_or_init(read).as_ref()
    }

    fn far(&self) -> Option<&TrueType<&'static [u8]>> {
        self.far.get_or_init(|| TrueType::parse(FAR).ok()).as_ref()
    }

    /// How far below and above the line its letters reach, in parts of their size, as the font states it.
    pub(crate) fn reach(&self) -> Option<(f64, f64)> {
        let Program::Cff(font) = &self.face.program else { return None };
        font.bounds().map(|[_, low, _, high]| (low / 1000.0, high / 1000.0))
    }

    pub(crate) fn by_name(&self, name: &[u8]) -> Option<u16> {
        let own = match &self.face.program {
            Program::Cff(c) => c.glyph_by_name(name),
            Program::Type1(t) => t.glyph_by_name(name),
        };
        own.or_else(|| self.by_unicode(encoding::unicode(std::str::from_utf8(name).ok()?)?))
    }

    pub(crate) fn by_unicode(&self, u: u32) -> Option<u16> {
        let own = |u: u32| self.face.by_unicode.get(&u).copied();
        if let Some(g) = own(u).or_else(|| own(alike(u)?)) {
            return Some(g);
        }
        let look = |font: &TrueType<&'static [u8]>| {
            let kinds = [CmapKind::WindowsUnicode, CmapKind::Unicode];
            kinds.into_iter().find_map(|k| font.lookup(k, u))
        };
        if let Some(found) = self.wide().and_then(look) {
            return found.checked_add(WIDE_FROM).filter(|g| *g < FAR_FROM);
        }
        self.far().and_then(look)?.checked_add(FAR_FROM)
    }

    /// The font's own advance for `gid`, in thousandths of an em: what the document's font would
    /// have, where the document does not say.
    pub(crate) fn advance(&self, gid: u16, fuel: &mut Fuel) -> Option<f64> {
        let whole = |font: &TrueType<&'static [u8]>, gid: u16| {
            Some(f64::from(font.advance(gid)?) * 1000.0 / f64::from(font.units_per_em()))
        };
        let gid = match Source::of(gid) {
            Source::Own(gid) => gid,
            Source::Wide(gid) => return whole(self.wide()?, gid),
            Source::Far(gid) => return whole(self.far()?, gid),
        };
        match (&self.face.program, self.choice.design) {
            (Program::Cff(c), _) => c.advance(gid, fuel).ok(),
            (Program::Type1(t), None) => t.advance(gid, fuel).ok(),
            (Program::Type1(t), Some(design)) => {
                t.advance_at(gid, &self.masters(t, design, None), fuel).ok()
            }
        }
    }

    /// Each master's share for `design` at `width`, 0 (narrowest) to 1; the font's usual width
    /// for `None`. The masters are the corners of weight by width: light, bold, light wide, bold
    /// wide.
    fn masters(&self, font: &Type1, design: Design, width: Option<f64>) -> [f64; 4] {
        // The weights the two ends of the weight axis stand for (/BlendDesignMap), and how
        // PDFium lightens the serif font to look its weight.
        let (weight, light, heavy) = if self.choice.face == GENERIC_SERIF {
            (design.weight * 0.8, 110.0, 790.0)
        } else {
            (design.weight, 50.0, 1450.0)
        };
        let w = ((weight - light) / (heavy - light)).clamp(0.0, 1.0);
        let usual = || font.weights().iter().skip(2).sum::<f64>();
        let d = width.unwrap_or_else(usual).clamp(0.0, 1.0);
        [(1.0 - w) * (1.0 - d), w * (1.0 - d), (1.0 - w) * d, w * d]
    }

    /// The outline of `gid`, in thousandths of an em, for a character `width` thousandths wide in
    /// the document.
    pub(crate) fn outline(&self, gid: u16, width: f64, fuel: &mut Fuel) -> Result<Outline, Error> {
        let gid = match Source::of(gid) {
            Source::Own(gid) => gid,
            Source::Wide(gid) => {
                return fitted(self.wide().ok_or(Error::Malformed)?, gid, width, fuel);
            }
            Source::Far(gid) => {
                return fitted(self.far().ok_or(Error::Malformed)?, gid, width, fuel);
            }
        };
        match (&self.face.program, self.choice.design) {
            (Program::Cff(c), _) => c.outline(gid, fuel),
            (Program::Type1(t), None) => t.outline(gid, fuel),
            (Program::Type1(t), Some(design)) => {
                let mut at = |d: f64| t.advance_at(gid, &self.masters(t, design, Some(d)), fuel);
                let (narrow, broad) = (at(0.0)?, at(1.0)?);
                let fit =
                    (width > 0.0 && broad > narrow).then(|| (width - narrow) / (broad - narrow));
                let outline = t.outline_at(gid, &self.masters(t, design, fit), fuel)?;
                Ok(moved(&outline, |p| Point::new(p.x + design.slant * p.y, p.y)))
            }
        }
    }
}

/// A glyph of `font`: narrowed if it is wider than the document's character, centred if it is narrower.
fn fitted(
    font: &TrueType<&'static [u8]>,
    gid: u16,
    width: f64,
    fuel: &mut Fuel,
) -> Result<Outline, Error> {
    let scale = 1000.0 / f64::from(font.units_per_em());
    let own = font.advance(gid).map_or(0.0, f64::from) * scale;
    let (narrowing, shift) = if width <= 0.0 || own <= 0.0 {
        (1.0, 0.0)
    } else if own > width {
        (width / own, 0.0)
    } else {
        (1.0, (width - own) / 2.0)
    };
    let outline = font.outline(gid, fuel)?;
    Ok(moved(&outline, |p| Point::new(p.x * scale * narrowing + shift, p.y * scale)))
}

/// `outline` with `place` applied to every point.
fn moved(outline: &Outline, place: impl Fn(Point) -> Point) -> Outline {
    let ops = outline.ops.iter().map(|op| match *op {
        Op::MoveTo(p) => Op::MoveTo(place(p)),
        Op::LineTo(p) => Op::LineTo(place(p)),
        Op::QuadTo(c, p) => Op::QuadTo(place(c), place(p)),
        Op::CurveTo(a, b, p) => Op::CurveTo(place(a), place(b), place(p)),
        Op::Close => Op::Close,
    });
    Outline { ops: ops.collect() }
}
