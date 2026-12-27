//! CFF fonts (Adobe Technical Notes #5176 and #5177): bare CFF (`Type1C`, `CIDFontType0C` in a
//! PDF) and OpenType with CFF outlines, read from hostile data.
//!
//! Every INDEX is checked once, when the font is parsed: its offsets rise and lie inside the
//! data. Glyphs are interpreted on demand under the caller's [`Fuel`], with the Type 2 limits:
//! an argument stack of [`MAX_STACK`], subroutines nested at most [`MAX_SUBR_DEPTH`] deep. Hints
//! are counted (a hint mask's length depends on them) and otherwise skipped.

use std::collections::BTreeMap;

use mainsheet_bytes::Reader;

use crate::encoding::Base;
use crate::{Error, Fuel, MAX_OPS, Op, Outline, Point, tables};

/// Type 2 charstrings may hold at most 48 arguments (#5177, Appendix B).
pub const MAX_STACK: usize = 48;

/// Subroutine nesting allowed (#5177 says 10).
pub const MAX_SUBR_DEPTH: u32 = 10;

/// The transient array's size (#5177: 32 elements).
const TRANSIENT: usize = 32;

/// Bytes of all Private DICTs of a font together. The longest real ones have some hundred.
const MAX_PRIVATE: usize = 1 << 20;

/// And subroutines in all the lists that they name: four times what one can have.
const MAX_SUBRS: usize = 1 << 18;

/// SIDs below this name a standard string; above, the font's own string INDEX (#5176 §10).
const STANDARD_STRINGS: usize = 391;

/// An INDEX: where each object starts and ends, as absolute positions in the font data.
#[derive(Debug, Clone, Default)]
struct Index {
    bounds: Vec<usize>,
}

impl Index {
    /// Reads an INDEX at `at` (absolute); returns it and the position after it.
    fn read(data: &[u8], at: usize) -> Result<(Self, usize), Error> {
        let mut r = Reader::new(data);
        r.seek(at)?;
        let count = usize::from(r.u16_be()?);
        if count == 0 {
            return Ok((Self::default(), r.position()));
        }
        let size = r.u8()?;
        if !(1..=4).contains(&size) {
            return Err(Error::Malformed);
        }
        let entries = count.checked_add(1).ok_or(Error::Malformed)?;
        let table = entries.checked_mul(usize::from(size)).ok_or(Error::Malformed)?;
        // The offsets must fit in what remains before anything is allocated for them.
        if table > r.remaining() {
            return Err(Error::Truncated);
        }
        let mut offsets = Vec::with_capacity(entries);
        for _ in 0..entries {
            let mut v = 0usize;
            for byte in r.take(usize::from(size))? {
                v = v.checked_shl(8).ok_or(Error::Malformed)? | usize::from(*byte);
            }
            offsets.push(v);
        }
        // Offsets count from the byte before the data.
        let base = r.position().checked_sub(1).ok_or(Error::Malformed)?;
        let mut bounds = Vec::with_capacity(entries);
        let mut last = 0usize;
        for offset in offsets {
            if offset < 1 || offset < last {
                return Err(Error::Malformed);
            }
            last = offset;
            bounds.push(base.checked_add(offset).ok_or(Error::Malformed)?);
        }
        let end = *bounds.last().ok_or(Error::Malformed)?;
        if end > data.len() {
            return Err(Error::Truncated);
        }
        Ok((Self { bounds }, end))
    }

    fn len(&self) -> usize {
        self.bounds.len().saturating_sub(1)
    }

    fn get<'d>(&self, data: &'d [u8], i: usize) -> Option<&'d [u8]> {
        let start = *self.bounds.get(i)?;
        let end = *self.bounds.get(i.checked_add(1)?)?;
        data.get(start..end)
    }

    /// The bias added to a subroutine number (#5177 §4.7).
    fn bias(&self) -> i64 {
        match self.len() {
            0..1240 => 107,
            1240..33900 => 1131,
            _ => 32768,
        }
    }
}

/// A DICT's operators and their operands; two-byte operators are 1200 + their second byte.
fn dict(data: &[u8]) -> Result<BTreeMap<u16, Vec<f64>>, Error> {
    let mut out = BTreeMap::new();
    let mut operands = Vec::new();
    let mut r = Reader::new(data);
    while !r.is_at_end() {
        let b0 = r.u8()?;
        match b0 {
            0..=21 => {
                let op = if b0 == 12 {
                    1200u16.saturating_add(u16::from(r.u8()?))
                } else {
                    u16::from(b0)
                };
                out.insert(op, std::mem::take(&mut operands));
            }
            28 => operands.push(f64::from(i16::from_be_bytes(r.array::<2>()?))),
            29 => operands.push(f64::from(i32::from_be_bytes(r.array::<4>()?))),
            30 => operands.push(real(&mut r)?),
            32..=246 => operands.push(f64::from(b0) - 139.0),
            247..=250 => {
                operands.push((f64::from(b0) - 247.0) * 256.0 + f64::from(r.u8()?) + 108.0);
            }
            251..=254 => {
                operands.push(-(f64::from(b0) - 251.0) * 256.0 - f64::from(r.u8()?) - 108.0);
            }
            _ => return Err(Error::Malformed),
        }
        if operands.len() > MAX_STACK {
            return Err(Error::Malformed);
        }
    }
    Ok(out)
}

