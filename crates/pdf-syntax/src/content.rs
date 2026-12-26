//! Content streams (ISO 32000-2 §7.8.2): operands followed by an operator, and inline images
//! (§8.9.7), whose data runs from `ID` to `EI`.
//!
//! The same lexer as the file's, on the same kind of meter: every byte read, and every byte
//! searched for an inline image's end, is paid for. Damage is tolerated as other readers
//! tolerate it: a stray closer is skipped, and an operator with the wrong operands is the
//! interpreter's to ignore. Only a token that cannot be read (an unterminated string, an
//! array cut off by the end) or an empty meter stops the stream.

use crate::budget::Meter;
use crate::lexer::{Token, is_delimiter, is_white};
use crate::object::{Dict, Name, Object};
use crate::parser::Parser;
use crate::{Error, Limits};

/// Operands kept for one operator: more than any operator takes (a `scn` for a 32-colorant
/// `DeviceN` space takes 33). Beyond this the oldest are dropped, as other readers do.
const MAX_OPERANDS: usize = 64;

/// The work a content stream may do, shared by every stream of a page (a page's content can be
/// an array of streams, and form `XObject`s add more).
#[derive(Debug)]
pub struct ContentMeter(Meter);

impl ContentMeter {
    /// A meter allowing `work` units (about one byte read each).
    #[must_use]
    pub fn new(work: usize) -> Self {
        Self(Meter::new(work, 0))
    }

    /// Work still allowed.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.0.work_remaining()
    }
}

/// One operator with the operands before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation<'a> {
    pub operator: &'a [u8],
    pub operands: Vec<Object>,
    /// For an inline image (`BI`), its dictionary is the one operand and this is its data.
    pub inline_data: Option<&'a [u8]>,
}

/// The operations of one content stream, in order.
pub struct Content<'a> {
    parser: Parser<'a>,
    limits: Limits,
    meter: &'a Meter,
    done: bool,
}

impl std::fmt::Debug for Content<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Content")
            .field("position", &self.parser.lexer.pos())
            .finish_non_exhaustive()
    }
}

impl<'a> Content<'a> {
    #[must_use]
    pub fn new(data: &'a [u8], limits: Limits, meter: &'a ContentMeter) -> Self {
        Self {
            parser: Parser::new(data, 0, limits, &meter.0),
            limits,
            meter: &meter.0,
            done: false,
        }
    }

    /// How far into the stream the lexer has read.
    #[must_use]
    pub fn position(&self) -> usize {
        self.parser.lexer.pos()
    }

