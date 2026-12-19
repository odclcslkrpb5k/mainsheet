//! Character maps for composite fonts (ISO 32000-2 §9.7.5): how a string's bytes split into
//! codes, and which CID each code selects. `Identity-H` and `Identity-V` are built in; an
//! embedded `CMap` stream is read with a small tokenizer that understands only the sections a
//! renderer needs (code space, CID ranges and single CIDs) and refuses more entries than
//! [`MAX_ENTRIES`]. Predefined CJK `CMaps` are not shipped: a font naming one is not drawn.

/// Entries (code-space ranges, CID ranges, single CIDs) one `CMap` may hold: far more than any
/// real `CMap` (Adobe's largest have a few tens of thousands), bounded against a hostile one.
const MAX_ENTRIES: usize = 100_000;

/// The longest code a `CMap` may define, in bytes (§9.7.6.2).
const MAX_CODE_LEN: usize = 4;

/// A code-space range: codes of `len` bytes whose every byte lies within its bounds.
#[derive(Debug, Clone)]
struct Space {
    len: usize,
    low: [u8; MAX_CODE_LEN],
    high: [u8; MAX_CODE_LEN],
}

/// A `CMap`, ready to decode strings.
#[derive(Debug, Clone, Default)]
pub(crate) struct CMap {
    spaces: Vec<Space>,
    /// CID ranges as (first code, last code, first CID), sorted by first code.
    ranges: Vec<(u32, u32, u32)>,
    identity: bool,
    pub(crate) vertical: bool,
}

/// A token of a `CMap` stream.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// A hex string's bytes.
    Hex(Vec<u8>),
    Int(i64),
    Name(Vec<u8>),
    Keyword(Vec<u8>),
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
fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |v, &b| v.wrapping_shl(8) | u32::from(b))
}

impl CMap {
    /// The two-byte identity `CMap` (`Identity-H`, or `Identity-V` when `vertical`).
    pub(crate) fn identity(vertical: bool) -> Self {
        Self {
            spaces: vec![Space { len: 2, low: [0, 0, 0, 0], high: [0xff, 0xff, 0, 0] }],
            ranges: Vec::new(),
            identity: true,
            vertical,
        }
    }

    /// A predefined `CMap` by name: the identities only (others are not shipped).
    pub(crate) fn named(name: &[u8]) -> Option<Self> {
        match name {
            b"Identity-H" => Some(Self::identity(false)),
            b"Identity-V" => Some(Self::identity(true)),
            _ => None,
        }
    }

    /// An embedded `CMap` stream's content; `None` if it uses a `CMap` that is not shipped, or
    /// defines no code space.
    pub(crate) fn parse(data: &[u8]) -> Option<Self> {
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
                        cmap.identity |= base.identity;
                    }
                    _ => {}
                },
                Token::Name(n) => last_name = Some(n),
                Token::Int(v) if last_name.as_deref() == Some(b"WMode") => {
                    cmap.vertical = v == 1;
                    last_name = None;
                }
                other @ (Token::Hex(_) | Token::Int(_)) => {
                    if section.is_some() {
                        args.push(other);
                    }
                }
            }
            match (section, args.as_slice()) {
                (Some(b"space"), [Token::Hex(lo), Token::Hex(hi)]) => {
                    if lo.len() == hi.len() && (1..=MAX_CODE_LEN).contains(&lo.len()) {
                        let mut s = Space {
                            len: lo.len(),
                            low: [0; MAX_CODE_LEN],
                            high: [0; MAX_CODE_LEN],
                        };
                        for (slot, b) in s.low.iter_mut().zip(lo) {
                            *slot = *b;
                        }
                        for (slot, b) in s.high.iter_mut().zip(hi) {
                            *slot = *b;
                        }
                        cmap.spaces.push(s);
                    }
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
            if cmap.spaces.len().saturating_add(cmap.ranges.len()) > MAX_ENTRIES {
                return None;
            }
        }
        if cmap.spaces.is_empty() {
            return None;
        }
        cmap.ranges.sort_by_key(|r| r.0);
        Some(cmap)
    }

    /// The next code at the start of `bytes`: its value and length. A code no range covers
    /// takes the shortest length any range has (§9.7.6.3), so decoding always moves on.
    pub(crate) fn next_code(&self, bytes: &[u8]) -> (u32, usize) {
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
    pub(crate) fn cid(&self, code: u32) -> u32 {
        if self.identity && self.ranges.is_empty() {
            return code;
        }
        // The last range starting at or before the code; ranges may overlap: later wins, as
        // in a CMap's own order, approximated by the nearest start.
        let i = self.ranges.partition_point(|r| r.0 <= code);
        let found = i.checked_sub(1).and_then(|i| self.ranges.get(i)).filter(|r| code <= r.1);
        match found {
            Some(&(lo, _, cid)) => cid.saturating_add(code.saturating_sub(lo)),
            None if self.identity => code,
            None => 0,
        }
    }
}
