//! Character maps (ISO 32000-2 §9.7.5): how a string's bytes split into
//! codes, and which CID each code selects. `Identity-H` and `Identity-V` are built in; an
//! embedded `CMap` stream is read with a small tokenizer that understands only the sections a
//! renderer needs (code space, CID ranges and single CIDs) and refuses more entries than
//! [`MAX_ENTRIES`]. The predefined ones are in [`crate::predefined`].

use std::collections::BTreeMap;

/// Entries (code-space ranges, CID ranges, single CIDs) one `CMap` may hold: far more than any
/// real `CMap` (Adobe's largest have a few tens of thousands), bounded against a hostile one.
const MAX_ENTRIES: usize = 100_000;

/// Code-space ranges one `CMap` may hold: real ones have fewer than ten, and every code is
/// checked against each, so a hostile count would make decoding slow per byte.
const MAX_SPACES: usize = 256;

/// The longest code a `CMap` may define, in bytes (§9.7.6.2).
pub const MAX_CODE_LEN: usize = 4;

/// A code-space range: codes of `len` bytes whose every byte lies within its bounds.
#[derive(Debug, Clone, Copy)]
pub struct Space {
    pub len: usize,
    pub low: [u8; MAX_CODE_LEN],
    pub high: [u8; MAX_CODE_LEN],
}

/// A `CMap`, ready to decode strings.
#[derive(Debug, Clone, Default)]
pub struct CMap {
    pub spaces: Vec<Space>,
    /// CID ranges as (first code, last code, first CID), sorted by first code.
    pub ranges: Vec<(u32, u32, u32)>,
    pub identity: bool,
    pub vertical: bool,
}

/// A token of a `CMap` stream.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// A hex string's bytes.
    Hex(Vec<u8>),
    Int(i64),
    Name(Vec<u8>),
    Keyword(Vec<u8>),
    /// `[` and `]`.
    Open,
    Close,
}

fn tokens(data: &[u8]) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let at = |i: usize| data.get(i).copied();
    while let Some(b) = at(i) {
        i = i.saturating_add(1);
        match b {
            b'%' => {
                while at(i).is_some_and(|c| c != b'\n' && c != b'\r') {
                    i = i.saturating_add(1);
                }
            }
            b'<' if at(i) != Some(b'<') => {
                let mut digits = Vec::new();
                while let Some(c) = at(i) {
                    i = i.saturating_add(1);
                    if c == b'>' {
                        break;
                    }
                    if c.is_ascii_hexdigit() {
                        digits.push(c);
                    }
                }
                if digits.len() % 2 == 1 {
                    digits.push(b'0');
                }
                let hex = |d: u8| {
                    char::from(d).to_digit(16).and_then(|v| u8::try_from(v).ok()).unwrap_or(0)
                };
                out.push(Token::Hex(
                    digits.as_chunks::<2>().0.iter().map(|&[h, l]| hex(h) << 4 | hex(l)).collect(),
                ));
            }
            b'/' => {
                let start = i;
                while at(i).is_some_and(|c| !c.is_ascii_whitespace() && !b"/<>[](){}%".contains(&c))
                {
                    i = i.saturating_add(1);
                }
                out.push(Token::Name(data.get(start..i).unwrap_or_default().to_vec()));
            }
            b'[' => out.push(Token::Open),
            b']' => out.push(Token::Close),
            b'(' => {
                // Strings carry nothing a renderer needs here (CMap names, registries): skipped,
                // with their nesting.
                let mut depth = 1u32;
                while let Some(c) = at(i) {
                    i = i.saturating_add(1);
                    match c {
                        b'\\' => i = i.saturating_add(1),
                        b'(' => depth = depth.saturating_add(1),
                        b')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            b'0'..=b'9' | b'-' | b'+' => {
                let start = i.saturating_sub(1);
                while at(i).is_some_and(|c| c.is_ascii_digit()) {
                    i = i.saturating_add(1);
                }
                let text = data.get(start..i).unwrap_or_default();
                if let Some(n) = std::str::from_utf8(text).ok().and_then(|t| t.parse().ok()) {
                    out.push(Token::Int(n));
                }
            }
            c if c.is_ascii_alphabetic() => {
                let start = i.saturating_sub(1);
                while at(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                    i = i.saturating_add(1);
                }
                out.push(Token::Keyword(data.get(start..i).unwrap_or_default().to_vec()));
            }
            _ => {}
        }
        if out.len() > MAX_ENTRIES.saturating_mul(3) {
            break;
        }
    }
    out
}

/// A code's bytes, big-endian, as a number.
#[must_use]
pub fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |v, &b| v.wrapping_shl(8) | u32::from(b))
}