/// A DICT real: nibbles of digits, point, exponent and sign, ending in 0xf.
fn real(r: &mut Reader<'_>) -> Result<f64, Error> {
    let mut text = String::new();
    loop {
        let byte = r.u8()?;
        for nibble in [byte >> 4, byte & 0x0f] {
            match nibble {
                0..=9 => text.push(char::from(b'0'.saturating_add(nibble))),
                0xa => text.push('.'),
                0xb => text.push('E'),
                0xc => text.push_str("E-"),
                0xe => text.push('-'),
                0xf => return Ok(text.parse().unwrap_or(0.0)),
                _ => {}
            }
            if text.len() > 64 {
                return Err(Error::Malformed);
            }
        }
    }
}

/// `v` truncated to an integer, saturating; NaN is 0.
fn int(v: f64) -> i64 {
    if v.is_nan() {
        0
    } else {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "float to int casts saturate, as wanted"
        )]
        let i = v as i64;
        i
    }
}

/// A DICT's `FontMatrix` (operator 12 7), if it has six finite numbers.
fn font_matrix(d: &BTreeMap<u16, Vec<f64>>) -> Option<[f64; 6]> {
    let m = d.get(&1207)?;
    <[f64; 6]>::try_from(m.as_slice()).ok().filter(|m| m.iter().all(|v| v.is_finite()))
}

fn first(d: &BTreeMap<u16, Vec<f64>>, op: u16) -> Option<f64> {
    d.get(&op)?.first().copied()
}

/// A non-negative offset or size from a DICT, in range.
fn offset(v: f64) -> Option<usize> {
    if (0.0..2_147_483_648.0).contains(&v) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above to be a non-negative i32"
        )]
        let o = v as usize;
        Some(o)
    } else {
        None
    }
}

/// A Private DICT: local subroutines and the widths widths are counted from.
#[derive(Debug, Clone, Default)]
struct Private {
    subrs: Index,
    /// The advance of a glyph that states none, and what a stated one is counted from
    /// (`defaultWidthX`, `nominalWidthX`; both 0 unless given).
    default_width: f64,
    nominal_width: f64,
}

fn private(data: &[u8], base: usize, top: &BTreeMap<u16, Vec<f64>>) -> Private {
    let read = || -> Option<Private> {
        let p = top.get(&18)?;
        let (size, at) = (offset(*p.first()?)?, offset(*p.get(1)?)?);
        let start = base.checked_add(at)?;
        let d = dict(data.get(start..start.checked_add(size)?)?).ok()?;
        let subrs = first(&d, 19)
            .and_then(offset)
            .and_then(|o| Index::read(data, start.checked_add(o)?).ok())
            .map_or_else(Index::default, |(i, _)| i);
        let number = |op: u16| first(&d, op).filter(|w| w.is_finite()).unwrap_or(0.0);
        Some(Private { subrs, default_width: number(20), nominal_width: number(21) })
    };
    read().unwrap_or_default()
}

/// The SID that a number in a DICT is.
fn sid(value: f64) -> Option<u16> {
    offset(value).and_then(|v| u16::try_from(v).ok())
}

/// A parsed CFF font over its bytes `D`.
#[derive(Debug, Clone)]
pub struct Font<D> {
    data: D,
    charstrings: Index,
    global_subrs: Index,
    strings: Index,
    /// Simple fonts: the one Private DICT. CID fonts: one per font DICT of the `FDArray`.
    privates: Vec<Private>,
    /// CID fonts: each glyph's font DICT.
    fd_select: Option<Vec<u8>>,
    /// CID fonts: each font DICT's own `FontMatrix`, relative to [`Font::matrix`] (applied to
    /// its glyphs' outlines); `None` where it has none.
    fd_matrices: Vec<Option<[f64; 6]>>,
    /// Each glyph's SID (simple fonts) or CID (CID fonts).
    charset: Vec<u16>,
    /// Simple fonts: glyph names to glyphs.
    names: BTreeMap<Vec<u8>, u16>,
    /// CID fonts: CIDs to glyphs (the charset, inverted once).
    cids: BTreeMap<u16, u16>,
    /// The built-in encoding: the glyph each code selects (simple fonts).
    encoding: Vec<u16>,
    /// What its top DICT says that all its glyphs lie in.
    bounds: Option<[f64; 4]>,
    matrix: [f64; 6],
    /// Its own name.
    name: Vec<u8>,
    /// CID fonts: whose character collection its CIDs are of, and which, as SIDs.
    collection: Option<(u16, u16)>,
    cid: bool,
    /// It is the outlines of an OpenType font.
    wrapped: bool,
}

/// The CFF data inside `data`: itself, or an OpenType font's `CFF ` table. Returns its start.
fn locate(data: &[u8]) -> Result<usize, Error> {
    let mut r = Reader::new(data);
    if r.array::<4>()? != *b"OTTO" {
        return Ok(0);
    }
    let tables = r.u16_be()?;
    r.skip(6)?;
    for _ in 0..tables {
        let tag = r.array::<4>()?;
        r.skip(4)?;
        let at = usize::try_from(r.u32_be()?).map_err(|_e| Error::Truncated)?;
        r.skip(4)?;
        if tag == *b"CFF " {
            return Ok(at);
        }
    }
    Err(Error::Malformed)
}

