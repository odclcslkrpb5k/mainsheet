//! Type 1 fonts (Adobe Type 1 Font Format, and ISO 32000-2 §9.9 for `FontFile`): the clear-text
//! header, the `eexec`-encrypted private part, and Type 1 charstrings, read from hostile data.
//!
//! The private part is decrypted once, when the font is parsed; its subroutines and charstrings
//! are found by their stated lengths (never by scanning for the next keyword inside binary
//! data). Charstrings are decrypted and interpreted on demand under the caller's [`Fuel`], with
//! the limits of the format: an argument stack of [`MAX_STACK`], subroutines nested at most
//! [`MAX_SUBR_DEPTH`] deep, and accents (`seac`) one level only.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::encoding::Base;
use crate::{Error, Fuel, MAX_OPS, Op, Outline, Point};

/// The Type 1 interpreter's argument stack (the format's limit is 24; PostScript others push
/// a little more).
pub const MAX_STACK: usize = 48;

/// Subroutine nesting allowed.
pub const MAX_SUBR_DEPTH: u32 = 10;

/// The encryption keys (Type 1 Font Format, §7): `eexec` for the private part, 4330 for
/// charstrings; the two multipliers of the cipher.
const EEXEC_KEY: u16 = 55665;
const CHARSTRING_KEY: u16 = 4330;
const C1: u16 = 52845;
const C2: u16 = 22719;

/// Charstrings and subroutines one font may define: bounded against a hostile count.
const MAX_ENTRIES: usize = 65_536;

/// The master designs of a multiple-master font (Type 1 Font Format, supplement TN 5015): at
/// most 16, four axes with a master at each corner.
const MAX_MASTERS: usize = 16;

/// Decrypts `data` with `key`, dropping the first `skip` plaintext bytes.
fn decrypt(data: &[u8], key: u16, skip: usize) -> Vec<u8> {
    let mut r = key;
    let mut out = Vec::with_capacity(data.len().saturating_sub(skip));
    for (i, &c) in data.iter().enumerate() {
        if i >= skip {
            out.push(c ^ u8::try_from(r >> 8).unwrap_or(0));
        }
        r = u16::from(c).wrapping_add(r).wrapping_mul(C1).wrapping_add(C2);
    }
    out
}

/// Decrypts a charstring or subroutine whose first `skip` bytes say nothing; with `None`, for a `lenIV` of -1, it is not
/// encrypted.
#[must_use]
pub fn charstring(data: &[u8], skip: Option<usize>) -> Cow<'_, [u8]> {
    match skip {
        Some(skip) => Cow::Owned(decrypt(data, CHARSTRING_KEY, skip)),
        None => Cow::Borrowed(data),
    }
}

/// What a glyph's program calls for, decrypted: a font file that was parsed, or one that a PostScript program has built
/// from dictionaries.
pub trait Charstrings {
    fn subroutine(&self, index: usize) -> Option<Cow<'_, [u8]>>;
    /// The program of the glyph called `name`.
    fn named(&self, name: &[u8]) -> Option<Cow<'_, [u8]>>;
}

/// A glyph as its program draws it, in glyph units.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawn {
    pub outline: Outline,
    /// How far the next one is from it.
    pub advance: Point,
    /// Where the glyph says that it begins: its left side bearing.
    pub bearing: Point,
}

/// Runs `program`, a glyph of `font`, with `weights` as each master's share, for a multiple-master font.
///
/// # Errors
/// [`Error::TooDeep`], [`Error::Exhausted`] or [`Error::Malformed`].
pub fn draw(
    font: &impl Charstrings,
    program: &[u8],
    weights: &[f64],
    fuel: &mut Fuel,
) -> Result<Drawn, Error> {
    let mut m = Machine { weights: weights.to_vec(), ..Machine::default() };
    glyph(font, program, fuel, &mut m, true)?;
    m.close();
    let advance = Point::new(m.width, m.rise);
    Ok(Drawn { outline: Outline { ops: m.ops }, advance, bearing: m.bearing })
}

