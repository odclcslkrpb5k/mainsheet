//! An opened document: the cross-reference table, object lookup with object streams, stream
//! decoding, and repair when the table fails.
//!
//! Every path draws on the document's [`Meter`]: the lexer pays for each byte it reads, filters
//! for each byte in and out, the table for each entry, the page tree for each node. Total work is
//! therefore linear in the file's size whatever the document asks for, and decoded data (with
//! the object-stream cache) is capped by [`Limits::max_total_decoded`]. Beyond that:
//! - an indirect `/Length` is read as one integer token, never a whole object, and never needs
//!   another length, so lengths cannot chain into deep recursion;
//! - a wrong `/Length` finds its `endstream` in an index built once;
//! - each object in an object stream is parsed only within its own slot;
//! - the table is rebuilt by scanning at most once.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use mainsheet_filters::{Decoded, Fax, Filter, Params, Predictor};

use crate::budget::Meter;
use crate::lexer::Token;
use crate::object::{Dict, Name, Object, Ref, Stream};
use crate::parser::{LengthResolver, NoResolver, Parser, mainsheet_find};
use crate::security::{BYTE_WORK, KEY_WORK, Security};
use crate::xref::{self, Entry, Xref};
use crate::{Error, Limits};

/// A decoded object stream: where each object's slot lies in the data, by object number.
struct ObjectStream {
    /// Object number to the start and end of its slot in `data`.
    slots: BTreeMap<u32, (usize, usize)>,
    data: Vec<u8>,
}

/// A loaded object stream, or the failure to load it (so it is not retried).
struct ObjectStreamCache(Option<ObjectStream>);

impl std::fmt::Debug for ObjectStreamCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ObjectStreamCache")
    }
}

/// The work a document of `data` may do: linear in its size.
fn work_allowance(data: &[u8], limits: Limits) -> usize {
    limits.work_floor.saturating_add(limits.work_per_byte.saturating_mul(data.len()))
}

/// An opened PDF. Borrows the file's bytes; objects are parsed when asked for.
#[derive(Debug)]
pub struct Document<'a> {
    data: &'a [u8],
    xref: RefCell<Xref>,
    limits: Limits,
    repaired: Cell<bool>,
    /// Bumped when the table is rebuilt: work begun under an older table is not cached, and a
    /// page walk that saw a rebuild walks again.
    epoch: Cell<u32>,
    object_streams: RefCell<BTreeMap<u32, Rc<ObjectStreamCache>>>,
    in_progress: RefCell<BTreeSet<u32>>,
    meter: Meter,
    /// Every `endstream` in the file, built the first time a stream's length is wrong.
    endstreams: OnceCell<Vec<usize>>,
    /// What an encrypted document is read with.
    security: RefCell<Option<Rc<Security>>>,
    password: Vec<u8>,
}

impl<'a> Document<'a> {
    /// Opens a document: finds `startxref`, loads the chain of cross-reference sections, and
    /// checks that the catalog resolves. If any of that fails, the table is rebuilt by scanning
    /// the file instead ([`Document::was_repaired`]).
    ///
    /// # Errors
    /// [`Error::NoCatalog`] if even the scan finds no document catalog; [`Error::Locked`] or
    /// [`Error::UnknownEncryption`] for one that is encrypted and cannot be read without a password,
    /// or at all.
    pub fn open(data: &'a [u8], limits: Limits) -> Result<Self, Error> {
        Self::open_with(data, limits, b"")
    }