/// The names (SIDs) of `glyphs` glyphs in a predefined charset (TN 5176, Appendix C): none (SID 0)
/// for the glyphs past its end.
fn predefined_charset(table: &[u16], glyphs: usize) -> Vec<u16> {
    table.iter().copied().chain(std::iter::repeat(0)).take(glyphs).collect()
}

impl<D: AsRef<[u8]>> Font<D> {
    /// Parses a CFF font (or the CFF table of an OpenType font).
    ///
    /// # Errors
    /// [`Error::Truncated`] or [`Error::Malformed`] when its structure cannot be read.
    pub fn parse(data: D) -> Result<Self, Error> {
        let bytes = data.as_ref();
        let base = locate(bytes)?;
        let mut r = Reader::new(bytes);
        r.seek(base)?;
        let [major, _minor, header, _offsize] = r.array::<4>()?;
        if major != 1 {
            return Err(Error::Unsupported);
        }
        let (names, at) =
            Index::read(bytes, base.checked_add(usize::from(header)).ok_or(Error::Malformed)?)?;
        let (tops, at) = Index::read(bytes, at)?;
        let (strings, at) = Index::read(bytes, at)?;
        let (global_subrs, _) = Index::read(bytes, at)?;
        let top = dict(tops.get(bytes, 0).ok_or(Error::Malformed)?)?;
        let at = |op: u16| first(&top, op).and_then(offset).and_then(|o| base.checked_add(o));
        let charstrings = Index::read(bytes, at(17).ok_or(Error::Malformed)?)?.0;
        let glyphs = charstrings.len();
        if glyphs == 0 || glyphs > usize::from(u16::MAX) {
            return Err(Error::Malformed);
        }
        let cid = top.contains_key(&1230);
        let mut privates = Vec::new();
        let mut fd_select = None;
        let mut fd_matrices = Vec::new();
        let top_matrix = font_matrix(&top);
        if cid {
            let fds = at(1236)
                .map(|o| Index::read(bytes, o))
                .transpose()?
                .map_or_else(Index::default, |(i, _)| i);
            // Nothing keeps them from sharing one Private DICT, or one list of subroutines, that is long.
            let (mut read, mut subrs) = (0usize, 0usize);
            for i in 0..fds.len().min(256) {
                let fd = dict(fds.get(bytes, i).ok_or(Error::Malformed)?)?;
                let size = fd.get(&18).and_then(|p| offset(*p.first()?)).unwrap_or(0);
                read = read.saturating_add(size);
                if read > MAX_PRIVATE {
                    return Err(Error::Malformed);
                }
                let private = private(bytes, base, &fd);
                subrs = subrs.saturating_add(private.subrs.len());
                if subrs > MAX_SUBRS {
                    return Err(Error::Malformed);
                }
                privates.push(private);
                // A font DICT's matrix comes before the top one's (TN 5176 §18, as FreeType):
                // with a top matrix, relative to it the FD's is its own; without one, the font
                // reports the default 0.001 scale, which the FD's matrix replaces (× 1000).
                let relative = font_matrix(&fd).map(|m| match top_matrix {
                    Some(_) => m,
                    None => m.map(|v| v * 1000.0),
                });
                fd_matrices.push(relative);
            }
            fd_select = at(1237).map(|o| read_fd_select(bytes, o, glyphs)).transpose()?;
        } else {
            privates.push(private(bytes, base, &top));
        }
        let charset = match first(&top, 15).and_then(offset) {
            None | Some(0) => (0..glyphs).map(|g| u16::try_from(g).unwrap_or(0)).collect(),
            Some(1) => predefined_charset(&tables::EXPERT_CHARSET, glyphs),
            Some(2) => predefined_charset(&tables::EXPERT_SUBSET_CHARSET, glyphs),
            Some(o) => read_charset(bytes, base.checked_add(o).ok_or(Error::Malformed)?, glyphs)?,
        };
        let name = names.get(bytes, 0).unwrap_or_default().to_vec();
        let matrix = top_matrix.unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
        let mut font = Self {
            data,
            charstrings,
            global_subrs,
            strings,
            privates,
            fd_select,
            fd_matrices,
            charset,
            names: BTreeMap::new(),
            cids: BTreeMap::new(),
            encoding: vec![0; 256],
            bounds: top.get(&5).and_then(|b| <[f64; 4]>::try_from(b.as_slice()).ok()),
            matrix,
            name,
            collection: top
                .get(&1230)
                .and_then(|ros| Some((sid(*ros.first()?)?, sid(*ros.get(1)?)?))),
            cid,
            wrapped: base != 0,
        };
        if cid {
            font.cids = font
                .charset
                .iter()
                .enumerate()
                .filter_map(|(g, &c)| Some((c, u16::try_from(g).ok()?)))
                .collect();
        } else {
            font.names = font.glyph_names();
            font.encoding = font.read_encoding(first(&top, 16).and_then(offset), base);
        }
        Ok(font)
    }

    /// The glyphs by name. The last one that has a name counts: from the end on, each name is copied once.
    fn glyph_names(&self) -> BTreeMap<Vec<u8>, u16> {
        let mut names = BTreeMap::new();
        for (g, &sid) in self.charset.iter().enumerate().rev() {
            let (Some(name), Ok(g)) = (self.sid_name(sid), u16::try_from(g)) else { continue };
            if !names.contains_key(name) {
                names.insert(name.to_vec(), g);
            }
        }
        names
    }