/// A parsed Type 1 font.
#[derive(Debug, Clone)]
pub struct Font {
    /// Every subroutine and charstring, decrypted once when the font is parsed (so a call
    /// costs no more than its fuel); `subrs` and `charstrings` are ranges of it.
    plain: Vec<u8>,
    subrs: Vec<(usize, usize)>,
    charstrings: Vec<(usize, usize)>,
    names: BTreeMap<Vec<u8>, usize>,
    encoding: Vec<Option<Vec<u8>>>,
    matrix: [f64; 6],
    /// A multiple-master font's share of each master design; empty for any other font.
    weights: Vec<f64>,
}

/// The bytes after the last whitespace-separated occurrence of `keyword` in `data`.
fn after(data: &[u8], keyword: &[u8]) -> Option<usize> {
    data.windows(keyword.len())
        .position(|w| w == keyword)
        .and_then(|i| i.checked_add(keyword.len()))
}

/// Whitespace-separated words from `at`, with their positions.
fn words(data: &[u8], mut at: usize) -> impl Iterator<Item = (usize, &[u8])> + '_ {
    std::iter::from_fn(move || {
        while data.get(at).is_some_and(u8::is_ascii_whitespace) {
            at = at.saturating_add(1);
        }
        let start = at;
        let first = *data.get(at)?;
        at = at.saturating_add(1);
        if !b"[]{}".contains(&first) {
            while data.get(at).is_some_and(|c| !c.is_ascii_whitespace() && !b"[]{}/".contains(c)) {
                at = at.saturating_add(1);
            }
        }
        Some((at, data.get(start..at)?))
    })
}

fn int(word: &[u8]) -> Option<usize> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// The numbers of the clear-text part's array `key`, `[a b c ...]`: at most `most`.
fn read_numbers(clear: &[u8], key: &[u8], most: usize) -> Vec<f64> {
    let Some(at) = after(clear, key) else { return Vec::new() };
    words(clear, at)
        .map(|(_, w)| w)
        .skip_while(|w| *w == b"[" || *w == b"{")
        .take_while(|w| *w != b"]" && *w != b"}")
        .take(most)
        .filter_map(|w| std::str::from_utf8(w).ok()?.parse().ok())
        .collect()
}

/// A multiple-master font's `/WeightVector`: empty when there is none, or it is not one finite
/// share per master.
fn read_weights(clear: &[u8]) -> Vec<f64> {
    let weights = read_numbers(clear, b"/WeightVector", MAX_MASTERS);
    if weights.iter().all(|w| w.is_finite()) { weights } else { Vec::new() }
}

/// The clear-text part's font matrix: `/FontMatrix [a b c d e f]`.
fn read_matrix(clear: &[u8]) -> [f64; 6] {
    let default = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];
    match <[f64; 6]>::try_from(read_numbers(clear, b"/FontMatrix", 6)) {
        Ok(m) if m.iter().all(|v| v.is_finite()) => m,
        _ => default,
    }
}

/// The clear-text part's encoding: Standard, or `dup code /name put` entries.
fn read_encoding(clear: &[u8]) -> Vec<Option<Vec<u8>>> {
    let mut codes = vec![None; 256];
    let Some(at) = after(clear, b"/Encoding") else { return codes };
    let mut iter = words(clear, at).map(|(_, w)| w).peekable();
    if iter.peek() == Some(&&b"StandardEncoding"[..]) {
        for (code, slot) in (0u8..=255).zip(codes.iter_mut()) {
            *slot = Base::Standard.glyph(code).map(|n| n.as_bytes().to_vec());
        }
        return codes;
    }
    let found: Vec<&[u8]> =
        iter.take_while(|w| *w != b"def" && *w != b"readonly").take(256 * 5 + 8).collect();
    for window in found.windows(4) {
        if let [b"dup", code, name, b"put"] = window
            && let (Some(code), Some(name)) = (int(code), name.strip_prefix(b"/"))
            && let Some(slot) = codes.get_mut(code)
        {
            *slot = Some(name.to_vec());
        }
    }
    codes
}

