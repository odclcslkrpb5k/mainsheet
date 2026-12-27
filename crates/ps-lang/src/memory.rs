//! The program's memory (PostScript Language Reference, §3.7; docs/plan-postscript.md §5): two blocks, local and
//! global, each of a fixed size that is set aside at the start and only touched as it is used.
//!
//! Arrays and strings are parts of a block, given out one after another; a dictionary is a line in a list and a
//! part for its entries. `restore` cuts the local block back to where it was at the `save`, and undoes from a
//! journal what was changed in what is older. What lies in global memory is never undone. Nothing is given
//! back otherwise: real files use a few megabytes (docs/plan-postscript.md §13).
#![expect(clippy::wildcard_enum_match_arm, reason = "a key is of any kind but two")]

use std::cell::Cell;
use std::collections::BTreeMap;

use crate::error::Error;
use crate::object::{Access, DictId, NameId, Object, Part};

/// Bytes for strings, local and global. A power of two each, as all of these: the helper's allocator rounds up to
/// one, and what it sets aside is then what is said here.
const LOCAL_BYTES: usize = 64 << 20;
const GLOBAL_BYTES: usize = 16 << 20;
/// Objects of 16 bytes, in arrays and dictionaries: 128 MiB and 16.
const LOCAL_CELLS: usize = 8 << 20;
const GLOBAL_CELLS: usize = 1 << 20;
/// Dictionaries, of 32 bytes a line: 8 MiB and 2.
const LOCAL_DICTS: usize = 1 << 18;
const GLOBAL_DICTS: usize = 1 << 16;
/// Changes that `restore` can undo, of 40 bytes at most: no more than one for every cell and `save`.
const JOURNAL: usize = 512 << 10;

/// The longest array or string, in cells or bytes.
pub const LONGEST: u32 = 16 << 20;

/// `save`s in one another.
const MAX_SAVES: usize = 256;

/// The longest name (Appendix B says 127; files with longer ones exist).
const MAX_NAME: usize = 1 << 12;
/// Names, and their bytes, all together: they are never given back.
const MAX_NAMES: usize = 1 << 17;
const NAME_BYTES: usize = 4 << 20;

/// The fewest slots a dictionary has once it has any.
const FEWEST_SLOTS: u32 = 8;

/// The most slots made for entries that have not come yet.
const AHEAD: u32 = 256;

/// Spreads keys over the slots: 2^32 divided by the golden ratio (Knuth, volume 3, §6.4).
const SPREAD: u32 = 0x9E37_79B9;

/// A dictionary: its entries lie in `slots`, a key and a value each; a key of `Null` is a free slot, and one of
/// `Mark` one that was given up.
#[derive(Debug, Clone, Copy)]
struct Header {
    /// The first cell of its slots, and how many slots there are: none, or a power of two.
    start: u32,
    slots: u32,
    used: u32,
    /// Slots that are not free, those given up included.
    taken: u32,
    /// What `dict` was asked for.
    max: u32,
    access: Access,
    /// The generation in which it was last written to the journal.
    logged: u32,
}

#[derive(Debug, Default)]
struct Block {
    bytes: Vec<u8>,
    cells: Vec<Object>,
    dicts: Vec<Header>,
}

#[derive(Debug, Clone, Copy)]
enum Change {
    Cell { at: u32, old: Object },
    Dict { at: u32, old: Header },
}

/// How things were at a `save`.
#[derive(Debug, Clone, Copy)]
struct Saved {
    number: u32,
    bytes: usize,
    cells: usize,
    dicts: usize,
    journal: usize,
}

/// See the module.
#[derive(Debug)]
pub struct Memory {
    local: Block,
    global: Block,
    names: Vec<Box<[u8]>>,
    known: BTreeMap<Box<[u8]>, u32>,
    name_bytes: usize,
    journal: Vec<Change>,
    /// A bit for each local cell: whether it is in the journal since the last `save` or `restore`.
    logged: Vec<u64>,
    /// Goes up at each of those.
    generation: u32,
    saves: Vec<Saved>,
    /// The number the last `save` got.
    last_save: u32,
    /// While the first dictionaries are made, global memory may refer to local.
    is_founding: bool,
    /// Work done since it was last asked: probes, cells and bytes; and those that were only read.
    work: u64,
    read: Cell<u64>,
}