    /// About how many bytes it takes beside the file: its lists, and the names of its glyphs.
    #[must_use]
    pub fn footprint(&self) -> usize {
        // A place of eight bytes for each entry of a list; and for a glyph its places in the maps, with their nodes.
        let private = self.privates.iter().map(|p| p.subrs.len());
        let lists = [self.charstrings.len(), self.global_subrs.len(), self.strings.len()];
        let entries = private.chain(lists).fold(0, usize::saturating_add);
        let names = self.names.keys().map(Vec::len).fold(0, usize::saturating_add);
        entries
            .saturating_mul(8)
            .saturating_add(names)
            .saturating_add(self.charset.len().saturating_mul(96))
    }

    /// The font's own name.
    #[must_use]
    pub fn name(&self) -> &[u8] {
        &self.name
    }

    /// Whose character collection the glyphs of a CID-keyed font are of, and which of theirs.
    #[must_use]
    pub fn collection(&self) -> Option<(&[u8], &[u8])> {
        let (registry, ordering) = self.collection?;
        Some((self.sid_name(registry)?, self.sid_name(ordering)?))
    }

    /// The name SID `sid` stands for.
    fn sid_name(&self, sid: u16) -> Option<&[u8]> {
        let sid = usize::from(sid);
        match sid.checked_sub(STANDARD_STRINGS) {
            None => tables::CFF_STANDARD_STRINGS.get(sid).map(|s| s.as_bytes()),
            Some(i) => self.strings.get(self.data.as_ref(), i),
        }
    }

    /// The built-in encoding: predefined Standard (0) or Expert (1), or the font's own.
    fn read_encoding(&self, at: Option<usize>, base: usize) -> Vec<u16> {
        let mut codes = vec![0u16; 256];
        let predefined = |b: Base, codes: &mut Vec<u16>| {
            for (code, slot) in (0u8..=255).zip(codes.iter_mut()) {
                *slot =
                    b.glyph(code).and_then(|n| self.names.get(n.as_bytes())).copied().unwrap_or(0);
            }
        };
        match at {
            None | Some(0) => predefined(Base::Standard, &mut codes),
            Some(1) => predefined(Base::Expert, &mut codes),
            Some(o) => {
                let mut read = || -> Option<()> {
                    let mut r = Reader::new(self.data.as_ref());
                    r.seek(base.checked_add(o)?).ok()?;
                    let format = r.u8().ok()?;
                    let mut gid = 1u16;
                    match format & 0x7f {
                        0 => {
                            for _ in 0..r.u8().ok()? {
                                *codes.get_mut(usize::from(r.u8().ok()?))? = gid;
                                gid = gid.checked_add(1)?;
                            }
                        }
                        1 => {
                            for _ in 0..r.u8().ok()? {
                                let (start, left) = (r.u8().ok()?, r.u8().ok()?);
                                for code in usize::from(start)
                                    ..=usize::from(start).saturating_add(usize::from(left))
                                {
                                    if let Some(slot) = codes.get_mut(code) {
                                        *slot = gid;
                                    }
                                    gid = gid.checked_add(1)?;
                                }
                            }
                        }
                        _ => return None,
                    }
                    if format & 0x80 != 0 {
                        for _ in 0..r.u8().ok()? {
                            let (code, sid) = (r.u8().ok()?, r.u16_be().ok()?);
                            let name = self.sid_name(sid)?;
                            *codes.get_mut(usize::from(code))? =
                                self.names.get(name).copied().unwrap_or(0);
                        }
                    }
                    Some(())
                };
                let _done = read();
            }
        }
        codes
    }

    /// Whether it came in an OpenType font.
    #[must_use]
    pub fn is_wrapped(&self) -> bool {
        self.wrapped
    }