impl Font {
    /// Parses a Type 1 font: clear text, then the `eexec` part (binary or hex). `clear_len`,
    /// the PDF stream's `/Length1`, says where the encrypted part starts if given.
    ///
    /// # Errors
    /// [`Error::Malformed`] when the font has no encrypted part or no charstrings.
    pub fn parse(data: &[u8], clear_len: Option<usize>) -> Result<Self, Error> {
        // A PFB file: segments with six-byte headers. Joined, they make the same layout.
        let joined;
        let (data, clear_len) = if data.first() == Some(&0x80) {
            joined = pfb_body(data)?;
            // What the length counts, with the headers or without, nobody can tell.
            (&joined[..], None)
        } else {
            (data, clear_len)
        };
        let start = match clear_len.filter(|&l| l > 0 && l < data.len()) {
            Some(l) => l,
            None => after(data, b"eexec").ok_or(Error::Malformed)?,
        };
        let clear = data.get(..start).ok_or(Error::Truncated)?;
        let mut rest = data.get(start..).ok_or(Error::Truncated)?;
        while rest.first().is_some_and(u8::is_ascii_whitespace) {
            rest = rest.get(1..).unwrap_or_default();
        }
        // Hex if its first four bytes are hex digits (Type 1 Font Format, §7.2).
        let encrypted: Vec<u8> = if rest.iter().take(4).all(u8::is_ascii_hexdigit)
            && rest.len() >= 4
        {
            let digits: Vec<u8> = rest.iter().copied().filter(u8::is_ascii_hexdigit).collect();
            digits
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[h, l]| {
                    let v = |d: u8| {
                        char::from(d).to_digit(16).and_then(|v| u8::try_from(v).ok()).unwrap_or(0)
                    };
                    v(h) << 4 | v(l)
                })
                .collect()
        } else {
            rest.to_vec()
        };
        let private = decrypt(&encrypted, EEXEC_KEY, 4);
        let len_iv = match after(&private, b"/lenIV").and_then(|at| words(&private, at).next()) {
            Some((_, b"-1")) => None,
            word => Some(word.and_then(|(_, w)| int(w)).filter(|&n| n <= 16).unwrap_or(4)),
        };
        let subrs = read_subrs(&private);
        let (charstrings, names) = read_charstrings(&private)?;
        // Each range decrypted into one buffer: no larger than twice the private part (the
        // subroutines are disjoint, and so are the charstrings).
        let mut plain = Vec::new();
        let mut decrypt_range = |&(start, end): &(usize, usize)| {
            let code = private.get(start..end).unwrap_or_default();
            let from = plain.len();
            match len_iv {
                Some(skip) => plain.extend(decrypt(code, CHARSTRING_KEY, skip)),
                None => plain.extend_from_slice(code),
            }
            (from, plain.len())
        };
        let subrs = subrs.iter().map(&mut decrypt_range).collect();
        let charstrings = charstrings.iter().map(&mut decrypt_range).collect();
        Ok(Self {
            plain,
            subrs,
            charstrings,
            names,
            encoding: read_encoding(clear),
            matrix: read_matrix(clear),
            weights: read_weights(clear),
        })
    }

    /// A multiple-master font's share of each master design, as the font gives it.
    #[must_use]
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }

    /// Every glyph's name, and its index.
    pub fn names(&self) -> impl Iterator<Item = (&[u8], u16)> + '_ {
        self.names.iter().filter_map(|(n, &g)| Some((n.as_slice(), u16::try_from(g).ok()?)))
    }

    #[must_use]
    pub fn matrix(&self) -> [f64; 6] {
        self.matrix
    }

    /// The charstring named `name`, as an index.
    #[must_use]
    pub fn glyph_by_name(&self, name: &[u8]) -> Option<u16> {
        u16::try_from(*self.names.get(name)?).ok()
    }

    /// The glyph the font's built-in encoding gives `code`.
    #[must_use]
    pub fn glyph_by_code(&self, code: u8) -> Option<u16> {
        let name = self.encoding.get(usize::from(code))?.as_ref()?;
        self.glyph_by_name(name)
    }

    fn charstring(&self, range: (usize, usize)) -> Option<&[u8]> {
        self.plain.get(range.0..range.1)
    }

    /// The outline of charstring `index`, in glyph units.
    ///
    /// # Errors
    /// [`Error::TooDeep`], [`Error::Exhausted`] or [`Error::Malformed`].
    pub fn outline(&self, index: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
        self.outline_at(index, &self.weights, fuel)
    }

    /// The outline of charstring `index` with `weights` as each master's share, for a
    /// multiple-master font set to a design of the caller's.
    ///
    /// # Errors
    /// As [`Font::outline`].
    pub fn outline_at(
        &self,
        index: u16,
        weights: &[f64],
        fuel: &mut Fuel,
    ) -> Result<Outline, Error> {
        Ok(draw(self, self.program(index)?, weights, fuel)?.outline)
    }

    /// The advance of charstring `index`, in glyph units: read no further than the operator
    /// that states it.
    ///
    /// # Errors
    /// As [`Font::outline`].
    pub fn advance(&self, index: u16, fuel: &mut Fuel) -> Result<f64, Error> {
        self.advance_at(index, &self.weights, fuel)
    }

    /// [`Font::advance`] with `weights` as each master's share.
    ///
    /// # Errors
    /// As [`Font::outline`].
    pub fn advance_at(&self, index: u16, weights: &[f64], fuel: &mut Fuel) -> Result<f64, Error> {
        let mut m = Machine { weights: weights.to_vec(), only_width: true, ..Machine::default() };
        glyph(self, self.program(index)?, fuel, &mut m, false)?;
        Ok(m.width)
    }

    fn program(&self, index: u16) -> Result<&[u8], Error> {
        let range = *self.charstrings.get(usize::from(index)).ok_or(Error::Malformed)?;
        self.charstring(range).ok_or(Error::Truncated)
    }
}

