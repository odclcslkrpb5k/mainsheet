//! Files (PostScript Language Reference, §3.8): the document, strings and procedures read as files, and filters on
//! any of them. There is no other file (docs/plan-postscript.md §3). A filter reads nothing before it is read
//! from, for programs make one, run on, and only then read.

use crate::decode::{Decoder, State};
use crate::error::Error;
use crate::lexer::is_space;
use crate::object::{FileId, Object};

/// Bytes decoded at a time.
const CHUNK: usize = 1 << 12;

/// Filters on filters: real files have two or three.
pub(crate) const MAX_DEPTH: u32 = 32;

/// Files that may be open at once.
const MAX_FILES: usize = 1 << 16;

/// Bytes that all files together may hold: strings read as files, what was decoded and not yet read, and the tables of
/// filters. A quarter of what the runner has besides the program's memory (docs/plan-postscript.md §5).
const MAX_ALL_HELD: usize = 64 << 20;

/// Bytes a file may hold that were decoded and not yet read: a string's length and one more chunk.
const MAX_HELD: usize = (16 << 20) + CHUNK;

#[derive(Debug)]
enum Kind {
    /// The document, from here on.
    Document(usize),
    /// Bytes that are all there: a string's, as they were when it was opened.
    Bytes,
    /// What a procedure gives, a string at a time.
    Procedure(Object),
    Filter {
        decoder: Box<Decoder>,
        from: FileId,
        depth: u32,
        is_eexec: bool,
    },
    /// It takes what is written, and gives nothing.
    Sink,
}

/// The document.
pub(crate) const DOCUMENT: FileId = FileId { at: 0, serial: 0 };

/// An open file, or the place of one that was closed.
#[derive(Debug)]
struct Stream {
    serial: u32,
    /// Bytes counted for it in [`Files::held`].
    cost: usize,
    kind: Kind,
    /// What was decoded or given and not yet read: from `at` on.
    held: Vec<u8>,
    at: usize,
    /// Nothing more comes.
    ended: bool,
    is_open: bool,
}

/// What came of asking for more.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum More {
    Some,
    /// The end.
    None,
    /// A procedure has to run first, whose string goes to this file.
    Ask(FileId, Object),
}

/// All files of a program, over the bytes of the document.
#[derive(Debug)]
pub(crate) struct Files<'d> {
    document: &'d [u8],
    streams: Vec<Stream>,
    /// Places of closed files, which the next ones take.
    free: Vec<u32>,
    /// The number the next file gets.
    next: u32,
    /// Bytes that all of them hold.
    held: usize,
    /// Bytes read and decoded since it was last asked.
    pub(crate) work: u64,
    /// The same for decoding alone, which has an allowance of its own.
    pub(crate) decoding: u64,
}