    /// The box that all its glyphs lie in (`FontBBox`), as the font states it, in glyph units.
    #[must_use]
    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.bounds
    }

    /// Whether this is a CID-keyed font (glyphs chosen by CID, not name).
    #[must_use]
    pub fn is_cid(&self) -> bool {
        self.cid
    }

    #[must_use]
    pub fn glyph_count(&self) -> u16 {
        u16::try_from(self.charstrings.len()).unwrap_or(u16::MAX)
    }

    /// The font matrix: glyph units to text space (usually 1/1000).
    #[must_use]
    pub fn matrix(&self) -> [f64; 6] {
        self.matrix
    }

    /// The glyph named `name` (simple fonts).
    #[must_use]
    pub fn glyph_by_name(&self, name: &[u8]) -> Option<u16> {
        self.names.get(name).copied().filter(|&g| g != 0)
    }

    /// The glyph the built-in encoding gives `code` (simple fonts).
    #[must_use]
    pub fn glyph_by_code(&self, code: u8) -> Option<u16> {
        self.encoding.get(usize::from(code)).copied().filter(|&g| g != 0)
    }

    /// The glyph for `cid` (0 is the missing glyph's, always glyph 0): through the charset in a CID-keyed font.
    /// One that is not CID-keyed, used as a CID font, takes CIDs as glyph indices; so does one in an OpenType
    /// wrapper, as `FreeType` and so both `MuPDF` and `PDFium` have it.
    #[must_use]
    pub fn glyph_by_cid(&self, cid: u16) -> Option<u16> {
        if self.cid && !self.wrapped && cid != 0 {
            self.cids.get(&cid).copied()
        } else {
            (cid < self.glyph_count()).then_some(cid)
        }
    }

    /// The outline of glyph `gid`, in glyph units (before the font matrix).
    ///
    /// # Errors
    /// [`Error::TooDeep`] for subroutines nested past the limit, [`Error::Exhausted`] when the
    /// fuel runs out, [`Error::Malformed`] for a charstring that breaks the rules.
    pub fn outline(&self, gid: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
        let mut machine = Machine::default();
        self.glyph(gid, fuel, &mut machine, true)?;
        machine.close();
        let mut ops = machine.ops;
        if let Some(Some([a, b, c, d, e, f])) = self.fd_matrices.get(self.fd_of(gid)?) {
            let t = |p: Point| Point::new(a * p.x + c * p.y + e, b * p.x + d * p.y + f);
            for op in &mut ops {
                *op = match *op {
                    Op::MoveTo(p) => Op::MoveTo(t(p)),
                    Op::LineTo(p) => Op::LineTo(t(p)),
                    Op::QuadTo(q, p) => Op::QuadTo(t(q), t(p)),
                    Op::CurveTo(q, r, p) => Op::CurveTo(t(q), t(r), t(p)),
                    Op::Close => Op::Close,
                };
            }
        }
        Ok(Outline { ops })
    }

    /// The advance of glyph `gid`, in glyph units: read from the front of its charstring, no
    /// further than the operator that carries it.
    ///
    /// # Errors
    /// As [`Font::outline`].
    pub fn advance(&self, gid: u16, fuel: &mut Fuel) -> Result<f64, Error> {
        let mut m = Machine { only_width: true, ..Machine::default() };
        self.glyph(gid, fuel, &mut m, false)?;
        let Some(private) = self.privates.get(self.fd_of(gid)?) else { return Ok(0.0) };
        Ok(match m.width {
            Width::Stated(w) => private.nominal_width + w,
            Width::Unread | Width::Absent => private.default_width,
        })
    }

    /// Every glyph with a name, and that name (simple fonts).
    pub fn names(&self) -> impl Iterator<Item = (&[u8], u16)> + '_ {
        self.names.iter().map(|(n, &g)| (n.as_slice(), g))
    }

    /// The font DICT glyph `gid` uses (0 for simple fonts).
    fn fd_of(&self, gid: u16) -> Result<usize, Error> {
        Ok(match &self.fd_select {
            Some(select) => usize::from(*select.get(usize::from(gid)).ok_or(Error::Malformed)?),
            None => 0,
        })
    }

    fn glyph(
        &self,
        gid: u16,
        fuel: &mut Fuel,
        m: &mut Machine,
        accents: bool,
    ) -> Result<(), Error> {
        let data = self.data.as_ref();
        let code = self.charstrings.get(data, usize::from(gid)).ok_or(Error::Malformed)?;
        let fd = self.fd_of(gid)?;
        let local = self.privates.get(fd).map(|p| &p.subrs);
        let context = Context { data, global: &self.global_subrs, local };
        match m.run(&context, code, 0, fuel)? {
            End::Done => Ok(()),
            End::Seac { dx, dy, base, accent } if accents => {
                // An accented glyph from two Standard-encoded glyphs (#5177, endchar).
                let find = |code: u8| {
                    Base::Standard.glyph(code).and_then(|n| self.glyph_by_name(n.as_bytes()))
                };
                let (Some(b), Some(a)) = (find(base), find(accent)) else { return Ok(()) };
                let mut base_m = Machine::default();
                self.glyph(b, fuel, &mut base_m, false)?;
                base_m.close();
                let mut accent_m = Machine { offset: Point::new(dx, dy), ..Machine::default() };
                self.glyph(a, fuel, &mut accent_m, false)?;
                accent_m.close();
                m.ops.extend(base_m.ops);
                m.ops.extend(accent_m.ops);
                Ok(())
            }
            End::Seac { .. } => Err(Error::TooDeep),
        }
    }
}

fn read_charset(data: &[u8], at: usize, glyphs: usize) -> Result<Vec<u16>, Error> {
    let mut r = Reader::new(data);
    r.seek(at)?;
    let mut out = Vec::with_capacity(glyphs);
    out.push(0);
    match r.u8()? {
        0 => {
            while out.len() < glyphs {
                out.push(r.u16_be()?);
            }
        }
        format @ (1 | 2) => {
            while out.len() < glyphs {
                let start = r.u16_be()?;
                let left = if format == 1 { u16::from(r.u8()?) } else { r.u16_be()? };
                for i in 0..=left {
                    if out.len() >= glyphs {
                        break;
                    }
                    out.push(start.saturating_add(i));
                }
            }
        }
        _ => return Err(Error::Malformed),
    }
    Ok(out)
}

fn read_fd_select(data: &[u8], at: usize, glyphs: usize) -> Result<Vec<u8>, Error> {
    let mut r = Reader::new(data);
    r.seek(at)?;
    match r.u8()? {
        0 => Ok(r.take(glyphs)?.to_vec()),
        3 => {
            let ranges = usize::from(r.u16_be()?);
            let mut out = vec![0u8; glyphs];
            let mut bounds = Vec::new();
            for _ in 0..ranges {
                bounds.push((usize::from(r.u16_be()?), r.u8()?));
            }
            let sentinel = usize::from(r.u16_be()?).min(glyphs);
            // Each range starts after the last (TN 5176, §19): so they are disjoint and filling them is
            // linear in the glyphs. The first should start at glyph 0; glyphs before it have the first DICT.
            let increasing = bounds.windows(2).all(|w| matches!(w, [a, b] if a.0 < b.0));
            if !increasing {
                return Err(Error::Malformed);
            }
            for (i, &(start, fd)) in bounds.iter().enumerate() {
                let end = bounds.get(i.saturating_add(1)).map_or(sentinel, |b| b.0).min(glyphs);
                for slot in out.get_mut(start.min(end)..end).unwrap_or_default() {
                    *slot = fd;
                }
            }
            Ok(out)
        }
        _ => Err(Error::Malformed),
    }
}