impl Space {
    /// The codes from `low` to `high`; `None` unless both are as long as a code can be, and alike.
    #[must_use]
    pub fn of(low: &[u8], high: &[u8]) -> Option<Self> {
        let len = low.len();
        if len != high.len() || !(1..=MAX_CODE_LEN).contains(&len) {
            return None;
        }
        let padded = |bytes: &[u8]| {
            let mut out = [0; MAX_CODE_LEN];
            for (slot, byte) in out.iter_mut().zip(bytes) {
                *slot = *byte;
            }
            out
        };
        Some(Self { len, low: padded(low), high: padded(high) })
    }
}

impl CMap {
    /// The two-byte identity `CMap` (`Identity-H`, or `Identity-V` when `vertical`).
    #[must_use]
    pub fn identity(vertical: bool) -> Self {
        Self {
            spaces: vec![Space { len: 2, low: [0, 0, 0, 0], high: [0xff, 0xff, 0, 0] }],
            ranges: Vec::new(),
            identity: true,
            vertical,
        }
    }

    /// A predefined `CMap` by name.
    #[must_use]
    pub fn named(name: &[u8]) -> Option<Self> {
        match name {
            b"Identity-H" => Some(Self::identity(false)),
            b"Identity-V" => Some(Self::identity(true)),
            _ => crate::predefined::cmap(name),
        }
    }

    /// An embedded `CMap` stream's content; `None` if it uses a `CMap` that is not predefined, or
    /// defines no code space.
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut cmap = Self::default();
        let toks = tokens(data);
        let mut section: Option<&[u8]> = None;
        let mut args: Vec<Token> = Vec::new();
        let mut last_name: Option<Vec<u8>> = None;
        for t in toks {
            match t {
                Token::Keyword(k) => match k.as_slice() {
                    b"begincodespacerange" | b"begincidrange" | b"begincidchar" => {
                        args.clear();
                        section = Some(match k.as_slice() {
                            b"begincodespacerange" => b"space",
                            b"begincidrange" => b"range",
                            _ => b"char",
                        });
                    }
                    b"endcodespacerange" | b"endcidrange" | b"endcidchar" => section = None,
                    b"usecmap" => {
                        let base = Self::named(last_name.as_deref()?)?;
                        cmap.spaces.extend(base.spaces);
                        // Its own come after, and win.
                        cmap.ranges.extend(base.ranges);
                        cmap.identity |= base.identity;
                    }
                    _ => {}
                },
                Token::Name(n) => last_name = Some(n),
                Token::Int(v) if last_name.as_deref() == Some(b"WMode") => {
                    cmap.vertical = v == 1;
                    last_name = None;
                }
                Token::Open | Token::Close => {}
                other @ (Token::Hex(_) | Token::Int(_)) => {
                    if section.is_some() {
                        args.push(other);
                    }
                }
            }
            match (section, args.as_slice()) {
                (Some(b"space"), [Token::Hex(lo), Token::Hex(hi)]) => {
                    cmap.spaces.extend(Space::of(lo, hi));
                    args.clear();
                }
                (Some(b"range"), [Token::Hex(lo), Token::Hex(hi), Token::Int(cid)]) => {
                    if let Ok(cid) = u32::try_from(*cid) {
                        cmap.ranges.push((number(lo), number(hi), cid));
                    }
                    args.clear();
                }
                (Some(b"char"), [Token::Hex(code), Token::Int(cid)]) => {
                    if let Ok(cid) = u32::try_from(*cid) {
                        let c = number(code);
                        cmap.ranges.push((c, c, cid));
                    }
                    args.clear();
                }
                (Some(_), a) if a.len() > 3 => args.clear(),
                _ => {}
            }
            if cmap.spaces.len().saturating_add(cmap.ranges.len()) > MAX_ENTRIES
                || cmap.spaces.len() > MAX_SPACES
            {
                return None;
            }
        }
        if cmap.spaces.is_empty() {
            return None;
        }
        cmap.ranges = flatten(&cmap.ranges);
        Some(cmap)
    }

    /// One put together elsewhere: what it adds to `base`, or puts in its place. `None` if it is more than a renderer
    /// takes, or defines no code space.
    #[must_use]
    pub fn build(
        base: Option<&Self>,
        spaces: &[Space],
        ranges: &[(u32, u32, u32)],
        vertical: bool,
    ) -> Option<Self> {
        let mut cmap = base.cloned().unwrap_or_default();
        cmap.spaces.extend_from_slice(spaces);
        cmap.ranges.extend_from_slice(ranges);
        cmap.vertical = vertical;
        let is_too_much = cmap.spaces.len().saturating_add(cmap.ranges.len()) > MAX_ENTRIES
            || cmap.spaces.len() > MAX_SPACES;
        if cmap.spaces.is_empty() || is_too_much {
            return None;
        }
        cmap.ranges = flatten(&cmap.ranges);
        Some(cmap)
    }

    /// The next code at the start of `bytes`: its value and length. A code no range covers
    /// takes the shortest length any range has (§9.7.6.3), so decoding always moves on.
    #[must_use]
    pub fn next_code(&self, bytes: &[u8]) -> (u32, usize) {
        for len in 1..=MAX_CODE_LEN {
            let Some(code) = bytes.get(..len) else { break };
            let fits = self.spaces.iter().any(|s| {
                s.len == len
                    && code
                        .iter()
                        .zip(s.low.iter().zip(&s.high))
                        .all(|(b, (lo, hi))| (lo..=hi).contains(&b))
            });
            if fits {
                return (number(code), len);
            }
        }
        let len = self.spaces.iter().map(|s| s.len).min().unwrap_or(1).clamp(1, bytes.len().max(1));
        (number(bytes.get(..len).unwrap_or(bytes)), len)
    }

    /// The CID `code` selects (0, the missing glyph, when none does).
    #[must_use]
    pub fn cid(&self, code: u32) -> u32 {
        if self.identity && self.ranges.is_empty() {
            return code;
        }
        // The ranges are disjoint and sorted (see `flatten`): the one starting at or before.
        let i = self.ranges.partition_point(|r| r.0 <= code);
        let found = i.checked_sub(1).and_then(|i| self.ranges.get(i)).filter(|r| code <= r.1);
        match found {
            Some(&(lo, _, cid)) => cid.saturating_add(code.saturating_sub(lo)),
            None if self.identity => code,
            None => 0,
        }
    }
}

