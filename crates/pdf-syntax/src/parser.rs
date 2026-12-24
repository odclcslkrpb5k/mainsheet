//! Objects from tokens (ISO 32000-2 §7.3, §7.3.10): direct objects, indirect objects, streams.

use crate::budget::Meter;
use crate::lexer::{Lexer, Token, is_white};
use crate::object::{Dict, Name, Object, Ref, Stream};
use crate::{Error, Limits};

/// What a stream needs from its surroundings while it is parsed: an indirect `/Length`, and,
/// when the length is wrong, where the next `endstream` is.
pub(crate) trait LengthResolver {
    fn length(&self, reference: Ref) -> Option<i64>;

    /// The offset of the first `endstream` at or after `from` in `data`. The default searches;
    /// a document answers from an index built once, so a wrong length never costs a rescan.
    fn endstream_after(&self, data: &[u8], from: usize) -> Option<usize> {
        mainsheet_find(data.get(from..)?, b"endstream").and_then(|i| from.checked_add(i))
    }
}

/// A resolver for contexts where `/Length` must be direct (object streams hold no streams).
pub(crate) struct NoResolver;

impl LengthResolver for NoResolver {
    fn length(&self, _reference: Ref) -> Option<i64> {
        None
    }
}

/// Direct lengths only, and an `endstream` search that pays for every byte it scans: for the
/// paths that have no document index yet (cross-reference streams while the table loads, and
/// repair).
pub(crate) struct MeteredSearch<'m>(pub(crate) &'m Meter);

impl LengthResolver for MeteredSearch<'_> {
    fn length(&self, _reference: Ref) -> Option<i64> {
        None
    }

    fn endstream_after(&self, data: &[u8], from: usize) -> Option<usize> {
        let rest = data.get(from..)?;
        let found = mainsheet_find(rest, b"endstream");
        let scanned = found.map_or(rest.len(), |i| i.saturating_add(9));
        if !self.0.work(scanned) {
            return None;
        }
        found.and_then(|i| from.checked_add(i))
    }
}