/// What a charstring interpreter needs to call subroutines.
struct Context<'a> {
    data: &'a [u8],
    global: &'a Index,
    local: Option<&'a Index>,
}

/// How a charstring ended.
enum End {
    Done,
    /// `endchar` with four arguments: an accent over a base, by Standard codes.
    Seac {
        dx: f64,
        dy: f64,
        base: u8,
        accent: u8,
    },
}

/// A charstring's width: an optional argument before those of its first operator.
#[derive(Default, Clone, Copy, PartialEq)]
enum Width {
    /// The first operator has not come yet.
    #[default]
    Unread,
    Absent,
    /// Counted from the Private DICT's `nominalWidthX`.
    Stated(f64),
}

/// The Type 2 interpreter's state.
#[derive(Default)]
struct Machine {
    stack: Vec<f64>,
    x: f64,
    y: f64,
    open: bool,
    stems: usize,
    width: Width,
    /// Stop once the width is known.
    only_width: bool,
    transient: Vec<f64>,
    ops: Vec<Op>,
    /// Added to every point: an accent's offset.
    offset: Point,
    ended: bool,
}

impl Machine {
    fn point(&self) -> Point {
        Point::new(self.x + self.offset.x, self.y + self.offset.y)
    }

    fn close(&mut self) {
        if self.open {
            self.ops.push(Op::Close);
            self.open = false;
        }
    }

    fn move_to(&mut self, dx: f64, dy: f64) {
        self.close();
        self.x += dx;
        self.y += dy;
        self.ops.push(Op::MoveTo(self.point()));
        self.open = true;
    }

    fn line_to(&mut self, dx: f64, dy: f64) {
        if !self.open {
            self.move_to(0.0, 0.0);
        }
        self.x += dx;
        self.y += dy;
        self.ops.push(Op::LineTo(self.point()));
    }

    fn curve_to(&mut self, d: [f64; 6]) {
        if !self.open {
            self.move_to(0.0, 0.0);
        }
        let [dx1, dy1, dx2, dy2, dx3, dy3] = d;
        self.x += dx1;
        self.y += dy1;
        let c1 = self.point();
        self.x += dx2;
        self.y += dy2;
        let c2 = self.point();
        self.x += dx3;
        self.y += dy3;
        self.ops.push(Op::CurveTo(c1, c2, self.point()));
    }

    /// Drops the width: the first stack-clearing operator may carry one argument more than it
    /// takes (`expected` is what it takes; `even` means any even count).
    fn take_width(&mut self, expected: Option<usize>) {
        if self.width != Width::Unread {
            return;
        }
        self.width = Width::Absent;
        let extra = match expected {
            Some(n) => self.stack.len() > n,
            None => self.stack.len() % 2 == 1,
        };
        if extra && !self.stack.is_empty() {
            self.width = Width::Stated(self.stack.remove(0));
        }
        self.ended |= self.only_width;
    }

    fn push(&mut self, v: f64) -> Result<(), Error> {
        if self.stack.len() >= MAX_STACK {
            return Err(Error::Malformed);
        }
        self.stack.push(v);
        Ok(())
    }

    fn pop(&mut self) -> Result<f64, Error> {
        self.stack.pop().ok_or(Error::Malformed)
    }