fn units(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

impl<'d> Files<'d> {
    /// With the document as the first file.
    pub(crate) fn new(document: &'d [u8]) -> Self {
        let mut first = Stream::new(Kind::Document(0), Vec::new());
        first.serial = DOCUMENT.serial;
        let (streams, free) = (vec![first], Vec::new());
        Self { document, streams, free, next: 1, held: 0, work: 0, decoding: 0 }
    }

    fn get(&self, id: FileId) -> Option<&Stream> {
        self.streams
            .get(usize::try_from(id.at).ok()?)
            .filter(|s| s.serial == id.serial && s.is_open)
    }

    fn get_mut(&mut self, id: FileId) -> Option<&mut Stream> {
        self.streams
            .get_mut(usize::try_from(id.at).ok()?)
            .filter(|s| s.serial == id.serial && s.is_open)
    }

    fn open(&mut self, mut stream: Stream) -> Result<FileId, Error> {
        let serial = self.next;
        stream.serial = serial;
        let id = if let Some(at) = self.free.pop() {
            let id = FileId { at, serial };
            let place = usize::try_from(at).map_err(|_e| Error::LimitCheck)?;
            *self.streams.get_mut(place).ok_or(Error::LimitCheck)? = stream;
            id
        } else {
            if self.streams.len() >= MAX_FILES {
                return Err(Error::LimitCheck);
            }
            self.streams.push(stream);
            let at = self.streams.len().saturating_sub(1);
            FileId { at: u32::try_from(at).map_err(|_e| Error::LimitCheck)?, serial }
        };
        self.next = serial.checked_add(1).ok_or(Error::LimitCheck)?;
        if let Err(why) = self.count(id) {
            self.forget(id);
            return Err(why);
        }
        Ok(id)
    }

    /// Counts what `id` holds now, instead of what it held before.
    fn count(&mut self, id: FileId) -> Result<(), Error> {
        let Some(stream) = self.get_mut(id) else { return Ok(()) };
        let own = if let Kind::Filter { decoder, .. } = &stream.kind { decoder.size() } else { 0 };
        let cost = stream.held.capacity().saturating_add(own).saturating_add(size_of::<Stream>());
        let before = std::mem::replace(&mut stream.cost, cost);
        self.held = self.held.saturating_sub(before).saturating_add(cost);
        if self.held > MAX_ALL_HELD { Err(Error::Memory) } else { Ok(()) }
    }

    pub(crate) fn of_bytes(&mut self, bytes: Vec<u8>) -> Result<FileId, Error> {
        let mut stream = Stream::new(Kind::Bytes, bytes);
        stream.ended = true;
        self.open(stream)
    }

    pub(crate) fn of_procedure(&mut self, procedure: Object) -> Result<FileId, Error> {
        self.open(Stream::new(Kind::Procedure(procedure), Vec::new()))
    }

    pub(crate) fn sink(&mut self) -> Result<FileId, Error> {
        let mut stream = Stream::new(Kind::Sink, Vec::new());
        stream.ended = true;
        self.open(stream)
    }

    pub(crate) fn filter(&mut self, decoder: Decoder, from: FileId) -> Result<FileId, Error> {
        let depth = self.depth(from).saturating_add(1);
        if depth > MAX_DEPTH {
            return Err(Error::LimitCheck);
        }
        let is_eexec = matches!(decoder, Decoder::Eexec(_));
        let decoder = Box::new(decoder);
        self.open(Stream::new(Kind::Filter { decoder, from, depth, is_eexec }, Vec::new()))
    }

    fn depth(&self, id: FileId) -> u32 {
        match self.get(id).map(|s| &s.kind) {
            Some(Kind::Filter { depth, .. }) => *depth,
            _ => 0,
        }
    }

    /// The number the next file gets: for `save`, and [`Files::cut`] at its `restore`.
    pub(crate) fn mark(&self) -> u32 {
        self.next
    }

    /// Closes the files opened since that `mark`.
    pub(crate) fn cut(&mut self, mark: u32) {
        let places = self.streams.iter().zip(0u32..);
        let newer = places.filter(|(s, _)| s.is_open && s.serial >= mark);
        let newer: Vec<FileId> = newer.map(|(s, at)| FileId { at, serial: s.serial }).collect();
        self.work = self.work.saturating_add(units(self.streams.len()) / 8);
        for id in newer {
            self.forget(id);
        }
    }

    /// Frees the place of `id`.
    fn forget(&mut self, id: FileId) {
        if id == DOCUMENT {
            return;
        }
        if let Some(stream) = self.get_mut(id) {
            let cost = stream.cost;
            *stream = Stream::new(Kind::Sink, Vec::new());
            stream.is_open = false;
            self.free.push(id.at);
            self.held = self.held.saturating_sub(cost);
        }
    }

    pub(crate) fn is_open(&self, id: FileId) -> bool {
        self.get(id).is_some()
    }

    pub(crate) fn is_sink(&self, id: FileId) -> bool {
        self.get(id).is_some_and(|s| matches!(s.kind, Kind::Sink))
    }

    /// Whether everything that is to come of `id` is known already.
    pub(crate) fn has_ended(&self, id: FileId) -> bool {
        self.get(id).is_none_or(|s| !s.is_open || s.ended || matches!(s.kind, Kind::Document(_)))
    }

    /// What can be read of `id` at once.
    pub(crate) fn window(&self, id: FileId) -> &[u8] {
        let Some(stream) = self.get(id) else { return &[] };
        match stream.kind {
            Kind::Document(at) => self.document.get(at..).unwrap_or_default(),
            Kind::Bytes | Kind::Procedure(_) | Kind::Filter { .. } | Kind::Sink => {
                stream.held.get(stream.at..).unwrap_or_default()
            }
        }
    }

    /// Goes `count` bytes on in `id`.
    pub(crate) fn consume(&mut self, id: FileId, count: usize) {
        self.work = self.work.saturating_add(units(count));
        let end = self.document.len();
        let Some(stream) = self.get_mut(id) else { return };
        if let Kind::Document(at) = &mut stream.kind {
            *at = at.saturating_add(count).min(end);
            return;
        }
        stream.at = stream.at.saturating_add(count).min(stream.held.len());
        if stream.at == stream.held.len() {
            stream.held.clear();
            stream.at = 0;
        } else if stream.at > CHUNK && stream.at > stream.held.len() / 2 {
            stream.held.drain(..stream.at);
            stream.at = 0;
        }
    }

    /// Has more of `id` ready than there is, as much again as there is or a chunk.
    pub(crate) fn more(&mut self, id: FileId) -> Result<More, Error> {
        let here = self.window(id).len();
        // Bytes read ahead of the program cannot be given back unless the document holds them (`close`).
        let ahead = if self.is_eexec_of_a_filter(id) { 1 } else { here.max(CHUNK) };
        let wanted = here.saturating_add(ahead).min(MAX_HELD);
        if here >= MAX_HELD {
            return Err(Error::LimitCheck);
        }
        loop {
            if self.has_ended(id) {
                return Ok(if self.window(id).len() > here { More::Some } else { More::None });
            }
            let Some(stream) = self.get(id) else { return Ok(More::None) };
            if let Kind::Procedure(procedure) = stream.kind {
                return Ok(More::Ask(id, procedure));
            }
            let asked = self.step(id, wanted)?;
            if let Some(asked) = asked {
                // What there is may do for now.
                return Ok(if self.window(id).len() > here { More::Some } else { asked });
            }
            if self.window(id).len() >= wanted {
                return Ok(More::Some);
            }
        }
    }

    /// Has file `id` give the JPEG file it decodes as that is, if it does and nothing was read of it yet.
    pub(crate) fn pass_on_jpeg(&mut self, id: FileId) -> bool {
        let Some(stream) = self.get_mut(id).filter(|s| s.held.is_empty() && !s.ended) else {
            return false;
        };
        let Kind::Filter { decoder, .. } = &mut stream.kind else { return false };
        if let Decoder::Jpeg(jpeg) = decoder.as_mut() { jpeg.pass_on() } else { false }
    }

    /// One step of the filter `id`, whose window is to have `wanted` bytes: what it needs first, if anything.
    /// (It goes down a chain of filters, [`MAX_DEPTH`] at most.)
    fn step(&mut self, id: FileId, wanted: usize) -> Result<Option<More>, Error> {
        let Some(stream) = self.get_mut(id) else { return Ok(None) };
        let Kind::Filter { decoder, from, .. } = &mut stream.kind else {
            return Ok(None);
        };
        let from = *from;
        // Out of its place while it reads from another file.
        let nothing = Decoder::RunLength(crate::decode::RunLength::default());
        let mut decoder = std::mem::replace(decoder.as_mut(), nothing);
        let mut out = std::mem::take(&mut stream.held);
        let before = out.len();
        let room = stream.at.saturating_add(wanted);
        if let Decoder::Fax(fax) = &mut decoder
            && self.is_document(from)
        {
            fax.see_all();
        }
        let step = decoder.step(self.window(from), &mut out, room);
        let made = out.len().saturating_sub(before);
        self.decoding = self.decoding.saturating_add(units(made)).saturating_add(units(step.used));
        let mut ended = step.state != State::Going;
        let is_stuck = step.used == 0 && made == 0 && !ended;
        self.consume(from, step.used);
        let mut asked = None;
        if is_stuck || (self.window(from).is_empty() && !ended && out.len() < room) {
            match if self.has_ended(from) { More::None } else { self.more(from)? } {
                More::Some => {}
                More::None => {
                    // Cut short: what was held back is all there will be.
                    decoder.finish(&mut out);
                    ended = true;
                }
                ask @ More::Ask(..) => asked = Some(ask),
            }
        }
        self.decoding = self.decoding.saturating_add(decoder.take_work());
        if let Some(stream) = self.get_mut(id) {
            stream.held = out;
            stream.ended = ended;
            if let Kind::Filter { decoder: slot, .. } = &mut stream.kind {
                **slot = decoder;
            }
        }
        self.count(id)?;
        Ok(asked)
    }

    /// Whether `id` is what `eexec` reads, and that comes out of another filter.
    fn is_eexec_of_a_filter(&self, id: FileId) -> bool {
        let kind = self.get(id).map(|s| &s.kind);
        matches!(kind, Some(Kind::Filter { from, is_eexec: true, .. }) if !self.is_document(*from))
    }

    fn is_document(&self, id: FileId) -> bool {
        self.get(id).is_some_and(|s| matches!(s.kind, Kind::Document(_)))
    }

    /// Reads on if nothing is held, so that a filter whose data has all been read has come to its end too, and
    /// the file beneath stands behind it; then it is closed (§3.8.1). A procedure is not asked for that.
    pub(crate) fn settle(&mut self, id: FileId) -> Result<(), Error> {
        if self.window(id).is_empty() && !self.has_ended(id) && self.depth(id) > 0 {
            self.more(id)?;
        }
        if self.window(id).is_empty()
            && self.has_ended(id)
            && !self.is_document(id)
            && !self.is_sink(id)
        {
            self.forget(id);
        }
        Ok(())
    }

    /// What the procedure of file `id` gave: `bytes`, and none at its end.
    pub(crate) fn give(&mut self, id: FileId, bytes: &[u8]) -> Result<(), Error> {
        if let Some(stream) = self.get_mut(id) {
            stream.held.extend_from_slice(bytes);
            stream.ended = bytes.is_empty();
        }
        self.count(id)
    }

    /// Closes `id`. What an `eexec` had read ahead goes back to the document.
    pub(crate) fn close(&mut self, id: FileId) {
        let unread = self.window(id).len();
        let Some(stream) = self.get_mut(id) else { return };
        let kind = if matches!(stream.kind, Kind::Document(_)) {
            // It is at its end, whatever was left.
            stream.kind = Kind::Document(usize::MAX);
            return;
        } else {
            std::mem::replace(&mut stream.kind, Kind::Sink)
        };
        self.forget(id);
        let Kind::Filter { decoder, from, is_eexec: true, .. } = kind else { return };
        let Decoder::Eexec(eexec) = decoder.as_ref() else { return };
        let (mut back, digits) = eexec.characters(unread);
        let document = self.document;
        let Some(Stream { kind: Kind::Document(at), .. }) = self.get_mut(from) else {
            return;
        };
        while back > 0 && *at > 0 {
            *at = at.saturating_sub(1);
            if !digits || document.get(*at).is_some_and(|b| !is_space(*b)) {
                back = back.saturating_sub(1);
            }
        }
    }

    /// Reads `id` to its end.
    pub(crate) fn flush(&mut self, id: FileId) -> Result<More, Error> {
        loop {
            let there = self.window(id).len();
            self.consume(id, there);
            if self.has_ended(id) {
                return Ok(More::None);
            }
            match self.more(id)? {
                More::Some => {}
                asked @ (More::None | More::Ask(..)) => return Ok(asked),
            }
        }
    }

    /// Where the program reads the document, in bytes from its start.
    pub(crate) fn position(&self, id: FileId) -> Option<usize> {
        match self.get(id)?.kind {
            Kind::Document(at) => Some(at),
            Kind::Bytes | Kind::Procedure(_) | Kind::Filter { .. } | Kind::Sink => None,
        }
    }
}

impl Stream {
    fn new(kind: Kind, held: Vec<u8>) -> Self {
        Self { serial: 0, cost: 0, kind, held, at: 0, ended: false, is_open: true }
    }
}