pub(crate) struct Parser<'a> {
    pub(crate) lexer: Lexer<'a>,
    limits: Limits,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(data: &'a [u8], pos: usize, limits: Limits, meter: &'a Meter) -> Self {
        Self { lexer: Lexer::new(data, pos, meter), limits }
    }

    /// One direct object (a reference is `n g R`, not followed).
    pub(crate) fn object(&mut self) -> Result<Object, Error> {
        let token = self.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
        self.token_object(token, 0)
    }

    /// The object that starts with `token`, already read.
    pub(crate) fn direct(&mut self, token: Token<'a>) -> Result<Object, Error> {
        self.token_object(token, 0)
    }

    fn token_object(&mut self, token: Token<'a>, depth: usize) -> Result<Object, Error> {
        if depth > self.limits.max_depth {
            return Err(Error::TooDeep);
        }
        Ok(match token {
            Token::Int(i) => self.int_or_ref(i),
            Token::Real(r) => Object::Real(r),
            Token::Name(n) => Object::Name(Name(n)),
            Token::String(s) => Object::String(s),
            Token::ArrayOpen => Object::Array(self.array(depth)?),
            Token::DictOpen => Object::Dict(self.dict(depth)?),
            Token::Keyword(b"true") => Object::Bool(true),
            Token::Keyword(b"false") => Object::Bool(false),
            Token::Keyword(b"null") => Object::Null,
            Token::Keyword(k) if is_structural(k) => return Err(Error::Unexpected),
            // Stray closers and unknown words where an object should be: null, as other readers.
            Token::ArrayClose | Token::DictClose | Token::Keyword(_) => Object::Null,
        })
    }

    /// `i`, or the reference `i g R` if the next two tokens are an integer and `R`.
    fn int_or_ref(&mut self, i: i64) -> Object {
        let save = self.lexer;
        if let (Ok(num), Ok(Some(Token::Int(g))), Ok(Some(Token::Keyword(b"R")))) =
            (u32::try_from(i), self.lexer.next(), self.lexer.next())
            && let Ok(generation) = u16::try_from(g)
        {
            return Object::Ref(Ref { num, generation });
        }
        self.lexer = save;
        Object::Int(i)
    }

    fn array(&mut self, depth: usize) -> Result<Vec<Object>, Error> {
        let mut items = Vec::new();
        loop {
            let token = self.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
            if token == Token::ArrayClose {
                return Ok(items);
            }
            if items.len() >= self.limits.max_container_len {
                return Err(Error::TooLarge);
            }
            items.push(self.token_object(token, depth.saturating_add(1))?);
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Dict, Error> {
        let mut entries = Vec::new();
        loop {
            let token = self.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
            let key = match token {
                Token::DictClose => return Ok(Dict(entries)),
                Token::Name(n) => Name(n),
                Token::Keyword(k) if is_structural(k) => return Err(Error::Unexpected),
                // A key that is not a name is skipped, as other readers do.
                Token::Int(_)
                | Token::Real(_)
                | Token::String(_)
                | Token::ArrayOpen
                | Token::ArrayClose
                | Token::DictOpen
                | Token::Keyword(_) => continue,
            };
            if entries.len() >= self.limits.max_container_len {
                return Err(Error::TooLarge);
            }
            let value_token = self.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
            // `<< /A >>`: a key with no value before the end is null.
            if value_token == Token::DictClose {
                entries.push((key, Object::Null));
                return Ok(Dict(entries));
            }
            entries.push((key, self.token_object(value_token, depth.saturating_add(1))?));
        }
    }

    /// The header `n g obj` at the current position and the one token after it, if that token is
    /// an integer: how an indirect `/Length` is read, without parsing anything larger.
    pub(crate) fn indirect_int(&mut self) -> Result<(Ref, Option<i64>), Error> {
        let (Some(Token::Int(n)), Some(Token::Int(g)), Some(Token::Keyword(b"obj"))) =
            (self.lexer.next()?, self.lexer.next()?, self.lexer.next()?)
        else {
            return Err(Error::NotAnObject);
        };
        let num = u32::try_from(n).map_err(|_ignored| Error::NotAnObject)?;
        let generation = u16::try_from(g).map_err(|_ignored| Error::NotAnObject)?;
        let value = match self.lexer.next()? {
            Some(Token::Int(i)) => Some(i),
            _ => None,
        };
        Ok((Ref { num, generation }, value))
    }

    /// An indirect object `n g obj ... endobj` at the current position, with its stream data
    /// if it has one.
    pub(crate) fn indirect(
        &mut self,
        lengths: &dyn LengthResolver,
    ) -> Result<(Ref, Object), Error> {
        let (Some(Token::Int(n)), Some(Token::Int(g)), Some(Token::Keyword(b"obj"))) =
            (self.lexer.next()?, self.lexer.next()?, self.lexer.next()?)
        else {
            return Err(Error::NotAnObject);
        };
        let num = u32::try_from(n).map_err(|_ignored| Error::NotAnObject)?;
        let generation = u16::try_from(g).map_err(|_ignored| Error::NotAnObject)?;
        let reference = Ref { num, generation };
        let token = self.lexer.next()?.ok_or(Error::UnexpectedEnd)?;
        // `n g obj endobj`: an empty object is null.
        if token == Token::Keyword(b"endobj") {
            return Ok((reference, Object::Null));
        }
        let object = self.token_object(token, 0)?;
        let after = self.lexer;
        match (object, self.lexer.next()) {
            (Object::Dict(dict), Ok(Some(Token::Keyword(b"stream")))) => {
                let stream = self.stream(dict, lengths)?;
                Ok((reference, Object::Stream(stream)))
            }
            (object, _) => {
                // `endobj` is expected here; a missing one is tolerated.
                self.lexer = after;
                Ok((reference, object))
            }
        }
    }

    /// Stream data after the `stream` keyword: one end-of-line, then `/Length` bytes, then
    /// `endstream`. A wrong or missing length is recovered by finding `endstream`.
    fn stream(&mut self, dict: Dict, lengths: &dyn LengthResolver) -> Result<Stream, Error> {
        let data = self.lexer.data();
        let mut start = self.lexer.pos();
        // Some writers put spaces before the end-of-line.
        while data.get(start) == Some(&b' ') {
            start = start.saturating_add(1);
        }
        match (data.get(start), data.get(start.saturating_add(1))) {
            (Some(b'\r'), Some(b'\n')) => start = start.saturating_add(2),
            (Some(b'\r' | b'\n'), _) => start = start.saturating_add(1),
            _ => {}
        }
        let declared = match dict.get(b"Length") {
            Some(Object::Ref(r)) => lengths.length(*r),
            Some(other) => other.as_int(),
            None => None,
        };
        // The declared length fits if `endstream` follows after at most a short end-of-line:
        // whitespace only, a few bytes, so checking costs the same whatever the length points at
        // (skipping comments here once let a megabyte-long comment be rescanned on every read).
        let fits = |len: usize| -> bool {
            let Some(end) = start.checked_add(len) else { return false };
            let gap = data
                .get(end..)
                .unwrap_or_default()
                .iter()
                .take(16)
                .take_while(|&&b| is_white(b))
                .count();
            data.get(end.saturating_add(gap)..).is_some_and(|rest| rest.starts_with(b"endstream"))
        };
        let len = match declared.and_then(|l| usize::try_from(l).ok()) {
            Some(len) if fits(len) => len,
            _ => {
                let rest = data.get(start..).unwrap_or_default();
                let found = lengths
                    .endstream_after(data, start)
                    .and_then(|at| at.checked_sub(start))
                    .ok_or(Error::UnexpectedEnd)?;
                // The end-of-line before `endstream` is not data.
                let mut len = found;
                if len > 0 && rest.get(len.saturating_sub(1)) == Some(&b'\n') {
                    len = len.saturating_sub(1);
                }
                if len > 0 && rest.get(len.saturating_sub(1)) == Some(&b'\r') {
                    len = len.saturating_sub(1);
                }
                len
            }
        };
        let end = start.saturating_add(len);
        self.lexer.set_pos(end);
        self.lexer.skip_space()?;
        if data.get(self.lexer.pos()..).is_some_and(|r| r.starts_with(b"endstream")) {
            self.lexer.set_pos(self.lexer.pos().saturating_add(9));
        }
        Ok(Stream { dict, start, len, id: None })
    }
}

/// Keywords that end or begin objects: met where an object should be, the file is cut or
/// damaged at this point.
fn is_structural(k: &[u8]) -> bool {
    matches!(k, b"obj" | b"endobj" | b"stream" | b"endstream" | b"xref" | b"trailer" | b"startxref")
}

/// The first occurrence of `needle` in `haystack`.
pub(crate) fn mainsheet_find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Whether the byte before `pos` (if any) ends a token, so a keyword found at `pos` stands alone.
pub(crate) fn token_starts_at(data: &[u8], pos: usize) -> bool {
    pos == 0
        || data
            .get(pos.saturating_sub(1))
            .is_some_and(|&b| is_white(b) || crate::lexer::is_delimiter(b))
}
