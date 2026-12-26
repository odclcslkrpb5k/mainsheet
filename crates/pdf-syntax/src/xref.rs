//! Cross-reference data (ISO 32000-2 §7.5.4, §7.5.8): classic tables, cross-reference streams,
//! hybrid files, the `/Prev` chain, and repair by scanning when they fail.

use std::collections::{BTreeMap, BTreeSet};

use crate::budget::Meter;
use crate::lexer::{Lexer, Token};
use crate::object::{Dict, Object, Ref, Stream};
use crate::parser::{MeteredSearch, Parser, mainsheet_find, token_starts_at};
use crate::{Error, Limits};

/// Where an object lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// At this byte offset in the file, with this generation.
    InFile { offset: usize, generation: u16 },
    /// The `index`-th object of object stream `stream`.
    InStream { stream: u32, index: u32 },
    /// Freed: a newer section deleted the object, so older sections' definitions are not used
    /// (other readers do the same; reviving it would show content they do not).
    Free,
}

/// The merged cross-reference table and trailer.
#[derive(Debug, Clone, Default)]
pub(crate) struct Xref {
    pub(crate) entries: BTreeMap<u32, Entry>,
    pub(crate) trailer: Dict,
    /// In a rebuilt table, the pages that the scan met, in the order of the file.
    pub(crate) pages: Vec<Ref>,
}

impl Xref {
    /// Adds `entry` for `num` unless a newer section already gave one.
    fn insert_older(&mut self, num: u32, entry: Entry) {
        self.entries.entry(num).or_insert(entry);
    }

    /// Fills the document-level trailer keys a newer section lacks from an older one. Only these
    /// four: merging every key would cost the product of both trailers' sizes.
    fn merge_trailer(&mut self, older: &Dict) {
        for key in [&b"Root"[..], b"Info", b"Encrypt", b"ID"] {
            if self.trailer.get(key).is_none()
                && let Some(value) = older.get(key)
            {
                self.trailer.0.push((crate::object::Name(key.to_vec()), value.clone()));
            }
        }
    }
}

/// The offset `startxref` names, from the end of the file.
pub(crate) fn find_startxref(data: &[u8], meter: &Meter) -> Option<usize> {
    // The spec puts it in the last 1024 bytes; some files trail junk, so look further.
    let window = data.len().saturating_sub(65_536);
    let tail = data.get(window..)?;
    let at = tail.windows(9).rposition(|w| w == b"startxref")?;
    let mut lexer = Lexer::new(data, window.saturating_add(at).saturating_add(9), meter);
    match lexer.next() {
        Ok(Some(Token::Int(offset))) => usize::try_from(offset).ok(),
        _ => None,
    }
}

/// Loads the chain of sections from `start`, newest first.
pub(crate) fn load(
    data: &[u8],
    start: usize,
    limits: Limits,
    meter: &Meter,
) -> Result<Xref, Error> {
    let mut xref = Xref::default();
    let mut visited = BTreeSet::new();
    let mut next = Some(start);
    let mut first = true;
    while let Some(offset) = next {
        if !visited.insert(offset) {
            break; // a /Prev loop: what was read so far stands
        }
        if visited.len() > limits.max_xref_sections {
            return Err(Error::TooLarge);
        }
        let section = section(data, offset, limits, meter)?;
        if first {
            xref.trailer = section.trailer.clone();
            first = false;
        } else {
            xref.merge_trailer(&section.trailer);
        }
        // Each entry processed costs work, merged or not: 256 sections repeating the same
        // million entries are paid for in full.
        if !meter.work(section.entries.len().saturating_mul(8)) {
            return Err(Error::TooLarge);
        }
        for (num, entry) in section.entries {
            xref.insert_older(num, entry);
        }
        // The merged table is bounded too, not only each section.
        if xref.entries.len() > limits.max_objects {
            return Err(Error::TooLarge);
        }
        next = section.trailer.int(b"Prev").and_then(|p| usize::try_from(p).ok());
    }
    Ok(xref)
}

struct Section {
    entries: Vec<(u32, Entry)>,
    trailer: Dict,
}