    fn operation(&mut self) -> Result<Option<Operation<'a>>, Error> {
        let mut operands: Vec<Object> = Vec::new();
        loop {
            let Some(token) = self.parser.lexer.next()? else { return Ok(None) };
            let operand = match token {
                Token::Keyword(b"true") => Object::Bool(true),
                Token::Keyword(b"false") => Object::Bool(false),
                Token::Keyword(b"null") => Object::Null,
                Token::Keyword(b"BI") => return self.inline_image().map(Some),
                Token::Keyword(operator) => {
                    return Ok(Some(Operation { operator, operands, inline_data: None }));
                }
                Token::Int(i) => Object::Int(i),
                Token::Real(r) => Object::Real(r),
                Token::Name(n) => Object::Name(Name(n)),
                Token::String(s) => Object::String(s),
                open @ (Token::ArrayOpen | Token::DictOpen) => self.parser.direct(open)?,
                // A stray closer is skipped.
                Token::ArrayClose | Token::DictClose => continue,
            };
            if operands.len() >= MAX_OPERANDS {
                operands.remove(0);
            }
            operands.push(operand);
        }
    }

    /// An inline image after `BI`: key-value pairs up to `ID`, then the data up to `EI`.
    fn inline_image(&mut self) -> Result<Operation<'a>, Error> {
        let mut entries = Vec::new();
        loop {
            let token = self.parser.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
            let key = match token {
                Token::Keyword(b"ID") => break,
                Token::Name(n) => Name(n),
                // Anything else where a key should be is skipped.
                Token::Int(_)
                | Token::Real(_)
                | Token::String(_)
                | Token::ArrayOpen
                | Token::ArrayClose
                | Token::DictOpen
                | Token::DictClose
                | Token::Keyword(_) => continue,
            };
            if entries.len() >= self.limits.max_container_len {
                return Err(Error::TooLarge);
            }
            let value = self.parser.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
            if value == Token::Keyword(b"ID") {
                entries.push((key, Object::Null));
                break;
            }
            entries.push((key, self.parser.direct(value)?));
        }
        let dict = Dict(entries);
        let data = self.parser.lexer.data();
        // One white-space byte separates `ID` from the data, or the two that end a line.
        let at = self.parser.lexer.pos();
        let ends_line = data.get(at..).is_some_and(|rest| rest.starts_with(b"\r\n"));
        let start = at.saturating_add(if ends_line { 2 } else { 1 }).min(data.len());
        let (end, ei) = self.inline_end(&dict, data, start)?;
        let image = data.get(start..end).unwrap_or_default();
        self.parser.lexer.set_pos(ei.saturating_add(2));
        Ok(Operation {
            operator: b"BI",
            operands: vec![Object::Dict(dict)],
            inline_data: Some(image),
        })
    }

    /// Where an inline image's data ends, and where its `EI` is: at its declared length (`/L`,
    /// PDF 2.0) if `EI` follows after white space; at the length its samples have, if `EI` follows that at all;
    /// otherwise before the white space ahead of the first `EI` that stands alone.
    fn inline_end(&self, dict: &Dict, data: &[u8], start: usize) -> Result<(usize, usize), Error> {
        let stands_alone = |at: usize| {
            data.get(at..).is_some_and(|r| r.starts_with(b"EI"))
                && data.get(at.saturating_add(2)).is_none_or(|&b| is_white(b) || is_delimiter(b))
        };
        let declared = dict.int(b"L").or_else(|| dict.int(b"Length"));
        let declared = declared.and_then(|l| usize::try_from(l).ok()).map(|len| (len, 1));
        // The least white space there has to be after each.
        for (len, least) in declared.into_iter().chain(samples_length(dict).map(|len| (len, 0))) {
            let Some(end) = start.checked_add(len) else { continue };
            let gap = data
                .get(end..)
                .unwrap_or_default()
                .iter()
                .take(8)
                .take_while(|&&b| is_white(b))
                .count();
            if gap >= least && stands_alone(end.saturating_add(gap)) && self.meter.work(len) {
                return Ok((end, end.saturating_add(gap)));
            }
        }
        let mut at = start;
        loop {
            let rest = data.get(at..).ok_or(Error::UnexpectedEnd)?;
            let Some(found) = crate::parser::mainsheet_find(rest, b"EI") else {
                // Unterminated: the data runs to the end, which is paid for.
                if !self.meter.work(rest.len()) {
                    return Err(Error::TooLarge);
                }
                return Ok((data.len(), data.len()));
            };
            let candidate = at.saturating_add(found);
            if !self.meter.work(found.saturating_add(2)) {
                return Err(Error::TooLarge);
            }
            let before = candidate.checked_sub(1).and_then(|i| data.get(i));
            if before.is_some_and(|&b| is_white(b)) && stands_alone(candidate) {
                return Ok((candidate.saturating_sub(1).max(start), candidate));
            }
            at = candidate.saturating_add(2);
        }
    }
}

/// How many bytes the samples of an inline image take that has no filter, where its dictionary alone says so.
fn samples_length(dict: &Dict) -> Option<usize> {
    let either = |short: &[u8], full: &[u8]| dict.get(short).or_else(|| dict.get(full));
    let number = |short, full| usize::try_from(either(short, full)?.as_int()?).ok();
    if either(b"F", b"Filter").is_some() {
        return None;
    }
    let bits = if matches!(either(b"IM", b"ImageMask"), Some(Object::Bool(true))) {
        1
    } else {
        let components = match either(b"CS", b"ColorSpace")?.as_name()? {
            b"G" | b"DeviceGray" => 1,
            b"RGB" | b"DeviceRGB" => 3,
            b"CMYK" | b"DeviceCMYK" => 4,
            _ => return None,
        };
        number(b"BPC", b"BitsPerComponent")?.checked_mul(components)?
    };
    // Each row fills whole bytes (§8.9.3).
    let row = number(b"W", b"Width")?.checked_mul(bits)?.div_ceil(8);
    row.checked_mul(number(b"H", b"Height")?)
}

impl<'a> Iterator for Content<'a> {
    type Item = Result<Operation<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.operation() {
            Ok(Some(op)) => Some(Ok(op)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}