    /// Opens a document as [`Document::open`] does, with a password: its user's or its owner's.
    ///
    /// # Errors
    /// As [`Document::open`].
    pub fn open_with(data: &'a [u8], limits: Limits, password: &[u8]) -> Result<Self, Error> {
        let document = Self {
            data,
            xref: RefCell::new(Xref::default()),
            limits,
            repaired: Cell::new(false),
            epoch: Cell::new(0),
            object_streams: RefCell::new(BTreeMap::new()),
            in_progress: RefCell::new(BTreeSet::new()),
            meter: Meter::new(work_allowance(data, limits), limits.max_total_decoded),
            endstreams: OnceCell::new(),
            security: RefCell::new(None),
            password: password.to_vec(),
        };
        let loaded = xref::find_startxref(data, &document.meter)
            .ok_or(Error::BadXref)
            .and_then(|start| xref::load(data, start, limits, &document.meter));
        if let Ok(table) = loaded {
            *document.xref.borrow_mut() = table;
            document.unlock()?;
            if document.catalog().is_ok() {
                return Ok(document);
            }
        }
        if !document.repaired.get() {
            document.rebuild()?;
        }
        document.catalog().map(|_| document)
    }

    /// Reads the encryption dictionary, if the trailer has one, and tries the password.
    fn unlock(&self) -> Result<(), Error> {
        self.security.replace(None);
        let security = Security::read(self, &self.password)?;
        // Object streams read before now were read as they lie.
        self.object_streams.borrow_mut().clear();
        self.security.replace(security.map(Rc::new));
        Ok(())
    }

    fn security(&self) -> Option<Rc<Security>> {
        self.security.borrow().clone()
    }

    /// The bytes of `stream`, of `data`, decrypted if it is a stream of an encrypted document, and
    /// decoded through its filters.
    fn decode(&self, data: &[u8], stream: &Stream) -> Decoded {
        let security = stream.id.and_then(|id| Some((self.security()?, id)));
        let open = |bytes: &mut Vec<u8>| {
            let Some((security, id)) = &security else { return true };
            let work = bytes.len().saturating_mul(BYTE_WORK).saturating_add(KEY_WORK);
            if security.open_stream(&stream.dict, *id, bytes) {
                self.meter.count_filtered(u64::try_from(work).unwrap_or(u64::MAX));
                return self.meter.work(work);
            }
            true
        };
        decode_stream(data, stream, open, self.limits, &self.meter)
    }

    /// Replaces the table with one rebuilt by scanning the file, what lies in object streams
    /// included. Done at most once.
    fn rebuild(&self) -> Result<(), Error> {
        let (table, streams) = xref::repair(self.data, self.limits, &self.meter);
        *self.xref.borrow_mut() = table;
        self.repaired.set(true);
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.object_streams.borrow_mut().clear();
        // The object streams of an encrypted file open only with its key.
        self.unlock()?;
        for stream in streams {
            let cache = self.object_stream(stream);
            let Some(os) = cache.0.as_ref() else { continue };
            let mut by_place: Vec<(usize, u32)> =
                os.slots.iter().map(|(&num, &(start, _))| (start, num)).collect();
            by_place.sort_unstable();
            let mut xref = self.xref.borrow_mut();
            for (index, (_, num)) in by_place.into_iter().enumerate() {
                if xref.entries.len() >= self.limits.max_objects {
                    break;
                }
                let index = u32::try_from(index).unwrap_or(u32::MAX);
                xref.entries.entry(num).or_insert(Entry::InStream { stream, index });
            }
        }
        Ok(())
    }

    /// Starts a new render: the meter's allowances are set back to what opening the document
    /// had, and cached object streams are dropped, so each render may do as much work as the
    /// file's size allows and holds no memory from the one before. (Opening and the page walk
    /// draw on the first render's allowance; a render that finds it empty stops early.)
    pub fn begin_render(&self) {
        // Never busy here (renders do not nest), and not worth a panic if it were: the cache
        // would only be kept one render longer.
        if let Ok(mut cache) = self.object_streams.try_borrow_mut() {
            cache.clear();
        }
        self.meter.renew(work_allowance(self.data, self.limits), self.limits.max_total_decoded);
    }

    /// The work filters and ciphers have metered in reading this document so far, in units of about
    /// a nanosecond (deflate's blocks, fax data's rows and bits, keys and encrypted bytes). It is drawn from the document's
    /// allowance; a caller with a budget of its own charges the difference across what it did.
    #[must_use]
    pub fn filter_work(&self) -> u64 {
        self.meter.filtered()
    }