fn at(v: u32) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

fn length(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Where the search for `key` begins.
fn hash(key: Object) -> u32 {
    let (kind, value) = match key {
        Object::Name { id, .. } => (0, id.0),
        Object::Int(v) => (1, v.cast_unsigned()),
        Object::Real(v) => (2, v.to_bits()),
        Object::Bool(v) => (3, u32::from(v)),
        Object::Operator(op) => (4, u32::from(op.0)),
        Object::Array { part, .. } => (5, part.start),
        Object::Dict { id, .. } => (6, id.at),
        Object::File { id, .. } => (7, id.serial),
        Object::Save(v) => (8, v),
        Object::Font(v) => (9, v),
        Object::String { part, .. } => (10, part.start),
        Object::State(v) => (11, v),
        Object::Null | Object::Mark => (12, 0),
    };
    let mixed = value.wrapping_mul(SPREAD) ^ u32::wrapping_mul(kind, SPREAD).rotate_left(16);
    mixed ^ (mixed >> 15)
}

/// Whether two keys are the same: whether one is to be executed does not matter.
fn same_key(a: Object, b: Object) -> bool {
    match (a, b) {
        (Object::Name { id: a, .. }, Object::Name { id: b, .. }) => a == b,
        (Object::Array { part: a, .. }, Object::Array { part: b, .. }) => a == b,
        (Object::Dict { id: a, .. }, Object::Dict { id: b, .. }) => a == b,
        (Object::File { id: a, .. }, Object::File { id: b, .. }) => a == b,
        _ => a == b,
    }
}

impl Block {
    fn reserve(bytes: usize, cells: usize, dicts: usize) -> Result<Self, Error> {
        let mut block = Self::default();
        block.bytes.try_reserve_exact(bytes).map_err(|_e| Error::Memory)?;
        block.cells.try_reserve_exact(cells).map_err(|_e| Error::Memory)?;
        block.dicts.try_reserve_exact(dicts).map_err(|_e| Error::Memory)?;
        Ok(block)
    }

    /// `count` new cells of null; no more than were set aside.
    fn cells(&mut self, count: usize) -> Result<u32, Error> {
        let start = self.cells.len();
        let end = start.checked_add(count).filter(|end| *end <= self.cells.capacity());
        self.cells.resize(end.ok_or(Error::Memory)?, Object::Null);
        Ok(length(start))
    }

    fn header(&self, id: u32) -> Option<&Header> {
        self.dicts.get(at(id))
    }

    /// The key and the value in slot `slot` of `header`.
    fn slot(&self, header: &Header, slot: u32) -> Option<(Object, Object)> {
        let first = at(header.start.checked_add(slot.checked_mul(2)?)?);
        match self.cells.get(first..)? {
            [key, value, ..] => Some((*key, *value)),
            _ => None,
        }
    }
}

/// What a search for a key came to.
enum Found {
    /// It is in this slot.
    Here(u32),
    /// It is not there, and would go into this slot, which was given up before or is free.
    Free { slot: u32, given_up: bool },
    /// It is not there, nor is there room.
    Full,
}

impl Memory {
    /// Sets the memory aside: all of it, or a 2^`less`th part, for tests that make many.
    ///
    /// # Errors
    /// [`Error::Memory`] if there is not enough.
    pub fn new(less: u32) -> Result<Self, Error> {
        let of = |whole: usize| whole.checked_shr(less).unwrap_or(0);
        let mut journal = Vec::new();
        journal.try_reserve_exact(of(JOURNAL)).map_err(|_e| Error::Memory)?;
        Ok(Self {
            local: Block::reserve(of(LOCAL_BYTES), of(LOCAL_CELLS), of(LOCAL_DICTS))?,
            global: Block::reserve(of(GLOBAL_BYTES), of(GLOBAL_CELLS), of(GLOBAL_DICTS))?,
            names: Vec::new(),
            known: BTreeMap::new(),
            name_bytes: 0,
            journal,
            logged: Vec::new(),
            generation: 0,
            saves: Vec::new(),
            last_save: 0,
            is_founding: false,
            work: 0,
            read: Cell::new(0),
        })
    }

    pub(crate) fn set_founding(&mut self, to: bool) {
        self.is_founding = to;
    }

    fn block(&self, global: bool) -> &Block {
        if global { &self.global } else { &self.local }
    }

    fn block_mut(&mut self, global: bool) -> &mut Block {
        if global { &mut self.global } else { &mut self.local }
    }

    fn charge(&mut self, units: u32) {
        self.work = self.work.saturating_add(u64::from(units));
    }

    /// Bytes in use, all kinds together: what `vmstatus` would tell if it told the truth, for tests and measuring.
    #[must_use]
    pub fn used(&self) -> usize {
        let of = |b: &Block| {
            let cells = b.cells.len().saturating_mul(size_of::<Object>());
            let dicts = b.dicts.len().saturating_mul(size_of::<Header>());
            b.bytes.len().saturating_add(cells).saturating_add(dicts)
        };
        let journal = self.journal.len().saturating_mul(size_of::<Change>());
        of(&self.local)
            .saturating_add(of(&self.global))
            .saturating_add(journal)
            .saturating_add(self.name_bytes)
    }

    // --- names ---

    /// The number of the name `text`.
    ///
    /// # Errors
    /// [`Error::LimitCheck`] for one that is too long, [`Error::Memory`] for one too many.
    pub fn name(&mut self, text: &[u8]) -> Result<NameId, Error> {
        if let Some(id) = self.known.get(text) {
            return Ok(NameId(*id));
        }
        if text.len() > MAX_NAME {
            return Err(Error::LimitCheck);
        }
        let bytes = self.name_bytes.saturating_add(text.len());
        if self.names.len() >= MAX_NAMES || bytes > NAME_BYTES {
            return Err(Error::Memory);
        }
        self.name_bytes = bytes;
        let id = length(self.names.len());
        self.names.push(text.into());
        self.known.insert(text.into(), id);
        Ok(NameId(id))
    }

    /// The name `text`, if the program has used it.
    #[must_use]
    pub fn known(&self, text: &[u8]) -> Option<NameId> {
        self.known.get(text).copied().map(NameId)
    }

    #[must_use]
    pub fn name_text(&self, id: NameId) -> &[u8] {
        self.names.get(at(id.0)).map_or(&[], |n| n)
    }

    // --- strings ---

    /// A new string of `len` zeros.
    ///
    /// # Errors
    /// [`Error::LimitCheck`] or [`Error::Memory`].
    pub fn new_string(&mut self, len: u32, global: bool) -> Result<Part, Error> {
        if len > LONGEST {
            return Err(Error::LimitCheck);
        }
        self.charge(len / 16);
        let bytes = &mut self.block_mut(global).bytes;
        let start = bytes.len();
        let end = start.checked_add(at(len)).filter(|end| *end <= bytes.capacity());
        bytes.resize(end.ok_or(Error::Memory)?, 0);
        Ok(Part { start: length(start), len, global })
    }

    /// A new string that says `text`.
    ///
    /// # Errors
    /// As [`Memory::new_string`].
    pub fn string(&mut self, text: &[u8], global: bool) -> Result<Part, Error> {
        let part =
            self.new_string(u32::try_from(text.len()).map_err(|_e| Error::LimitCheck)?, global)?;
        for (to, from) in self.bytes_mut(part).iter_mut().zip(text) {
            *to = *from;
        }
        Ok(part)
    }

    /// Units of work since this was last asked.
    pub(crate) fn take_work(&mut self) -> u64 {
        std::mem::take(&mut self.work).saturating_add(self.read.take())
    }

    fn count_read(&self, units: u32) {
        self.read.set(self.read.get().saturating_add(u64::from(units)));
    }

    /// What the string says. All of it counts as read, for whoever has it goes through it: who wants less asks for a part.
    #[must_use]
    pub fn bytes(&self, part: Part) -> &[u8] {
        self.count_read(part.len / 4);
        let end = part.start.saturating_add(part.len);
        self.block(part.global).bytes.get(at(part.start)..at(end)).unwrap_or_default()
    }

    /// The same, to be written. (What a string says is not undone by `restore`, unless the string goes.)
    pub fn bytes_mut(&mut self, part: Part) -> &mut [u8] {
        self.count_read(part.len / 4);
        let end = part.start.saturating_add(part.len);
        self.block_mut(part.global).bytes.get_mut(at(part.start)..at(end)).unwrap_or_default()
    }

    // --- arrays ---

    /// A new array of `len` nulls.
    ///
    /// # Errors
    /// [`Error::LimitCheck`] or [`Error::Memory`].
    pub fn new_array(&mut self, len: u32, global: bool) -> Result<Part, Error> {
        if len > LONGEST {
            return Err(Error::LimitCheck);
        }
        self.charge(len / 2);
        let start = self.block_mut(global).cells(at(len))?;
        Ok(Part { start, len, global })
    }

    /// A new array of `items`.
    ///
    /// # Errors
    /// As [`Memory::new_array`], and [`Error::InvalidAccess`] for a local item in a global array.
    pub fn array(&mut self, items: &[Object], global: bool) -> Result<Part, Error> {
        if global && items.iter().any(|o| o.is_local()) {
            return Err(Error::InvalidAccess);
        }
        let part =
            self.new_array(u32::try_from(items.len()).map_err(|_e| Error::LimitCheck)?, global)?;
        let cells = self.block_mut(global).cells.get_mut(at(part.start)..).unwrap_or_default();
        for (to, from) in cells.iter_mut().zip(items) {
            *to = *from;
        }
        Ok(part)
    }

    /// The items of the array; they count as [`Memory::bytes`] do.
    #[must_use]
    pub fn items(&self, part: Part) -> &[Object] {
        self.count_read(part.len.saturating_mul(2));
        let end = part.start.saturating_add(part.len);
        self.block(part.global).cells.get(at(part.start)..at(end)).unwrap_or_default()
    }

    /// Item `index`, counted from 0.
    #[must_use]
    pub fn item(&self, part: Part, index: u32) -> Option<Object> {
        let place = part.start.checked_add(index).filter(|_| index < part.len)?;
        self.block(part.global).cells.get(at(place)).copied()
    }

    /// Puts `value` in place of item `index`.
    ///
    /// # Errors
    /// [`Error::RangeCheck`] past its end, [`Error::InvalidAccess`] for a local value in global memory, and
    /// [`Error::Memory`] if the change cannot be noted.
    pub fn set_item(&mut self, part: Part, index: u32, value: Object) -> Result<(), Error> {
        let place = part.start.checked_add(index).filter(|_| index < part.len);
        self.set_cell(part.global, place.ok_or(Error::RangeCheck)?, value)
    }

    fn set_cell(&mut self, global: bool, place: u32, value: Object) -> Result<(), Error> {
        if global && !self.is_founding && value.is_local() {
            return Err(Error::InvalidAccess);
        }
        if !global {
            self.log_cell(place)?;
        }
        *self.block_mut(global).cells.get_mut(at(place)).ok_or(Error::RangeCheck)? = value;
        Ok(())
    }

    /// Notes what local cell `place` holds, if it is older than the last `save` and not noted since.
    fn log_cell(&mut self, place: u32) -> Result<(), Error> {
        if self.saves.last().is_none_or(|save| at(place) >= save.cells) {
            return Ok(());
        }
        let (word, bit) = (at(place / 64), 1u64.wrapping_shl(place));
        let word = self.logged.get_mut(word).ok_or(Error::Memory)?;
        if *word & bit == 0 {
            let old = self.local.cells.get(at(place)).copied().ok_or(Error::RangeCheck)?;
            if self.journal.len() >= self.journal.capacity() {
                return Err(Error::Memory);
            }
            *word |= bit;
            self.journal.push(Change::Cell { at: place, old });
        }
        Ok(())
    }

    // --- dictionaries ---

    /// A new dictionary for `max` entries, which it takes room for as they come.
    ///
    /// # Errors
    /// [`Error::LimitCheck`] or [`Error::Memory`].
    pub fn new_dict(&mut self, max: u32, global: bool) -> Result<DictId, Error> {
        if max > LONGEST / 4 {
            return Err(Error::LimitCheck);
        }
        let generation = self.generation;
        let dicts = &mut self.block_mut(global).dicts;
        if dicts.len() >= dicts.capacity() {
            return Err(Error::Memory);
        }
        let id = DictId { at: length(dicts.len()), global };
        let access = Access::Unlimited;
        dicts.push(Header {
            start: 0,
            slots: 0,
            used: 0,
            taken: 0,
            max,
            access,
            logged: generation,
        });
        Ok(id)
    }

    /// How many entries it has.
    #[must_use]
    pub fn dict_len(&self, id: DictId) -> u32 {
        self.block(id.global).header(id.at).map_or(0, |h| h.used)
    }

    /// How many it was made for, or has if that is more.
    #[must_use]
    pub fn dict_max(&self, id: DictId) -> u32 {
        self.block(id.global).header(id.at).map_or(0, |h| h.max.max(h.used))
    }

    #[must_use]
    pub fn dict_access(&self, id: DictId) -> Access {
        self.block(id.global).header(id.at).map_or(Access::None, |h| h.access)
    }

    /// # Errors
    /// [`Error::Memory`] if the change cannot be noted.
    pub fn set_dict_access(&mut self, id: DictId, to: Access) -> Result<(), Error> {
        self.change_dict(id, |h| h.access = to)
    }

    fn find(&mut self, id: DictId, key: Object) -> Option<Found> {
        let (found, probes) = self.search(id, key)?;
        self.work = self.work.saturating_add(u64::from(probes));
        Some(found)
    }

    /// The same without counting; and how many slots it took.
    fn search(&self, id: DictId, key: Object) -> Option<(Found, u32)> {
        let block = if id.global { &self.global } else { &self.local };
        let header = block.header(id.at)?;
        let last = header.slots.checked_sub(1);
        let Some(last) = last else { return Some((Found::Full, 1)) };
        let mut slot = hash(key) & last;
        let mut free = None;
        for probe in 1..=header.slots {
            let (here, _) = block.slot(header, slot)?;
            let found = match here {
                Object::Null => {
                    let (slot, given_up) = free.map_or((slot, false), |slot| (slot, true));
                    Some(Found::Free { slot, given_up })
                }
                Object::Mark => {
                    free = free.or(Some(slot));
                    None
                }
                here => same_key(here, key).then_some(Found::Here(slot)),
            };
            if let Some(found) = found {
                return Some((found, probe));
            }
            slot = slot.wrapping_add(1) & last;
        }
        let found = free.map_or(Found::Full, |slot| Found::Free { slot, given_up: true });
        Some((found, header.slots))
    }

    /// The value of `key`.
    pub fn get(&mut self, id: DictId, key: Object) -> Option<Object> {
        let Found::Here(slot) = self.find(id, key)? else { return None };
        let block = self.block(id.global);
        block.slot(block.header(id.at)?, slot).map(|(_, value)| value)
    }

    /// The value of `key`, for one who pays for looking by other means.
    #[must_use]
    pub fn peek(&self, id: DictId, key: Object) -> Option<Object> {
        let (Found::Here(slot), _) = self.search(id, key)? else { return None };
        let block = self.block(id.global);
        block.slot(block.header(id.at)?, slot).map(|(_, value)| value)
    }

    /// Whatever stands in slot `slot`: `None` past the last one, and `Some(None)` for one without an entry.
    #[must_use]
    pub fn entry(&self, id: DictId, slot: u32) -> Option<Option<(Object, Object)>> {
        let block = self.block(id.global);
        let header = block.header(id.at).filter(|h| slot < h.slots)?;
        let (key, value) = block.slot(header, slot)?;
        Some((!matches!(key, Object::Null | Object::Mark)).then_some((key, value)))
    }

    /// Sets the value of `key`.
    ///
    /// # Errors
    /// [`Error::InvalidAccess`] for something local in a global dictionary, [`Error::Memory`] or
    /// [`Error::LimitCheck`] if there is no room.
    pub fn put(&mut self, id: DictId, key: Object, value: Object) -> Result<(), Error> {
        if id.global && !self.is_founding && (key.is_local() || value.is_local()) {
            return Err(Error::InvalidAccess);
        }
        let (slot, new, given_up) = match self.find(id, key).ok_or(Error::TypeCheck)? {
            Found::Here(slot) => (slot, false, false),
            Found::Free { slot, given_up } if given_up || self.has_room(id) => {
                (slot, true, given_up)
            }
            Found::Free { .. } | Found::Full => {
                self.grow(id)?;
                match self.find(id, key).ok_or(Error::TypeCheck)? {
                    Found::Free { slot, given_up } => (slot, true, given_up),
                    Found::Here(slot) => (slot, false, false),
                    Found::Full => return Err(Error::Memory),
                }
            }
        };
        let start = self.block(id.global).header(id.at).ok_or(Error::TypeCheck)?.start;
        let place = start.saturating_add(slot.saturating_mul(2));
        if new {
            self.change_dict(id, |h| {
                h.used = h.used.saturating_add(1);
                h.taken = h.taken.saturating_add(u32::from(!given_up));
            })?;
            self.set_cell(id.global, place, key.with_exec(false))?;
        }
        self.set_cell(id.global, place.saturating_add(1), value)
    }

    /// Takes `key` out; whether it was there.
    ///
    /// # Errors
    /// [`Error::Memory`] if the change cannot be noted.
    pub fn remove(&mut self, id: DictId, key: Object) -> Result<bool, Error> {
        let Some(Found::Here(slot)) = self.find(id, key) else { return Ok(false) };
        let start = self.block(id.global).header(id.at).ok_or(Error::TypeCheck)?.start;
        let place = start.saturating_add(slot.saturating_mul(2));
        self.set_cell(id.global, place, Object::Mark)?;
        self.set_cell(id.global, place.saturating_add(1), Object::Null)?;
        self.change_dict(id, |h| h.used = h.used.saturating_sub(1))?;
        Ok(true)
    }

    /// Whether another slot may be taken: a quarter stays free, so that a search ends soon.
    fn has_room(&self, id: DictId) -> bool {
        let header = self.block(id.global).header(id.at);
        header.is_some_and(|h| h.taken < h.slots.saturating_sub(h.slots / 4))
    }

    fn change_dict(&mut self, id: DictId, change: impl FnOnce(&mut Header)) -> Result<(), Error> {
        let generation = self.generation;
        let is_old = !id.global && self.saves.last().is_some_and(|save| at(id.at) < save.dicts);
        let header = *self.block(id.global).header(id.at).ok_or(Error::TypeCheck)?;
        if is_old && header.logged != generation {
            if self.journal.len() >= self.journal.capacity() {
                return Err(Error::Memory);
            }
            self.journal.push(Change::Dict { at: id.at, old: header });
        }
        if let Some(header) = self.block_mut(id.global).dicts.get_mut(at(id.at)) {
            change(header);
            header.logged = generation;
        }
        Ok(())
    }

    /// Moves the entries to more slots: twice as many as there are entries, or more.
    fn grow(&mut self, id: DictId) -> Result<(), Error> {
        let old = *self.block(id.global).header(id.at).ok_or(Error::TypeCheck)?;
        // Room at once for what was asked for, within reason: most dictionaries are filled.
        let wanted = old.used.saturating_add(1).max(old.max.min(AHEAD / 2)).saturating_mul(2);
        let slots =
            wanted.max(FEWEST_SLOTS).checked_next_power_of_two().ok_or(Error::LimitCheck)?;
        if slots > LONGEST {
            return Err(Error::LimitCheck);
        }
        self.charge(slots);
        let start = self.block_mut(id.global).cells(at(slots.saturating_mul(2)))?;
        self.change_dict(id, |h| {
            h.start = start;
            h.slots = slots;
            h.used = 0;
            h.taken = 0;
        })?;
        for slot in 0..old.slots {
            let entry = self.block(id.global).slot(&old, slot);
            let Some((key, value)) = entry else { break };
            if !matches!(key, Object::Null | Object::Mark) {
                self.put(id, key, value)?;
            }
        }
        Ok(())
    }

    // --- save and restore ---

    /// Notes how things are.
    ///
    /// # Errors
    /// [`Error::LimitCheck`] for too many in one another.
    pub fn save(&mut self) -> Result<u32, Error> {
        if self.saves.len() >= MAX_SAVES {
            return Err(Error::LimitCheck);
        }
        self.last_save = self.last_save.checked_add(1).ok_or(Error::LimitCheck)?;
        let words = self.local.cells.len().div_ceil(64);
        if self.logged.len() < words {
            let more = words.saturating_sub(self.logged.len());
            self.logged.try_reserve(more).map_err(|_e| Error::Memory)?;
        }
        self.saves.push(Saved {
            number: self.last_save,
            bytes: self.local.bytes.len(),
            cells: self.local.cells.len(),
            dicts: self.local.dicts.len(),
            journal: self.journal.len(),
        });
        self.forget_logged(words);
        Ok(self.last_save)
    }

    /// Begins a generation: nothing has been noted in it.
    fn forget_logged(&mut self, words: usize) {
        self.generation = self.generation.wrapping_add(1);
        self.logged.clear();
        self.logged.resize(words, 0);
        self.charge(length(words));
    }

    /// Whether `save` can still be restored.
    #[must_use]
    pub fn is_saved(&self, save: u32) -> bool {
        self.saves.iter().any(|s| s.number == save)
    }

    /// Whether `object` lies in what a restore of `save` cuts off.
    #[must_use]
    pub fn is_newer(&self, object: Object, save: u32) -> bool {
        let Some(saved) = self.saves.iter().find(|s| s.number == save) else { return false };
        match object {
            Object::String { part, .. } => {
                !part.global && part.len > 0 && at(part.start) >= saved.bytes
            }
            Object::Array { part, .. } => {
                !part.global && part.len > 0 && at(part.start) >= saved.cells
            }
            Object::Dict { id, .. } => !id.global && at(id.at) >= saved.dicts,
            Object::Save(other) => other > save,
            Object::Null
            | Object::Mark
            | Object::Bool(_)
            | Object::Int(_)
            | Object::Real(_)
            | Object::Name { .. }
            | Object::Operator(_)
            | Object::File { .. }
            // The graphics know which of these are newer.
            | Object::State(_)
            | Object::Font(_) => false,
        }
    }

    /// Puts local memory back as it was at `save`.
    ///
    /// # Errors
    /// [`Error::InvalidRestore`] if that was restored already, or an older one.
    pub fn restore(&mut self, save: u32) -> Result<(), Error> {
        let place =
            self.saves.iter().position(|s| s.number == save).ok_or(Error::InvalidRestore)?;
        let saved = *self.saves.get(place).ok_or(Error::InvalidRestore)?;
        self.charge(length(self.journal.len().saturating_sub(saved.journal)));
        while self.journal.len() > saved.journal {
            match self.journal.pop() {
                Some(Change::Cell { at: place, old }) => {
                    if let Some(cell) = self.local.cells.get_mut(at(place)) {
                        *cell = old;
                    }
                }
                Some(Change::Dict { at: place, old }) => {
                    if let Some(header) = self.local.dicts.get_mut(at(place)) {
                        *header = old;
                    }
                }
                None => break,
            }
        }
        self.local.bytes.truncate(saved.bytes);
        self.local.cells.truncate(saved.cells);
        self.local.dicts.truncate(saved.dicts);
        self.saves.truncate(place);
        self.forget_logged(saved.cells.div_ceil(64));
        Ok(())
    }
}