/// Notes in `longer` what the codes `lo` to `hi` stand for, if `bytes` is more than a character: it is the
/// first one's text, and the last character counts up (§9.10.3). The range is within one last byte.
fn note(longer: &mut BTreeMap<u32, Vec<char>>, (lo, hi): (u32, u32), bytes: &[u8]) {
    let units = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b));
    let text: Option<Vec<char>> = char::decode_utf16(units).map(Result::ok).collect();
    let Some(text) = text else { return };
    for (step, code) in (0..256u32).zip(lo..=hi) {
        if longer.len() >= MAX_ENTRIES {
            return;
        }
        let [head @ .., last] = text.as_slice() else { return };
        let last = u32::from(*last).checked_add(step).and_then(char::from_u32);
        if head.is_empty() {
            // Defined again, as one character.
            longer.remove(&code);
        } else if let Some(last) = last {
            longer.insert(code, head.iter().copied().chain([last]).collect());
        }
    }
}

/// The first character of a `ToUnicode` entry: UTF-16, big-endian.
fn first_character(bytes: &[u8]) -> Option<u32> {
    let units = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b));
    char::decode_utf16(units).next()?.ok().map(u32::from)
}

/// The characters a font's codes stand for, from its `/ToUnicode` stream (§9.10.3): the first of
/// each code's text, by ranges as in [`CMap::ranges`].
#[derive(Debug, Clone, Default)]
pub struct ToUnicode {
    ranges: Vec<(u32, u32, u32)>,
    /// The whole text of the codes that stand for more than one character.
    longer: BTreeMap<u32, Vec<char>>,
}

impl ToUnicode {
    /// Every code is the character.
    #[must_use]
    pub fn identity() -> Self {
        // From 1: zero stands for no character.
        Self { ranges: vec![(1, u32::from(u16::MAX), 1)], longer: BTreeMap::new() }
    }