impl Charstrings for Font {
    fn subroutine(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        self.charstring(*self.subrs.get(index)?).map(Cow::Borrowed)
    }

    fn named(&self, name: &[u8]) -> Option<Cow<'_, [u8]>> {
        self.program(self.glyph_by_name(name)?).ok().map(Cow::Borrowed)
    }
}

fn glyph<F: Charstrings>(
    font: &F,
    program: &[u8],
    fuel: &mut Fuel,
    m: &mut Machine,
    accents: bool,
) -> Result<(), Error> {
    match m.run(font, program, 0, fuel)? {
        End::Done => Ok(()),
        End::Seac { asb, dx, dy, base, accent } if accents => {
            let find = |code: u8| font.named(Base::Standard.glyph(code)?.as_bytes());
            let (Some(b), Some(a)) = (find(base), find(accent)) else { return Ok(()) };
            fuel.spend_usize(a.len().saturating_add(b.len()))?;
            let mut base_m = Machine { weights: m.weights.clone(), ..Machine::default() };
            glyph(font, &b, fuel, &mut base_m, false)?;
            base_m.close();
            // The accent's origin goes to (adx - asb, ady) from the base's (as FreeType).
            let mut accent_m = Machine {
                offset: Point::new(dx - asb, dy),
                weights: m.weights.clone(),
                ..Machine::default()
            };
            glyph(font, &a, fuel, &mut accent_m, false)?;
            accent_m.close();
            m.ops.extend(base_m.ops);
            m.ops.extend(accent_m.ops);
            Ok(())
        }
        End::Seac { .. } => Err(Error::TooDeep),
    }
}

/// A PFB file's ASCII and binary segments, joined.
fn pfb_body(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(&[0x80, kind]) = data.get(at..at.checked_add(2).ok_or(Error::Truncated)?) {
        if kind == 3 {
            break;
        }
        let len_bytes =
            data.get(at.saturating_add(2)..at.saturating_add(6)).ok_or(Error::Truncated)?;
        let len = usize::try_from(u32::from_le_bytes(
            len_bytes.try_into().map_err(|_e| Error::Truncated)?,
        ))
        .map_err(|_e| Error::Truncated)?;
        let start = at.saturating_add(6);
        // The last may promise more than there is.
        let end = start.checked_add(len).ok_or(Error::Truncated)?.min(data.len());
        out.extend_from_slice(data.get(start..end).ok_or(Error::Truncated)?);
        at = end;
    }
    Ok(out)
}

/// After `n RD ` (or `-| `): the `n` bytes that follow, as a range; and the position after.
fn binary_after(
    private: &[u8],
    len_word: &[u8],
    keyword_end: usize,
) -> Option<((usize, usize), usize)> {
    let n = int(len_word)?;
    // Exactly one space separates the keyword from the binary data.
    let start = keyword_end.checked_add(1)?;
    let end = start.checked_add(n)?;
    (end <= private.len()).then_some(((start, end), end))
}