    #[expect(clippy::too_many_lines, reason = "one interpreter: the operators side by side")]
    fn run(
        &mut self,
        ctx: &Context<'_>,
        code: &[u8],
        depth: u32,
        fuel: &mut Fuel,
    ) -> Result<End, Error> {
        if depth > MAX_SUBR_DEPTH {
            return Err(Error::TooDeep);
        }
        let mut r = Reader::new(code);
        while !r.is_at_end() && !self.ended {
            fuel.spend(1)?;
            if self.ops.len() > MAX_OPS {
                return Err(Error::Exhausted);
            }
            let b0 = r.u8()?;
            match b0 {
                28 => self.push(f64::from(i16::from_be_bytes(r.array::<2>()?)))?,
                32..=246 => self.push(f64::from(b0) - 139.0)?,
                247..=250 => {
                    self.push((f64::from(b0) - 247.0) * 256.0 + f64::from(r.u8()?) + 108.0)?;
                }
                251..=254 => {
                    self.push(-(f64::from(b0) - 251.0) * 256.0 - f64::from(r.u8()?) - 108.0)?;
                }
                255 => self.push(f64::from(i32::from_be_bytes(r.array::<4>()?)) / 65536.0)?,
                // Stems: counted for hint masks, otherwise ignored.
                1 | 3 | 18 | 23 => {
                    self.take_width(None);
                    self.stems = self.stems.saturating_add(self.stack.len() / 2);
                    self.stack.clear();
                }
                19 | 20 => {
                    // A mask may follow implicit vstems on the stack.
                    self.take_width(None);
                    self.stems = self.stems.saturating_add(self.stack.len() / 2);
                    self.stack.clear();
                    r.skip(self.stems.div_ceil(8))?;
                }
                21 => {
                    self.take_width(Some(2));
                    let dy = self.pop()?;
                    let dx = self.pop()?;
                    self.move_to(dx, dy);
                    self.stack.clear();
                }
                22 => {
                    self.take_width(Some(1));
                    let dx = self.pop()?;
                    self.move_to(dx, 0.0);
                    self.stack.clear();
                }
                4 => {
                    self.take_width(Some(1));
                    let dy = self.pop()?;
                    self.move_to(0.0, dy);
                    self.stack.clear();
                }
                5 => {
                    let args = std::mem::take(&mut self.stack);
                    for &[dx, dy] in args.as_chunks::<2>().0 {
                        self.line_to(dx, dy);
                    }
                }
                6 | 7 => {
                    let mut horizontal = b0 == 6;
                    for d in std::mem::take(&mut self.stack) {
                        if horizontal {
                            self.line_to(d, 0.0);
                        } else {
                            self.line_to(0.0, d);
                        }
                        horizontal = !horizontal;
                    }
                }
                8 => {
                    let args = std::mem::take(&mut self.stack);
                    for &six in args.as_chunks::<6>().0 {
                        self.curve_to(six);
                    }
                }
                24 => {
                    // rcurveline: curves, then a line.
                    let args = std::mem::take(&mut self.stack);
                    let (curves, line) = args.split_at(args.len().saturating_sub(2));
                    for &six in curves.as_chunks::<6>().0 {
                        self.curve_to(six);
                    }
                    if let [dx, dy] = line {
                        self.line_to(*dx, *dy);
                    }
                }
                25 => {
                    // rlinecurve: lines, then a curve.
                    let args = std::mem::take(&mut self.stack);
                    let (lines, curve) = args.split_at(args.len().saturating_sub(6));
                    for &[dx, dy] in lines.as_chunks::<2>().0 {
                        self.line_to(dx, dy);
                    }
                    if let Ok(six) = <[f64; 6]>::try_from(curve) {
                        self.curve_to(six);
                    }
                }
                26 | 27 => {
                    // vvcurveto / hhcurveto: an optional leading offset, then curves of four.
                    let mut args = std::mem::take(&mut self.stack);
                    let mut lead = if args.len() % 4 == 1 { args.remove(0) } else { 0.0 };
                    for &[a, b, c, d] in args.as_chunks::<4>().0 {
                        if b0 == 26 {
                            self.curve_to([lead, a, b, c, 0.0, d]);
                        } else {
                            self.curve_to([a, lead, b, c, d, 0.0]);
                        }
                        lead = 0.0;
                    }
                }
                30 | 31 => {
                    // vhcurveto / hvcurveto: alternating tangents, a last argument maybe.
                    let args = std::mem::take(&mut self.stack);
                    let mut horizontal = b0 == 31;
                    let fours = args.as_chunks::<4>().0;
                    let extra = if args.len() % 4 == 1 { args.last().copied() } else { None };
                    for (i, &[a, b, c, d]) in fours.iter().enumerate() {
                        let last = if i.saturating_add(1) == fours.len() {
                            extra.unwrap_or(0.0)
                        } else {
                            0.0
                        };
                        if horizontal {
                            self.curve_to([a, 0.0, b, c, last, d]);
                        } else {
                            self.curve_to([0.0, a, b, c, d, last]);
                        }
                        horizontal = !horizontal;
                    }
                }
                10 | 29 => {
                    let index =
                        if b0 == 10 { ctx.local.ok_or(Error::Malformed)? } else { ctx.global };
                    let n = self.pop()?;
                    let i = int(n).checked_add(index.bias()).ok_or(Error::Malformed)?;
                    let sub = usize::try_from(i)
                        .ok()
                        .and_then(|i| index.get(ctx.data, i))
                        .ok_or(Error::Malformed)?;
                    if let End::Seac { dx, dy, base, accent } =
                        self.run(ctx, sub, depth.saturating_add(1), fuel)?
                    {
                        return Ok(End::Seac { dx, dy, base, accent });
                    }
                }
                11 => return Ok(End::Done),
                14 => {
                    // endchar: an optional width, and four arguments for an accented glyph.
                    if self.width == Width::Unread
                        && (self.stack.len() == 1 || self.stack.len() == 5)
                    {
                        self.width = Width::Stated(self.stack.remove(0));
                    }
                    self.close();
                    self.ended = true;
                    if self.only_width {
                        return Ok(End::Done);
                    }
                    if let [dx, dy, base, accent] = self.stack.as_slice() {
                        let code = |v: f64| u8::try_from(int(v)).ok();
                        if let (Some(base), Some(accent)) = (code(*base), code(*accent)) {
                            return Ok(End::Seac { dx: *dx, dy: *dy, base, accent });
                        }
                    }
                    return Ok(End::Done);
                }
                12 => self.escape(r.u8()?)?,
                _ => return Err(Error::Malformed),
            }
        }
        Ok(End::Done)
    }