/// One section at `offset`: a classic table (plus its `/XRefStm` in a hybrid file) or a
/// cross-reference stream.
fn section(data: &[u8], offset: usize, limits: Limits, meter: &Meter) -> Result<Section, Error> {
    let mut lexer = Lexer::new(data, offset, meter);
    lexer.skip_space()?;
    if data.get(lexer.pos()..).is_some_and(|r| r.starts_with(b"xref")) {
        let mut table = classic(data, lexer.pos().saturating_add(4), limits, meter)?;
        // Hybrid: the stream supplies the objects the table lists as free or omits (that is how
        // a hybrid file hides compressed objects from old readers); the table's own entries win.
        if let Some(stream_offset) =
            table.trailer.int(b"XRefStm").and_then(|o| usize::try_from(o).ok())
            && let Ok(hybrid) = stream_section(data, stream_offset, limits, meter)
        {
            let mut merged: BTreeMap<u32, Entry> = table.entries.iter().copied().collect();
            for (num, entry) in hybrid.entries {
                let slot = merged.entry(num).or_insert(entry);
                if *slot == Entry::Free {
                    *slot = entry;
                }
            }
            table.entries = merged.into_iter().collect();
        }
        Ok(table)
    } else {
        stream_section(data, offset, limits, meter)
    }
}

/// A classic table after the `xref` keyword: subsections of `start count`, then entries of
/// `offset generation n|f`, then `trailer` and its dictionary. Free entries are recorded, so a
/// deleted object stays deleted (object 0, the head of the free list, is not an object).
fn classic(data: &[u8], pos: usize, limits: Limits, meter: &Meter) -> Result<Section, Error> {
    let mut lexer = Lexer::new(data, pos, meter);
    let mut entries = Vec::new();
    loop {
        let token = lexer.next()?.ok_or(Error::UnexpectedEnd)?;
        if token == Token::Keyword(b"trailer") {
            break;
        }
        let Token::Int(i) = token else { return Err(Error::BadXref) };
        let first = u32::try_from(i).map_err(|_ignored| Error::BadXref)?;
        let Some(Token::Int(count)) = lexer.next()? else { return Err(Error::BadXref) };
        let count = u32::try_from(count).map_err(|_ignored| Error::BadXref)?;
        if usize::try_from(count).unwrap_or(usize::MAX) > limits.max_objects {
            return Err(Error::TooLarge);
        }
        for i in 0..count {
            let (
                Some(Token::Int(offset)),
                Some(Token::Int(generation)),
                Some(Token::Keyword(kind)),
            ) = (lexer.next()?, lexer.next()?, lexer.next()?)
            else {
                return Err(Error::BadXref);
            };
            let num = first.checked_add(i).ok_or(Error::BadXref)?;
            if kind == b"n" {
                let offset = usize::try_from(offset).map_err(|_ignored| Error::BadXref)?;
                let generation = u16::try_from(generation).unwrap_or(0);
                entries.push((num, Entry::InFile { offset, generation }));
            } else if num != 0 {
                entries.push((num, Entry::Free));
            }
        }
        if entries.len() > limits.max_objects {
            return Err(Error::TooLarge);
        }
    }
    let mut parser = Parser::new(data, lexer.pos(), limits, meter);
    let Object::Dict(trailer) = parser.object()? else { return Err(Error::BadXref) };
    Ok(Section { entries, trailer })
}

/// A cross-reference stream at `offset` (§7.5.8): `/W` field widths, `/Index` ranges, binary
/// entries of type 0 (free), 1 (in file) and 2 (in an object stream).
fn stream_section(
    data: &[u8],
    offset: usize,
    limits: Limits,
    meter: &Meter,
) -> Result<Section, Error> {
    let mut parser = Parser::new(data, offset, limits, meter);
    let (_, object) = parser.indirect(&MeteredSearch(meter))?;
    let Object::Stream(stream) = object else { return Err(Error::BadXref) };
    if stream.dict.name(b"Type") != Some(b"XRef") {
        return Err(Error::BadXref);
    }
    let decoded = crate::document::decode_stream(data, &stream, |_| true, limits, meter);
    let entries = stream_entries(&stream, &decoded.data, limits)?;
    Ok(Section { entries, trailer: stream.dict })
}