    /// The limits this document was opened with.
    #[must_use]
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Whether the cross-reference table was rebuilt by scanning.
    #[must_use]
    pub fn was_repaired(&self) -> bool {
        self.repaired.get()
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.epoch.get()
    }

    pub(crate) fn meter(&self) -> &Meter {
        &self.meter
    }

    /// The trailer dictionary.
    #[must_use]
    pub fn trailer(&self) -> Dict {
        self.xref.borrow().trailer.clone()
    }

    /// Whether the document is encrypted. (One that opened is read all the same.)
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.security().is_some()
    }

    /// The number of objects the cross-reference table knows (freed ones excluded).
    #[must_use]
    pub fn object_count(&self) -> usize {
        self.xref.borrow().entries.values().filter(|e| **e != Entry::Free).count()
    }

    /// Every object the table knows (freed ones excluded), with the generation the table gives,
    /// ascending by number.
    #[must_use]
    pub fn object_refs(&self) -> Vec<Ref> {
        self.xref
            .borrow()
            .entries
            .iter()
            .filter_map(|(&num, entry)| match *entry {
                Entry::InFile { generation, .. } => Some(Ref { num, generation }),
                Entry::InStream { .. } => Some(Ref { num, generation: 0 }),
                Entry::Free => None,
            })
            .collect()
    }

    /// The numbers of [`Document::object_refs`].
    #[must_use]
    pub fn object_numbers(&self) -> Vec<u32> {
        self.object_refs().into_iter().map(|r| r.num).collect()
    }

    /// Rebuilds the table, if it is still the file's own; whether it was.
    pub(crate) fn search_again(&self) -> bool {
        !self.repaired.get() && self.rebuild().is_ok()
    }

    /// The pages that rebuilding the table met, in the order of the file.
    pub(crate) fn scanned_pages(&self) -> Vec<Ref> {
        self.xref.borrow().pages.clone()
    }

    /// The document catalog.
    ///
    /// # Errors
    /// [`Error::NoCatalog`] if `/Root` is missing or not a dictionary.
    pub fn catalog(&self) -> Result<Dict, Error> {
        let root = self.xref.borrow().trailer.get(b"Root").cloned().ok_or(Error::NoCatalog)?;
        if let Object::Dict(d) = self.resolve(&root)? { Ok(d) } else { Err(Error::NoCatalog) }
    }

    /// Follows references until a direct object: a missing object is null (§7.3.10).
    ///
    /// # Errors
    /// The error from reading an object, or [`Error::TooDeep`] for a chain of references.
    pub fn resolve(&self, object: &Object) -> Result<Object, Error> {
        let mut current = object.clone();
        for _ in 0..self.limits.max_depth {
            let Object::Ref(r) = current else { return Ok(current) };
            current = self.get(r)?;
        }
        Err(Error::TooDeep)
    }

    /// The object `reference` names: null if the table has none, has freed it, or holds it
    /// under another generation (§7.3.10).
    ///
    /// # Errors
    /// The parse error, [`Error::Cycle`] for an object that needs itself to be read,
    /// [`Error::WrongObject`] if the table points at another object and repair finds none, or
    /// [`Error::TooLarge`] once the document's work allowance is spent.
    pub fn get(&self, reference: Ref) -> Result<Object, Error> {
        if !self.in_progress.borrow_mut().insert(reference.num) {
            return Err(Error::Cycle);
        }
        let result = self.get_unguarded(reference);
        self.in_progress.borrow_mut().remove(&reference.num);
        result
    }

    fn get_unguarded(&self, reference: Ref) -> Result<Object, Error> {
        let result = self.lookup(reference);
        // A table that points at the wrong place is rebuilt once by scanning, then asked again.
        match result {
            Err(Error::WrongObject | Error::NotAnObject) if !self.repaired.get() => {
                self.rebuild()?;
                self.lookup(reference)
            }
            other => other,
        }
    }

    fn lookup(&self, reference: Ref) -> Result<Object, Error> {
        let entry = self.xref.borrow().entries.get(&reference.num).copied();
        match entry {
            None | Some(Entry::Free) => Ok(Object::Null),
            Some(Entry::InFile { offset, .. }) => {
                let mut parser = Parser::new(self.data, offset, self.limits, &self.meter);
                let (found, object) = parser.indirect(self)?;
                if found.num != reference.num {
                    Err(Error::WrongObject)
                } else if found.generation != reference.generation {
                    Ok(Object::Null)
                } else {
                    self.opened(object, found)
                }
            }
            Some(Entry::InStream { stream, .. }) => {
                if reference.generation != 0 {
                    return Ok(Object::Null);
                }
                let cache = self.object_stream(stream);
                let os = cache.0.as_ref().ok_or(Error::BadObjectStream)?;
                let &(start, end) = os.slots.get(&reference.num).ok_or(Error::BadObjectStream)?;
                let window = os.data.get(..end).ok_or(Error::BadObjectStream)?;
                let mut parser = Parser::new(window, start, self.limits, &self.meter);
                parser.object()
            }
        }
    }

    /// `object`, read from the file as object `id`: its strings decrypted if the document is
    /// encrypted, and, for a stream, which one it is, so that its data can be.
    fn opened(&self, mut object: Object, id: Ref) -> Result<Object, Error> {
        let Some(security) = self.security() else { return Ok(object) };
        if security.covers(id.num) {
            let spend = |work: usize| {
                self.meter.count_filtered(u64::try_from(work).unwrap_or(u64::MAX));
                self.meter.work(work)
            };
            security.open_strings(&mut object, id, &spend)?;
        }
        if let Object::Stream(stream) = &mut object {
            stream.id = Some(id);
        }
        Ok(object)
    }

    fn object_stream(&self, stream: u32) -> Rc<ObjectStreamCache> {
        if let Some(cached) = self.object_streams.borrow().get(&stream).cloned() {
            return cached;
        }
        let epoch = self.epoch.get();
        let loaded = Rc::new(ObjectStreamCache(self.load_object_stream(stream).ok()));
        // A rebuild while loading made this stream's table entry stale: do not keep it.
        if self.epoch.get() == epoch {
            self.object_streams.borrow_mut().insert(stream, Rc::clone(&loaded));
        }
        loaded
    }

    fn load_object_stream(&self, stream: u32) -> Result<ObjectStream, Error> {
        // An object stream is never itself inside an object stream.
        let entry = self.xref.borrow().entries.get(&stream).copied();
        let Some(Entry::InFile { offset, .. }) = entry else {
            return Err(Error::BadObjectStream);
        };
        let mut parser = Parser::new(self.data, offset, self.limits, &self.meter);
        // Its own /Length may come only from the file, never from another object stream:
        // otherwise object streams could chain through each other's lengths.
        let (found, mut object) = parser.indirect(&FileLengths(self))?;
        if found.num != stream {
            return Err(Error::BadObjectStream);
        }
        let Object::Stream(whole) = &mut object else { return Err(Error::BadObjectStream) };
        whole.id = Some(found);
        parse_object_stream(whole, self.decode(self.data, whole).data, self.limits, &self.meter)
    }

    /// A stream's decoded data, through its filters (an indirect `/Filter` or `/DecodeParms` is
    /// resolved first), drawn from the document's meter. Data that only partly decodes is
    /// returned with the reason.
    #[must_use]
    pub fn stream_data(&self, stream: &Stream) -> Decoded {
        let mut resolved = stream.clone();
        for key in [&b"Filter"[..], b"DecodeParms"] {
            self.resolve_list(&mut resolved.dict, key);
        }
        self.decode(self.data, &resolved)
    }

    /// Puts what `dict` has under `key` in the place of a reference to it, and of those in it if it is an
    /// array.
    fn resolve_list(&self, dict: &mut Dict, key: &[u8]) {
        let whole = |o: &Object| self.resolve(o).unwrap_or(Object::Null);
        let is_reference = |o: &Object| matches!(o, Object::Ref(_));
        let value = match dict.get(key) {
            Some(value) if is_reference(value) => whole(value),
            Some(Object::Array(items)) if items.iter().any(is_reference) => {
                Object::Array(items.clone())
            }
            _ => return,
        };
        let value = if let Object::Array(items) = value {
            Object::Array(items.iter().map(whole).collect())
        } else {
            value
        };
        dict.0.push((Name(key.to_vec()), value));
    }

    /// An inline image's data (§8.9.7), decoded through the filters its dictionary names: by
    /// `/F` and `/DP` or their full names, with abbreviated filter names allowed. Drawn from
    /// the document's meter, as stream data is.
    #[must_use]
    pub fn inline_image_data(&self, dict: &Dict, data: &[u8]) -> Decoded {
        let stream =
            Stream { dict: self.inline_filters(dict), start: 0, len: data.len(), id: None };
        self.decode(data, &stream)
    }

    /// An image stream's data for its image codec: decoded through every filter but a last
    /// one that is an image codec ([`ImageCodec`]), which is returned with its parameters for the
    /// caller to run. Without such a filter, the data is decoded through them all.
    #[must_use]
    pub fn image_data(&self, stream: &Stream) -> ImageData {
        let mut resolved = stream.clone();
        for key in [&b"Filter"[..], b"DecodeParms", b"Height"] {
            if let Some(value @ Object::Ref(_)) = stream.dict.get(key) {
                let value = self.resolve(value).unwrap_or(Object::Null);
                resolved.dict.0.push((Name(key.to_vec()), value));
            }
        }
        self.split_codec(self.data, resolved)
    }

    /// [`Document::image_data`] for an inline image's dictionary and data.
    #[must_use]
    pub fn inline_image_codec_data(&self, dict: &Dict, data: &[u8]) -> ImageData {
        let stream =
            Stream { dict: self.inline_filters(dict), start: 0, len: data.len(), id: None };
        self.split_codec(data, stream)
    }

    /// An inline image's filters, their parameters and its height, under their full names.
    fn inline_filters(&self, dict: &Dict) -> Dict {
        let mut entries = Vec::new();
        for (full, short) in
            [(&b"Filter"[..], &b"F"[..]), (b"DecodeParms", b"DP"), (b"Height", b"H")]
        {
            // An image that has both means the short one, as `MuPDF` and `PDFium` read it.
            if let Some(value) = dict.get(short).or_else(|| dict.get(full)) {
                let value = self.resolve(value).unwrap_or(Object::Null);
                entries.push((Name(full.to_vec()), value));
            }
        }
        Dict(entries)
    }

    /// Decodes `stream` (in `data`) through its filters, stopping before a last image codec.
    fn split_codec(&self, data: &[u8], mut stream: Stream) -> ImageData {
        // The filters and their parameters as aligned lists (a lone filter or dictionary is a
        // list of one), each entry resolved: a filter named by a reference is still a filter.
        let list = |key: &[u8]| -> Vec<Object> {
            match stream.dict.get(key).map(|v| self.resolve(v).unwrap_or(Object::Null)) {
                Some(Object::Array(items)) => {
                    items.iter().map(|v| self.resolve(v).unwrap_or(Object::Null)).collect()
                }
                Some(Object::Null) | None => Vec::new(),
                Some(other) => vec![other],
            }
        };
        let mut filters = list(b"Filter");
        let mut params = list(b"DecodeParms");
        let codec = match filters.last().and_then(Object::as_name) {
            Some(b"DCTDecode" | b"DCT") => ImageCodec::Dct,
            Some(b"JPXDecode") => ImageCodec::Jpx,
            Some(b"JBIG2Decode") => ImageCodec::Jbig2,
            _ => {
                for key in [&b"Filter"[..], b"DecodeParms"] {
                    self.resolve_list(&mut stream.dict, key);
                }
                return ImageData { data: self.decode(data, &stream), codec: None };
            }
        };
        // The codec's parameters are those at its own place in the list; the rest go with the
        // filters before it.
        let at = filters.len().saturating_sub(1);
        filters.truncate(at);
        let codec_params = if params.len() > at { params.swap_remove(at) } else { Object::Null };
        params.truncate(at);
        stream.dict.0.retain(|(k, _)| k.as_bytes() != b"Filter" && k.as_bytes() != b"DecodeParms");
        if !filters.is_empty() {
            stream.dict.0.push((Name(b"Filter".to_vec()), Object::Array(filters)));
            stream.dict.0.push((Name(b"DecodeParms".to_vec()), Object::Array(params)));
        }
        let codec_params = if let Object::Dict(d) = codec_params { d } else { Dict(Vec::new()) };
        ImageData { data: self.decode(data, &stream), codec: Some((codec, codec_params)) }
    }

    fn endstream_index(&self) -> &[usize] {
        self.endstreams.get_or_init(|| {
            // One pass over the file, paid for once.
            self.meter.work(self.data.len());
            let mut out = Vec::new();
            let mut pos = 0usize;
            while let Some(at) =
                self.data.get(pos..).and_then(|rest| mainsheet_find(rest, b"endstream"))
            {
                let found = pos.saturating_add(at);
                out.push(found);
                pos = found.saturating_add(9);
            }
            out
        })
    }

    /// An indirect `/Length`: the integer `reference` names, read as one token after the
    /// object's header (or at its object-stream slot, when `in_streams`) and never parsed
    /// further. Reading one never needs another length.
    fn length_token(&self, reference: Ref, in_streams: bool) -> Option<i64> {
        let entry = self.xref.borrow().entries.get(&reference.num).copied();
        match entry {
            Some(Entry::InFile { offset, .. }) => {
                let mut parser = Parser::new(self.data, offset, self.limits, &self.meter);
                let (found, value) = parser.indirect_int().ok()?;
                (found == reference).then_some(value).flatten()
            }
            Some(Entry::InStream { stream, .. }) if in_streams && reference.generation == 0 => {
                if !self.in_progress.borrow_mut().insert(reference.num) {
                    return None;
                }
                let cache = self.object_stream(stream);
                self.in_progress.borrow_mut().remove(&reference.num);
                let os = cache.0.as_ref()?;
                let &(start, end) = os.slots.get(&reference.num)?;
                let window = os.data.get(..end)?;
                let mut parser = Parser::new(window, start, self.limits, &self.meter);
                match parser.lexer.next() {
                    Ok(Some(Token::Int(i))) => Some(i),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

impl LengthResolver for Document<'_> {
    fn length(&self, reference: Ref) -> Option<i64> {
        self.length_token(reference, true)
    }

    fn endstream_after(&self, data: &[u8], from: usize) -> Option<usize> {
        endstream_in_index(self, data, from)
    }
}

/// Lengths for an object stream's own `/Length`: from the file only.
struct FileLengths<'d, 'a>(&'d Document<'a>);

impl LengthResolver for FileLengths<'_, '_> {
    fn length(&self, reference: Ref) -> Option<i64> {
        self.0.length_token(reference, false)
    }

    fn endstream_after(&self, data: &[u8], from: usize) -> Option<usize> {
        endstream_in_index(self.0, data, from)
    }
}

/// The first `endstream` at or after `from`, from the document's index when `data` is the
/// document's own bytes (searching otherwise).
fn endstream_in_index(document: &Document<'_>, data: &[u8], from: usize) -> Option<usize> {
    if std::ptr::eq(data, document.data) {
        let index = document.endstream_index();
        index.get(index.partition_point(|&p| p < from)).copied()
    } else {
        NoResolver.endstream_after(data, from)
    }
}

/// An image codec run by the caller, not here: its output depends on the size an image is
/// drawn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageCodec {
    /// `DCTDecode`: baseline and progressive JPEG.
    Dct,
    /// `JPXDecode`: JPEG 2000.
    Jpx,
    /// `JBIG2Decode`, whose shared data is in another stream its parameters name.
    Jbig2,
}

/// An image's data, decoded through its filters up to its image codec, if it has one, with
/// that codec's parameters (`/DecodeParms`).
#[derive(Debug)]
pub struct ImageData {
    pub data: Decoded,
    pub codec: Option<(ImageCodec, Dict)>,
}

/// Decodes a stream's data through its `/Filter` chain with `/DecodeParms`. Every stage pays
/// for the bytes it reads and writes, and its output is drawn from the decode allowance; so is
/// the copy of unfiltered data. A stage that fails partway still passes what it decoded to the
/// next stage, and the first problem is reported; a stage that cannot run at all (an unsupported
/// filter, bad parameters, an empty meter) ends the chain with no data, never with the previous
/// stage's output passed off as decoded.
///
/// `open` decrypts the data before the first stage, and says no if that was more work than allowed.
pub(crate) fn decode_stream(
    data: &[u8],
    stream: &Stream,
    open: impl FnOnce(&mut Vec<u8>) -> bool,
    limits: Limits,
    meter: &Meter,
) -> Decoded {
    let fail = |problem| Decoded { data: Vec::new(), problem: Some(problem) };
    let end = stream.start.saturating_add(stream.len);
    let raw = data.get(stream.start..end).or_else(|| data.get(stream.start..)).unwrap_or_default();
    if !meter.work(raw.len()) || raw.len() > meter.decoded_remaining() {
        return fail(mainsheet_filters::Error::OutputLimit { limit: meter.decoded_remaining() });
    }
    meter.spend_decoded(raw.len());
    let mut current = Vec::new();
    if current.try_reserve_exact(raw.len()).is_err() {
        return fail(mainsheet_filters::Error::AllocationFailed);
    }
    current.extend_from_slice(raw);
    if !open(&mut current) {
        return fail(mainsheet_filters::Error::OutputLimit { limit: meter.decoded_remaining() });
    }
    // `None` for `Crypt`, which only says how the data was encrypted (§7.4.10).
    let named = |name: &[u8]| (name != b"Crypt").then(|| Filter::from_name(name));
    let filters: Vec<Option<Filter>> = match stream.dict.get(b"Filter") {
        Some(Object::Name(n)) => vec![named(n.as_bytes())],
        Some(Object::Array(a)) => {
            a.iter().map(|f| f.as_name().map_or(Some(Filter::Other), named)).collect()
        }
        _ => Vec::new(),
    };
    let params: Vec<Option<&Dict>> = match stream.dict.get(b"DecodeParms") {
        Some(Object::Dict(d)) => vec![Some(d)],
        Some(Object::Array(a)) => a.iter().map(Object::as_dict).collect(),
        _ => Vec::new(),
    };
    if filters.len() > 8 {
        return fail(mainsheet_filters::Error::Unsupported);
    }
    let mut problem = None;
    for (i, &filter) in filters.iter().enumerate() {
        let Some(filter) = filter else { continue };
        let dict = params.get(i).copied().flatten();
        let filter_params = match filter_params(dict, stream.dict.int(b"Height")) {
            Ok(p) => p,
            Err(e) => return fail(e),
        };
        // Brotli with a dictionary of the document's own (the draft's `/D`) says something else without it.
        if filter == Filter::Brotli && dict.and_then(|d| d.get(b"D")).is_some() {
            return fail(mainsheet_filters::Error::Unsupported);
        }
        let limit = limits.max_stream_bytes.min(meter.decoded_remaining());
        // Flate's and Brotli's blocks are charged as they are read, from what the document has left; then
        // they are drawn from the meter with the bytes read and written.
        let mut blocks = 0u64;
        let allowance = u64::try_from(meter.work_remaining()).unwrap_or(u64::MAX);
        let decoded = mainsheet_filters::decode_metered(
            filter,
            &filter_params,
            &current,
            limit,
            allowance,
            &mut blocks,
        );
        meter.spend_decoded(decoded.data.len());
        meter.count_filtered(blocks);
        let blocks = usize::try_from(blocks).unwrap_or(usize::MAX);
        if !meter.work(current.len().saturating_add(decoded.data.len()).saturating_add(blocks)) {
            return fail(mainsheet_filters::Error::OutputLimit { limit });
        }
        if decoded.problem == Some(mainsheet_filters::Error::Unsupported) {
            return fail(mainsheet_filters::Error::Unsupported);
        }
        problem = problem.or(decoded.problem);
        current = decoded.data;
    }
    Decoded { data: current, problem }
}

/// A filter's parameters. `height` is the image's, if the stream is one: the rows wanted of
/// fax data, whatever its own `Rows` says.
fn filter_params(
    parms: Option<&Dict>,
    height: Option<i64>,
) -> Result<Params, mainsheet_filters::Error> {
    let mut fax = Fax { rows: height.unwrap_or(0), ..Fax::default() };
    let Some(p) = parms else { return Ok(Params { fax, ..Params::default() }) };
    let is = |key: &[u8]| matches!(p.get(key), Some(Object::Bool(true)));
    fax.k = p.int(b"K").unwrap_or(fax.k);
    fax.columns = p.int(b"Columns").unwrap_or(fax.columns);
    fax.rows = height.or_else(|| p.int(b"Rows")).unwrap_or(0);
    fax.byte_align = is(b"EncodedByteAlign");
    fax.black_is_1 = is(b"BlackIs1");
    let predictor = Predictor::from_params(
        p.int(b"Predictor").unwrap_or(1),
        p.int(b"Colors").unwrap_or(1),
        p.int(b"BitsPerComponent").unwrap_or(8),
        p.int(b"Columns").unwrap_or(1),
    )?;
    Ok(Params { predictor, early_change: p.int(b"EarlyChange").unwrap_or(1) != 0, fax })
}

/// Parses an object stream (§7.5.7): `/N` pairs of object number and offset, then the objects
/// from `/First`. Offsets must rise strictly, so slots never overlap and no object's text can be
/// shared by several numbers; each object is later parsed only within its own slot. The slot
/// table is charged to the decode allowance with the data.
fn parse_object_stream(
    stream: &Stream,
    body: Vec<u8>,
    limits: Limits,
    meter: &Meter,
) -> Result<ObjectStream, Error> {
    let n = stream
        .dict
        .int(b"N")
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(Error::BadObjectStream)?;
    let first = stream
        .dict
        .int(b"First")
        .and_then(|f| usize::try_from(f).ok())
        .ok_or(Error::BadObjectStream)?;
    if n > limits.max_objects {
        return Err(Error::TooLarge);
    }
    let mut header = Parser::new(&body, 0, limits, meter);
    let mut starts: Vec<(u32, usize)> = Vec::new();
    for _ in 0..n {
        let (Ok(Object::Int(num)), Ok(Object::Int(offset))) = (header.object(), header.object())
        else {
            break;
        };
        let (Ok(num), Ok(offset)) = (u32::try_from(num), usize::try_from(offset)) else { break };
        let Some(start) = first.checked_add(offset) else { break };
        if starts.last().is_some_and(|&(_, previous)| start <= previous) {
            break; // offsets must rise strictly
        }
        starts.push((num, start));
    }
    let slot_bytes = starts.len().saturating_mul(32);
    if slot_bytes > meter.decoded_remaining() {
        return Err(Error::TooLarge);
    }
    meter.spend_decoded(slot_bytes);
    let mut slots = BTreeMap::new();
    for (i, &(num, start)) in starts.iter().enumerate() {
        let end = starts.get(i.saturating_add(1)).map_or(body.len(), |&(_, next)| next);
        // The first definition of a number in a stream wins.
        slots.entry(num).or_insert((start, end.min(body.len())));
    }
    Ok(ObjectStream { slots, data: body })
}