fn read_subrs(private: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let Some(mut at) = after(private, b"/Subrs") else { return out };
    // `dup i n RD <bytes> NP`, repeated.
    loop {
        let w: Vec<(usize, &[u8])> = words(private, at).take(4).collect();
        let [(_, dup), (_, i), (_, n), (rd_end, rd)] = w.as_slice() else { break };
        if *dup != b"dup" {
            // The count and `array` before the first entry; an entry's terminator after it
            // (`NP`, `|`, `noaccess put`). Anything else ends the subroutines.
            if *dup == b"array"
                || int(dup).is_some()
                || [&b"NP"[..], b"|", b"noaccess", b"put"].contains(dup)
            {
                at = w.first().map_or(at, |(p, _)| *p);
                continue;
            }
            break;
        }
        if *rd != b"RD" && *rd != b"-|" {
            break;
        }
        let (Some(index), Some((range, end))) = (int(i), binary_after(private, n, *rd_end)) else {
            break;
        };
        if index >= MAX_ENTRIES {
            break;
        }
        if out.len() <= index {
            out.resize(index.saturating_add(1), (0, 0));
        }
        if let Some(slot) = out.get_mut(index) {
            *slot = range;
        }
        // Then `NP` or `noaccess put`. Each entry moves on, or the reading ends.
        if end <= at {
            break;
        }
        at = end;
    }
    out
}

type Ranges = (Vec<(usize, usize)>, BTreeMap<Vec<u8>, usize>);

fn read_charstrings(private: &[u8]) -> Result<Ranges, Error> {
    let mut ranges = Vec::new();
    let mut names = BTreeMap::new();
    let mut at = after(private, b"/CharStrings").ok_or(Error::Malformed)?;
    loop {
        let w: Vec<(usize, &[u8])> = words(private, at).take(3).collect();
        let [(name_end, name), (_, n), (rd_end, rd)] = w.as_slice() else { break };
        let Some(name) = name.strip_prefix(b"/") else {
            // `dict dup begin` and the like before the first glyph; `end` after the last.
            if *name == b"end" {
                break;
            }
            at = *name_end;
            continue;
        };
        if *rd != b"RD" && *rd != b"-|" {
            at = *name_end;
            continue;
        }
        let Some((range, end)) = binary_after(private, n, *rd_end) else { break };
        names.insert(name.to_vec(), ranges.len());
        ranges.push(range);
        // Each entry moves on, or the reading ends.
        if ranges.len() >= MAX_ENTRIES || end <= at {
            break;
        }
        at = end;
    }
    if ranges.is_empty() {
        return Err(Error::Malformed);
    }
    Ok((ranges, names))
}

/// How a charstring ended.
enum End {
    Done,
    /// `seac`: an accent over a base, by Standard codes.
    Seac {
        asb: f64,
        dx: f64,
        dy: f64,
        base: u8,
        accent: u8,
    },
}