fn stream_entries(
    stream: &Stream,
    data: &[u8],
    limits: Limits,
) -> Result<Vec<(u32, Entry)>, Error> {
    let widths: Vec<usize> = stream
        .dict
        .get(b"W")
        .and_then(Object::as_array)
        .ok_or(Error::BadXref)?
        .iter()
        .map(|w| w.as_int().and_then(|w| usize::try_from(w).ok()).filter(|&w| w <= 8))
        .collect::<Option<_>>()
        .ok_or(Error::BadXref)?;
    let [w0, w1, w2] = <[usize; 3]>::try_from(widths).map_err(|_ignored| Error::BadXref)?;
    let row = w0.saturating_add(w1).saturating_add(w2);
    if row == 0 {
        return Err(Error::BadXref);
    }
    let size = stream.dict.int(b"Size").and_then(|s| u32::try_from(s).ok()).unwrap_or(0);
    let ranges: Vec<(u32, u32)> = match stream.dict.get(b"Index").and_then(Object::as_array) {
        Some(index) => index
            .chunks(2)
            .filter_map(|pair| {
                let start = pair.first()?.as_int().and_then(|v| u32::try_from(v).ok())?;
                let count = pair.get(1)?.as_int().and_then(|v| u32::try_from(v).ok())?;
                Some((start, count))
            })
            .collect(),
        None => vec![(0, size)],
    };
    let mut rows = data.chunks_exact(row);
    let mut entries = Vec::new();
    for (start, count) in ranges {
        for i in 0..count {
            if entries.len() >= limits.max_objects {
                return Err(Error::TooLarge);
            }
            let Some(fields) = rows.next() else { return Ok(entries) };
            let (f0, rest) = fields.split_at_checked(w0).ok_or(Error::BadXref)?;
            let (f1, f2) = rest.split_at_checked(w1).ok_or(Error::BadXref)?;
            // A zero-width type field means type 1.
            let kind = if w0 == 0 { 1 } else { be(f0) };
            let num = start.checked_add(i).ok_or(Error::BadXref)?;
            match kind {
                1 => {
                    let offset = usize::try_from(be(f1)).map_err(|_ignored| Error::BadXref)?;
                    let generation = u16::try_from(be(f2)).unwrap_or(0);
                    entries.push((num, Entry::InFile { offset, generation }));
                }
                2 => {
                    let stream = u32::try_from(be(f1)).map_err(|_ignored| Error::BadXref)?;
                    let index = u32::try_from(be(f2)).map_err(|_ignored| Error::BadXref)?;
                    entries.push((num, Entry::InStream { stream, index }));
                }
                0 if num != 0 => entries.push((num, Entry::Free)),
                // Other types are reserved and read as null objects.
                _ => {}
            }
        }
    }
    Ok(entries)
}

/// A big-endian unsigned integer of up to 8 bytes.
fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, &b| acc.wrapping_shl(8) | u64::from(b))
}

/// Rebuilds the table by scanning the whole file for `n g obj`, as every reader does for damaged
/// files. A later definition of an object wins, as in an incremental update. The trailer is the
/// last `trailer` dictionary with a `/Root`, else that of the last cross-reference stream with one,
/// else a synthesized one pointing at the last catalog found. The object streams found are returned by number, with the last definition of each in the
/// table: what is inside them is for the document to add, which can decrypt them first.
///
/// Linear in the file, whatever it holds: each candidate header is parsed only up to the next
/// candidate or `endobj`, whichever comes first, so an object that never ends (an open string, a
/// stream with no `endstream`) cannot make every later candidate rescan the rest of the file. A
/// parse that fails in its window is retried up to the next `endobj`, from a retry allowance of a
/// few times the file's size.
pub(crate) fn repair(data: &[u8], limits: Limits, meter: &Meter) -> (Xref, BTreeSet<u32>) {
    // The scans for candidates and `endobj`s each read the file once.
    meter.work(data.len().saturating_mul(3));
    let candidates = header_candidates(data);
    let ends = positions(data, b"endobj");
    let mut retry_allowance = data.len().saturating_mul(4);
    let mut xref = Xref::default();
    let mut found: BTreeMap<u32, Entry> = BTreeMap::new();
    let mut catalogs: Vec<Ref> = Vec::new();
    let mut object_streams = BTreeSet::new();
    let mut stream_trailer = None;
    let mut covered = 0usize;
    for (i, &start) in candidates.iter().enumerate() {
        if start < covered {
            continue; // inside the body of an object already read
        }
        if found.len() >= limits.max_objects {
            break;
        }
        let next_end = first_after(&ends, start).map(|e| e.saturating_add(6));
        let next_candidate = candidates.get(i.saturating_add(1)).copied();
        let window = match (next_candidate, next_end) {
            (Some(c), Some(e)) => c.min(e),
            (Some(c), None) => c,
            (None, Some(e)) => e,
            (None, None) => data.len(),
        };
        let mut parsed = parse_within(data, start, window, limits, meter);
        // Retry to each later `endobj` in turn (a stream's data may hold text that looks like a
        // header, or its own `endobj`), a few times at most, within the retry allowance.
        let mut tried = window;
        let first_end = ends.partition_point(|&p| p.saturating_add(6) <= window);
        for &e in ends.iter().skip(first_end).take(4) {
            if parsed.is_some() {
                break;
            }
            let e = e.saturating_add(6);
            let cost = e.saturating_sub(start);
            if e <= tried || cost > retry_allowance {
                break;
            }
            retry_allowance = retry_allowance.saturating_sub(cost);
            tried = e;
            parsed = parse_within(data, start, e, limits, meter);
        }
        let Some((reference, object, end)) = parsed else { continue };
        found.insert(
            reference.num,
            Entry::InFile { offset: start, generation: reference.generation },
        );
        if let Some(dict) = object.as_dict() {
            match dict.name(b"Type") {
                Some(b"Catalog") => catalogs.push(reference),
                Some(b"Page") => xref.pages.push(reference),
                Some(b"ObjStm") => {
                    object_streams.insert(reference.num);
                }
                Some(b"XRef") if dict.get(b"Root").is_some() => {
                    stream_trailer = Some(dict.clone());
                }
                _ => {}
            }
        }
        covered = end;
    }
    xref.entries = found;
    xref.trailer = last_trailer(data, limits, meter).or(stream_trailer).unwrap_or_default();
    // The trailer may name no root, or an object of the file that is no catalog.
    let named = match xref.trailer.get(b"Root") {
        Some(Object::Ref(root)) => catalogs.contains(root) || !xref.entries.contains_key(&root.num),
        Some(_) => true,
        None => false,
    };
    if let Some(&root) = catalogs.last().filter(|_| !named) {
        xref.trailer.0.push((crate::object::Name(b"Root".to_vec()), Object::Ref(root)));
    }
    (xref, object_streams)
}

