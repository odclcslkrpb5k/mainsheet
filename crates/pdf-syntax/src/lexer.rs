//! The PDF lexer (ISO 32000-2 §7.2, §7.3): whitespace, comments, numbers, names, strings,
//! delimiters and keywords. Tolerant where real files are sloppy; never reads past the input.

use crate::Error;
use crate::budget::Meter;

/// A lexical token. Keywords borrow the input.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token<'a> {
    Int(i64),
    Real(f64),
    Name(Vec<u8>),
    String(Vec<u8>),
    ArrayOpen,
    ArrayClose,
    DictOpen,
    DictClose,
    /// Any other run of regular characters (`obj`, `R`, `true`, an operator), or a stray `{`,
    /// `}`, `)` or `>`.
    Keyword(&'a [u8]),
}

pub(crate) fn is_white(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

pub(crate) fn is_delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_regular(b: u8) -> bool {
    !is_white(b) && !is_delimiter(b)
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => b.checked_sub(b'0'),
        b'a'..=b'f' => b.checked_sub(b'a').and_then(|v| v.checked_add(10)),
        b'A'..=b'F' => b.checked_sub(b'A').and_then(|v| v.checked_add(10)),
        _ => None,
    }
}

/// A cursor over the file that produces tokens. Every byte it reads is drawn from the
/// document's meter: a token the meter cannot pay for is [`Error::TooLarge`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lexer<'a> {
    data: &'a [u8],
    pos: usize,
    meter: &'a Meter,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(data: &'a [u8], pos: usize, meter: &'a Meter) -> Self {
        Self { data, pos: pos.min(data.len()), meter }
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn set_pos(&mut self, pos: usize) {
        self.pos = pos.min(self.data.len());
    }

    pub(crate) fn data(&self) -> &'a [u8] {
        self.data
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        Some(b)
    }

    /// Skips whitespace and comments, paying for what it skips.
    pub(crate) fn skip_space(&mut self) -> Result<(), Error> {
        let begin = self.pos;
        self.skip_space_unmetered();
        self.charge(begin)
    }

    fn charge(&self, begin: usize) -> Result<(), Error> {
        if self.meter.work(self.pos.saturating_sub(begin).saturating_add(1)) {
            Ok(())
        } else {
            Err(Error::TooLarge)
        }
    }

    fn skip_space_unmetered(&mut self) {
        while let Some(b) = self.peek() {
            if is_white(b) {
                self.pos = self.pos.saturating_add(1);
            } else if b == b'%' {
                while let Some(c) = self.peek() {
                    if c == b'\r' || c == b'\n' {
                        break;
                    }
                    self.pos = self.pos.saturating_add(1);
                }
            } else {
                break;
            }
        }
    }

    /// The next token, or `None` at the end of the input.
    pub(crate) fn next(&mut self) -> Result<Option<Token<'a>>, Error> {
        let begin = self.pos;
        let token = self.next_unmetered();
        self.charge(begin)?;
        token
    }

    fn next_unmetered(&mut self) -> Result<Option<Token<'a>>, Error> {
        self.skip_space_unmetered();
        let start = self.pos;
        let Some(b) = self.bump() else { return Ok(None) };
        let token = match b {
            b'[' => Token::ArrayOpen,
            b']' => Token::ArrayClose,
            b'<' => {
                if self.peek() == Some(b'<') {
                    self.pos = self.pos.saturating_add(1);
                    Token::DictOpen
                } else {
                    Token::String(self.hex_string())
                }
            }
            b'>' => {
                if self.peek() == Some(b'>') {
                    self.pos = self.pos.saturating_add(1);
                    Token::DictClose
                } else {
                    Token::Keyword(self.data.get(start..self.pos).unwrap_or_default())
                }
            }
            b'(' => Token::String(self.literal_string()?),
            b'/' => Token::Name(self.name()),
            b')' | b'{' | b'}' => {
                Token::Keyword(self.data.get(start..self.pos).unwrap_or_default())
            }
            _ => {
                while self.peek().is_some_and(is_regular) {
                    self.pos = self.pos.saturating_add(1);
                }
                let word = self.data.get(start..self.pos).unwrap_or_default();
                number(word).unwrap_or(Token::Keyword(word))
            }
        };
        Ok(Some(token))
    }

    /// A name after its slash: regular characters, `#xx` decoded (a `#` not followed by two hex
    /// digits is kept as is).
    fn name(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(b) = self.peek() {
            if !is_regular(b) {
                break;
            }
            self.pos = self.pos.saturating_add(1);
            if b == b'#' {
                let hi = self.data.get(self.pos).copied().and_then(hex_value);
                let lo = self.data.get(self.pos.saturating_add(1)).copied().and_then(hex_value);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push(hi.wrapping_shl(4) | lo);
                    self.pos = self.pos.saturating_add(2);
                    continue;
                }
            }
            out.push(b);
        }
        out
    }

    /// A hex string after its `<`: hex digits, whitespace ignored, up to `>`. An odd final digit
    /// is followed by 0; other bytes are skipped, as other readers do.
    fn hex_string(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        while let Some(b) = self.bump() {
            if b == b'>' {
                break;
            }
            let Some(v) = hex_value(b) else { continue };
            match high.take() {
                None => high = Some(v),
                Some(h) => out.push(h.wrapping_shl(4) | v),
            }
        }
        if let Some(h) = high {
            out.push(h.wrapping_shl(4));
        }
        out
    }

    /// A literal string after its `(`: balanced parentheses, escapes, line ends as `\n`.
    fn literal_string(&mut self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        let mut depth = 0usize;
        loop {
            let Some(b) = self.bump() else { return Err(Error::UnexpectedEnd) };
            match b {
                b'(' => {
                    depth = depth.saturating_add(1);
                    out.push(b);
                }
                b')' => {
                    if depth == 0 {
                        return Ok(out);
                    }
                    depth = depth.saturating_sub(1);
                    out.push(b);
                }
                b'\\' => self.escape(&mut out),
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.pos = self.pos.saturating_add(1);
                    }
                    out.push(b'\n');
                }
                _ => out.push(b),
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) {
        let Some(b) = self.bump() else { return };
        match b {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'0'..=b'7' => {
                let mut value = u32::from(b.saturating_sub(b'0'));
                for _ in 0..2 {
                    match self.peek() {
                        Some(d @ b'0'..=b'7') => {
                            value = value
                                .saturating_mul(8)
                                .saturating_add(u32::from(d.saturating_sub(b'0')));
                            self.pos = self.pos.saturating_add(1);
                        }
                        _ => break,
                    }
                }
                // High-order overflow is ignored (§7.3.4.2).
                out.push(value.to_le_bytes().first().copied().unwrap_or(0));
            }
            // A backslash at the end of a line continues the string on the next.
            b'\r' => {
                if self.peek() == Some(b'\n') {
                    self.pos = self.pos.saturating_add(1);
                }
            }
            b'\n' => {}
            // `\(`, `\)`, `\\`, and any other character stands for itself.
            other => out.push(other),
        }
    }
}

/// A number token, if `word` is one: `[+-]?(digits[.digits]|.digits)`. Integers that do not fit
/// in `i64` become reals.
fn number(word: &[u8]) -> Option<Token<'static>> {
    let unsigned = word.strip_prefix(b"+").or_else(|| word.strip_prefix(b"-")).unwrap_or(word);
    let digits = unsigned.iter().filter(|b| b.is_ascii_digit()).count();
    let dots = unsigned.iter().filter(|&&b| b == b'.').take(2).count();
    if word.is_empty() || dots > 1 || digits.saturating_add(dots) != unsigned.len() {
        return None;
    }
    // A sign or a point with no digit is broken, but it stands where a number should: zero, as
    // both reference readers have it (`. .59 .84 rg` sets a colour).
    if digits == 0 {
        return Some(Token::Real(0.0));
    }
    let text = std::str::from_utf8(word).ok()?;
    if dots == 0
        && let Ok(i) = text.parse::<i64>()
    {
        return Some(Token::Int(i));
    }
    text.parse::<f64>().ok().filter(|r| r.is_finite()).map(Token::Real)
}