    /// The two-byte operators: flex, and the arithmetic and storage ones.
    #[expect(clippy::too_many_lines, reason = "one operator table: the escapes side by side")]
    fn escape(&mut self, b1: u8) -> Result<(), Error> {
        let args = |m: &mut Self, n: usize| -> Result<Vec<f64>, Error> {
            let start = m.stack.len().checked_sub(n).ok_or(Error::Malformed)?;
            Ok(m.stack.split_off(start))
        };
        match b1 {
            35 => {
                // flex: two curves; the depth argument is for hinting.
                let a = args(self, 13)?;
                if let [a1, a2, a3, a4, a5, a6, b1, b2, b3, b4, b5, b6, _depth] = a.as_slice() {
                    self.curve_to([*a1, *a2, *a3, *a4, *a5, *a6]);
                    self.curve_to([*b1, *b2, *b3, *b4, *b5, *b6]);
                }
                self.stack.clear();
            }
            34 => {
                let a = args(self, 7)?;
                if let [dx1, dx2, dy2, dx3, dx4, dx5, dx6] = a.as_slice() {
                    self.curve_to([*dx1, 0.0, *dx2, *dy2, *dx3, 0.0]);
                    self.curve_to([*dx4, 0.0, *dx5, -*dy2, *dx6, 0.0]);
                }
                self.stack.clear();
            }
            36 => {
                let a = args(self, 9)?;
                if let [dx1, dy1, dx2, dy2, dx3, dx4, dx5, dy5, dx6] = a.as_slice() {
                    self.curve_to([*dx1, *dy1, *dx2, *dy2, *dx3, 0.0]);
                    self.curve_to([*dx4, 0.0, *dx5, *dy5, *dx6, -(dy1 + dy2 + dy5)]);
                }
                self.stack.clear();
            }
            37 => {
                let a = args(self, 11)?;
                if let [d1, d2, d3, d4, d5, d6, d7, d8, d9, d10, d11] = a.as_slice() {
                    let dx = d1 + d3 + d5 + d7 + d9;
                    let dy = d2 + d4 + d6 + d8 + d10;
                    let (last_x, last_y) =
                        if dx.abs() > dy.abs() { (*d11, -dy) } else { (-dx, *d11) };
                    self.curve_to([*d1, *d2, *d3, *d4, *d5, *d6]);
                    self.curve_to([*d7, *d8, *d9, *d10, last_x, last_y]);
                }
                self.stack.clear();
            }
            // Arithmetic, as #5177 §4.4 defines it.
            3 | 4 | 10 | 11 | 12 | 15 | 24 => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(match b1 {
                    3 => f64::from(u8::from(a != 0.0 && b != 0.0)),
                    4 => f64::from(u8::from(a != 0.0 || b != 0.0)),
                    10 => a + b,
                    11 => a - b,
                    12 => {
                        if b == 0.0 {
                            0.0
                        } else {
                            a / b
                        }
                    }
                    15 => f64::from(u8::from(a.total_cmp(&b).is_eq())),
                    _ => a * b,
                })?;
            }
            5 | 9 | 14 | 26 => {
                let a = self.pop()?;
                self.push(match b1 {
                    5 => f64::from(u8::from(a == 0.0)),
                    9 => a.abs(),
                    14 => -a,
                    _ => a.abs().sqrt(),
                })?;
            }
            18 => {
                self.pop()?;
            }
            27 => {
                let a = self.pop()?;
                self.push(a)?;
                self.push(a)?;
            }
            28 => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(b)?;
                self.push(a)?;
            }
            23 => self.push(0.5)?,
            20 | 21 => {
                if self.transient.is_empty() {
                    self.transient = vec![0.0; TRANSIENT];
                }
                let i = self.pop()?;
                let slot = usize::try_from(int(i))
                    .ok()
                    .filter(|&i| i < TRANSIENT)
                    .ok_or(Error::Malformed)?;
                if b1 == 20 {
                    let v = self.pop()?;
                    *self.transient.get_mut(slot).ok_or(Error::Malformed)? = v;
                } else {
                    let v = *self.transient.get(slot).ok_or(Error::Malformed)?;
                    self.push(v)?;
                }
            }
            22 => {
                let v2 = self.pop()?;
                let v1 = self.pop()?;
                let s2 = self.pop()?;
                let s1 = self.pop()?;
                self.push(if v1 <= v2 { s1 } else { s2 })?;
            }
            29 => {
                let i = self.pop()?;
                let len = self.stack.len();
                let from = usize::try_from(int(i).max(0))
                    .ok()
                    .and_then(|i| len.checked_sub(i.checked_add(1)?));
                let v = from.and_then(|f| self.stack.get(f)).copied().ok_or(Error::Malformed)?;
                self.push(v)?;
            }
            30 => {
                let j = int(self.pop()?);
                let n = usize::try_from(int(self.pop()?)).map_err(|_e| Error::Malformed)?;
                let start = self.stack.len().checked_sub(n).ok_or(Error::Malformed)?;
                let part = self.stack.get_mut(start..).ok_or(Error::Malformed)?;
                if !part.is_empty() {
                    let len = i64::try_from(part.len()).map_err(|_e| Error::Malformed)?;
                    let shift =
                        usize::try_from(j.rem_euclid(len)).map_err(|_e| Error::Malformed)?;
                    part.rotate_right(shift);
                }
            }
            // Deprecated or reserved: dotsection does nothing; others are errors.
            0 => self.stack.clear(),
            _ => return Err(Error::Malformed),
        }
        Ok(())
    }
}