    #[must_use]
    pub fn parse(data: &[u8]) -> Self {
        let mut ranges = Vec::new();
        let mut longer = BTreeMap::new();
        // Inside `bfchar` or `bfrange`: how many codes an entry starts with.
        let mut codes_wanted = None;
        let mut codes: Vec<u32> = Vec::new();
        // Inside a range's array: the code its next entry is for.
        let mut listed = None;
        for t in tokens(data) {
            match t {
                Token::Keyword(k) => {
                    codes.clear();
                    listed = None;
                    codes_wanted = match k.as_slice() {
                        b"beginbfchar" => Some(1usize),
                        b"beginbfrange" => Some(2),
                        _ => None,
                    };
                }
                Token::Open => listed = codes.first().copied(),
                Token::Close => {
                    codes.clear();
                    listed = None;
                }
                Token::Hex(bytes) if codes_wanted.is_some() => {
                    if let Some(code) = listed {
                        // No further than the range goes.
                        let within = codes.last().is_some_and(|last| code <= *last);
                        if let Some(u) = first_character(&bytes).filter(|_| within) {
                            ranges.push((code, code, u));
                            note(&mut longer, (code, code), &bytes);
                        }
                        listed = Some(code.saturating_add(1));
                    } else if codes_wanted.is_some_and(|n| codes.len() < n) {
                        codes.push(number(&bytes));
                    } else {
                        if let (Some(&lo), Some(&hi), Some(u)) =
                            (codes.first(), codes.last(), first_character(&bytes))
                        {
                            ranges.push((lo, hi, u));
                            note(&mut longer, (lo, hi), &bytes);
                        }
                        codes.clear();
                    }
                }
                Token::Hex(_) | Token::Int(_) | Token::Name(_) => {}
            }
        }
        Self { ranges: flatten(&ranges), longer }
    }

    /// The first character `code` stands for, if the font says.
    #[must_use]
    pub fn character(&self, code: u32) -> Option<u32> {
        let i = self.ranges.partition_point(|r| r.0 <= code);
        let &(lo, hi, first) = self.ranges.get(i.checked_sub(1)?)?;
        // Zero is how some writers say they do not know.
        (code <= hi).then(|| first.saturating_add(code.saturating_sub(lo))).filter(|&u| u != 0)
    }

    /// All the characters `code` stands for, if the font says.
    #[must_use]
    pub fn letters(&self, code: u32) -> Option<Vec<char>> {
        let whole = self.longer.get(&code).cloned();
        whole.or_else(|| Some(vec![char::from_u32(self.character(code)?)?]))
    }
}

/// CID ranges in definition order made disjoint and sorted by first code: where ranges
/// overlap, the later definition wins, as reading the `CMap` in order would have it. Each range
/// removes or trims the ones it covers and splits at most one, so this is O(n log n).
pub(crate) fn flatten(ranges: &[(u32, u32, u32)]) -> Vec<(u32, u32, u32)> {
    // First code → (last code, CID of the first code).
    let mut map: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    for &(lo, hi, cid) in ranges {
        if hi < lo {
            continue;
        }
        // The rest of a range cut at `at`: from `at` on, its CIDs continue where they were.
        let tail = |start: u32, end: u32, first: u32, at: u32| {
            (at, (end, first.saturating_add(at.saturating_sub(start))))
        };
        // One starting before `lo` and reaching it: keep its head, and its tail past `hi`.
        if let Some((&start, &(end, first))) = map.range(..lo).next_back()
            && end >= lo
        {
            map.insert(start, (lo.saturating_sub(1), first));
            if end > hi
                && let Some(after) = hi.checked_add(1)
            {
                let (k, v) = tail(start, end, first, after);
                map.insert(k, v);
            }
        }
        // Those starting within: removed, keeping a tail past `hi`.
        let inside: Vec<(u32, (u32, u32))> = map.range(lo..=hi).map(|(k, v)| (*k, *v)).collect();
        for (start, (end, first)) in inside {
            map.remove(&start);
            if end > hi
                && let Some(after) = hi.checked_add(1)
            {
                let (k, v) = tail(start, end, first, after);
                map.insert(k, v);
            }
        }
        map.insert(lo, (hi, cid));
    }
    map.into_iter().map(|(lo, (hi, cid))| (lo, hi, cid)).collect()
}