/// The Type 1 interpreter's state.
#[derive(Default)]
struct Machine {
    stack: Vec<f64>,
    /// What `callothersubr` left for `pop`.
    ps: Vec<f64>,
    x: f64,
    y: f64,
    open: bool,
    /// Flex in progress: the points its moves give.
    flex: Option<Vec<Point>>,
    ops: Vec<Op>,
    offset: Point,
    ended: bool,
    /// Each master design's share, for a multiple-master font.
    weights: Vec<f64>,
    width: f64,
    /// The advance's other half, of a font set downwards.
    rise: f64,
    /// The left side bearing, of the glyph and not of the parts of an accented one.
    bearing: Point,
    /// Stop once the width is known.
    only_width: bool,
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

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        if let Some(points) = &mut self.flex {
            points.push(Point::new(self.x + self.offset.x, self.y + self.offset.y));
            return;
        }
        self.close();
        self.ops.push(Op::MoveTo(self.point()));
        self.open = true;
    }

    fn line_by(&mut self, dx: f64, dy: f64) {
        if !self.open {
            self.ops.push(Op::MoveTo(self.point()));
            self.open = true;
        }
        self.x += dx;
        self.y += dy;
        self.ops.push(Op::LineTo(self.point()));
    }

    fn curve_by(&mut self, d: [f64; 6]) {
        if !self.open {
            self.ops.push(Op::MoveTo(self.point()));
            self.open = true;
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

    fn pop(&mut self) -> Result<f64, Error> {
        self.stack.pop().ok_or(Error::Malformed)
    }

    fn push(&mut self, v: f64) -> Result<(), Error> {
        if self.stack.len() >= MAX_STACK {
            return Err(Error::Malformed);
        }
        self.stack.push(v);
        Ok(())
    }

    /// The last `n` arguments, in order.
    fn args<const N: usize>(&mut self) -> Result<[f64; N], Error> {
        let start = self.stack.len().checked_sub(N).ok_or(Error::Malformed)?;
        let tail = self.stack.split_off(start);
        self.stack.clear();
        <[f64; N]>::try_from(tail).map_err(|_e| Error::Malformed)
    }

    #[expect(clippy::too_many_lines, reason = "one interpreter: the operators side by side")]
    fn run<F: Charstrings>(
        &mut self,
        font: &F,
        code: &[u8],
        depth: u32,
        fuel: &mut Fuel,
    ) -> Result<End, Error> {
        if depth > MAX_SUBR_DEPTH {
            return Err(Error::TooDeep);
        }
        let mut at = 0usize;
        let byte = |i: usize| code.get(i).copied().ok_or(Error::Truncated);
        while at < code.len() && !self.ended {
            fuel.spend(1)?;
            if self.ops.len() > MAX_OPS {
                return Err(Error::Exhausted);
            }
            let v = byte(at)?;
            at = at.saturating_add(1);
            match v {
                32..=246 => self.push(f64::from(v) - 139.0)?,
                247..=250 => {
                    let w = byte(at)?;
                    at = at.saturating_add(1);
                    self.push((f64::from(v) - 247.0) * 256.0 + f64::from(w) + 108.0)?;
                }
                251..=254 => {
                    let w = byte(at)?;
                    at = at.saturating_add(1);
                    self.push(-(f64::from(v) - 251.0) * 256.0 - f64::from(w) - 108.0)?;
                }
                255 => {
                    let b = [
                        byte(at)?,
                        byte(at.saturating_add(1))?,
                        byte(at.saturating_add(2))?,
                        byte(at.saturating_add(3))?,
                    ];
                    at = at.saturating_add(4);
                    self.push(f64::from(i32::from_be_bytes(b)))?;
                }
                // Hints: ignored.
                1 | 3 => self.stack.clear(),
                4 => {
                    let [dy] = self.args()?;
                    self.move_by(0.0, dy);
                }
                5 => {
                    let [dx, dy] = self.args()?;
                    self.line_by(dx, dy);
                }
                6 => {
                    let [dx] = self.args()?;
                    self.line_by(dx, 0.0);
                }
                7 => {
                    let [dy] = self.args()?;
                    self.line_by(0.0, dy);
                }
                8 => {
                    let d = self.args::<6>()?;
                    self.curve_by(d);
                }
                9 => {
                    self.close();
                    self.stack.clear();
                }
                10 => {
                    let i = self.pop()?;
                    let index = usize::try_from(int_of(i)).map_err(|_e| Error::Malformed)?;
                    let sub = font.subroutine(index).ok_or(Error::Malformed)?;
                    // One that had to be decrypted for this took as long as it is.
                    if matches!(sub, Cow::Owned(_)) {
                        fuel.spend_usize(sub.len())?;
                    }
                    if let End::Seac { asb, dx, dy, base, accent } =
                        self.run(font, &sub, depth.saturating_add(1), fuel)?
                    {
                        return Ok(End::Seac { asb, dx, dy, base, accent });
                    }
                }
                11 => return Ok(End::Done),
                13 => {
                    // hsbw: the side bearing is where drawing starts.
                    let [sbx, wx] = self.args()?;
                    self.x = sbx;
                    self.y = 0.0;
                    self.bearing = Point::new(sbx, 0.0);
                    self.width = wx;
                    self.ended |= self.only_width;
                }
                14 => {
                    self.close();
                    self.ended = true;
                    return Ok(End::Done);
                }
                21 => {
                    let [dx, dy] = self.args()?;
                    self.move_by(dx, dy);
                }
                22 => {
                    let [dx] = self.args()?;
                    self.move_by(dx, 0.0);
                }
                30 => {
                    let [dy1, dx2, dy2, dx3] = self.args()?;
                    self.curve_by([0.0, dy1, dx2, dy2, dx3, 0.0]);
                }
                31 => {
                    let [dx1, dx2, dy2, dy3] = self.args()?;
                    self.curve_by([dx1, 0.0, dx2, dy2, 0.0, dy3]);
                }
                12 => {
                    let e = byte(at)?;
                    at = at.saturating_add(1);
                    if let Some(end) = self.escape(e)? {
                        return Ok(end);
                    }
                }
                _ => return Err(Error::Malformed),
            }
        }
        Ok(End::Done)
    }

    fn escape(&mut self, e: u8) -> Result<Option<End>, Error> {
        match e {
            // dotsection, vstem3, hstem3: hints.
            0..=2 => self.stack.clear(),
            6 => {
                let [asb, adx, ady, bchar, achar] = self.args()?;
                let code = |v: f64| u8::try_from(int_of(v)).ok();
                self.ended = true;
                return Ok(match (code(bchar), code(achar)) {
                    (Some(base), Some(accent)) => {
                        Some(End::Seac { asb, dx: adx, dy: ady, base, accent })
                    }
                    _ => Some(End::Done),
                });
            }
            7 => {
                let [sbx, sby, wx, wy] = self.args()?;
                self.x = sbx;
                self.y = sby;
                self.bearing = Point::new(sbx, sby);
                self.width = wx;
                self.rise = wy;
                self.ended |= self.only_width;
            }
            12 => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(if b == 0.0 { 0.0 } else { a / b })?;
            }
            16 => self.other_subr()?,
            17 => {
                let v = self.ps.pop().ok_or(Error::Malformed)?;
                self.push(v)?;
            }
            33 => {
                let [x, y] = self.args()?;
                self.x = x;
                self.y = y;
            }
            _ => return Err(Error::Malformed),
        }
        Ok(None)
    }

    /// `callothersubr` (Type 1 Font Format, §8): flex (0, 1, 2) is done here; hint replacement
    /// (3) and anything else hand their arguments back for `pop`.
    fn other_subr(&mut self) -> Result<(), Error> {
        let number = int_of(self.pop()?);
        let count = usize::try_from(int_of(self.pop()?)).map_err(|_e| Error::Malformed)?;
        let start = self.stack.len().checked_sub(count).ok_or(Error::Malformed)?;
        let args = self.stack.split_off(start);
        match number {
            1 => self.flex = Some(Vec::new()),
            // Blending a multiple-master font's designs into 1, 2, 3, 4 or 6 values (TN 5015).
            14..=18 if self.weights.len() > 1 => {
                let results = match number {
                    14 => 1,
                    15 => 2,
                    16 => 3,
                    17 => 4,
                    _ => 6,
                };
                self.ps = self.blend(&args, results)?;
                return Ok(());
            }
            0 => {
                // The flex's seven points: a reference, then the two curves' six.
                let points = self.flex.take().unwrap_or_default();
                if let [_, c1, c2, p1, c3, c4, p2] = points.as_slice() {
                    if !self.open {
                        self.ops.push(Op::MoveTo(self.point()));
                        self.open = true;
                    }
                    self.ops.push(Op::CurveTo(*c1, *c2, *p1));
                    self.ops.push(Op::CurveTo(*c3, *c4, *p2));
                }
                // Then `pop pop setcurrentpoint` takes the end point back.
                self.ps =
                    vec![args.get(2).copied().unwrap_or(0.0), args.get(1).copied().unwrap_or(0.0)];
                return Ok(());
            }
            _ => {}
        }
        // Hint replacement and the rest: the arguments come back in reverse for `pop`.
        self.ps = args;
        Ok(())
    }
}

impl Machine {
    /// `results` values blended from `args`: the first master's values, then for each value the
    /// other masters' differences from it, each taken by its master's share. In the order `pop`
    /// takes them, last first.
    fn blend(&self, args: &[f64], results: usize) -> Result<Vec<f64>, Error> {
        let others = self.weights.get(1..).unwrap_or_default();
        let (firsts, deltas) = args.split_at_checked(results).ok_or(Error::Malformed)?;
        if deltas.len() != results.saturating_mul(others.len()) {
            return Err(Error::Malformed);
        }
        let blended = firsts.iter().zip(deltas.chunks_exact(others.len().max(1)));
        Ok(blended
            .map(|(v, d)| v + d.iter().zip(others).map(|(d, w)| d * w).sum::<f64>())
            .rev()
            .collect())
    }
}

/// `v` truncated to an integer, saturating; NaN is 0.
fn int_of(v: f64) -> i64 {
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