/// Parses the indirect object at `start` using only `data[..end]`; its reference, the object,
/// and where it ended.
fn parse_within(
    data: &[u8],
    start: usize,
    end: usize,
    limits: Limits,
    meter: &Meter,
) -> Option<(Ref, Object, usize)> {
    let window = data.get(..end)?;
    let mut parser = Parser::new(window, start, limits, meter);
    let (reference, object) = parser.indirect(&MeteredSearch(meter)).ok()?;
    Some((reference, object, parser.lexer.pos()))
}

/// The start of every `n g obj` header in the file, in order: one pass, and one walk back per
/// `obj`, which never crosses the previous `obj`.
fn header_candidates(data: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    for obj_at in positions(data, b"obj") {
        // `obj` standing alone: not the end of `endobj`, not the start of another word.
        let ends = data
            .get(obj_at.saturating_add(3))
            .is_none_or(|&b| crate::lexer::is_white(b) || crate::lexer::is_delimiter(b));
        if token_starts_at(data, obj_at)
            && ends
            && let Some(start) = header_start(data, obj_at)
        {
            out.push(start);
        }
    }
    out
}

/// Every position of `needle` in `data`, in order (non-overlapping for these needles).
fn positions(data: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(at) = data.get(pos..).and_then(|rest| mainsheet_find(rest, needle)) {
        let found = pos.saturating_add(at);
        out.push(found);
        pos = found.saturating_add(needle.len());
    }
    out
}

/// The first position in the sorted `positions` at or after `at`.
fn first_after(positions: &[usize], at: usize) -> Option<usize> {
    positions.get(positions.partition_point(|&p| p < at)).copied()
}

/// The start of the `n g ` header before the `obj` at `obj_at`, if there is one.
fn header_start(data: &[u8], obj_at: usize) -> Option<usize> {
    // Walk back over: spaces, digits (generation), spaces, digits (number).
    let mut i = obj_at;
    let back = |i: &mut usize, pred: fn(u8) -> bool| -> usize {
        let mut n = 0usize;
        while *i > 0 && data.get(i.saturating_sub(1)).copied().is_some_and(pred) {
            *i = i.saturating_sub(1);
            n = n.saturating_add(1);
        }
        n
    };
    let white = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0);
    if back(&mut i, white) == 0 || back(&mut i, |b| b.is_ascii_digit()) == 0 {
        return None;
    }
    if back(&mut i, white) == 0 || back(&mut i, |b| b.is_ascii_digit()) == 0 {
        return None;
    }
    token_starts_at(data, i).then_some(i)
}

/// The last `trailer` dictionary that names a `/Root`. Each is parsed only up to the next
/// `trailer`, so an unterminated one cannot make every later one rescan the file.
fn last_trailer(data: &[u8], limits: Limits, meter: &Meter) -> Option<Dict> {
    let starts = positions(data, b"trailer");
    let mut best = None;
    for (i, &at) in starts.iter().enumerate() {
        let end = starts.get(i.saturating_add(1)).copied().unwrap_or(data.len());
        let Some(window) = data.get(..end) else { continue };
        let mut parser = Parser::new(window, at.saturating_add(7), limits, meter);
        if let Ok(Object::Dict(d)) = parser.object()
            && d.get(b"Root").is_some()
        {
            best = Some(d);
        }
    }
    best
}
