//! The headers beside the data (APPNOTE 4.3.7 to 4.3.9): they must say what the directory says, and
//! stand one behind the other without a gap.

use crate::directory::{IN_64_32, Listed, SIZES_FOLLOW, method_of, u64_le};
use crate::{Entry, Error, Meter, Method, Rules};
use mainsheet_bytes::Reader;

/// What an entry's own header begins with, and so the file.
pub(crate) const MAGIC: &[u8] = b"PK\x03\x04";

fn refused<T>(rule: &'static str) -> Result<T, Error> {
    Err(Error::Refused(rule))
}

/// The kinds of extra field that are allowed (APPNOTE 4.5, 4.6). Only the first is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Extra {
    /// Sizes and places in 64 bits.
    Sizes,
    /// When and by whom: NTFS, "extended timestamp", and the three of Info-ZIP's for Unix.
    Times,
    /// Zeros of Microsoft's, that a part may grow in place.
    Padding,
    /// The name in UTF-8 (Info-ZIP): it must be the same name.
    Name,
    /// A mark of Java's, that has nothing in it.
    Mark,
}

impl Extra {
    fn of(rules: Rules, kind: u16) -> Option<Self> {
        match kind {
            // Known of the programs that books are made with (docs/plan-epub.md §5).
            0x7075 if rules == Rules::Epub => Some(Self::Name),
            0xCAFE if rules == Rules::Epub => Some(Self::Mark),
            0x0001 => Some(Self::Sizes),
            0x000A | 0x5455 | 0x5855 | 0x7855 | 0x7875 => Some(Self::Times),
            0xA220 => Some(Self::Padding),
            _ => None,
        }
    }
}

/// The most bytes of an extra field of times and owners: those of NTFS take 32.
const MAX_TIMES: usize = 64;

/// `fields` with those that hold [`IN_64_32`] read from the 64-bit extra field, in its order: size, packed
/// size, place. That field must hold just those. All extra fields are checked.
pub(crate) fn in_64<const N: usize>(
    extra: &[u8],
    (rules, name): (Rules, &[u8]),
    fields: [u64; N],
) -> Result<[u64; N], Error> {
    let mut r = Reader::new(extra);
    let mut long: Option<Reader<'_>> = None;
    // Kinds seen. (There are 9, and each may stand once.)
    let mut seen = [0u16; 9];
    let mut free = seen.iter_mut();
    while !r.is_at_end() {
        let (Ok(kind), Ok(len)) = (r.u16_le(), r.u16_le()) else {
            return refused("an extra field that is cut short");
        };
        let Ok(body) = r.take(usize::from(len)) else {
            return refused("an extra field that is cut short");
        };
        let Some(known) = Extra::of(rules, kind) else {
            return refused("an extra field of another kind");
        };
        // Those before the first free place are taken; the rest still hold zero, which is no kind.
        let Some(place) = free.next() else { return refused("an extra field given twice") };
        *place = kind;
        match known {
            Extra::Sizes => long = Some(Reader::new(body)),
            Extra::Times if usize::from(len) > MAX_TIMES => {
                return refused("more than times in an extra field for them");
            }
            // Its version, 1, the checksum of the name in the header, and the name.
            Extra::Name => {
                let same =
                    body.strip_prefix(b"\x01").and_then(|rest| rest.split_first_chunk::<4>());
                let crc = paranoid_inflate::crc32(&[name]);
                if !same.is_some_and(|(sum, own)| u32::from_le_bytes(*sum) == crc && own == name) {
                    return refused("an entry with a second name");
                }
            }
            Extra::Mark if !body.is_empty() => {
                return refused("something in an extra field that is only a mark");
            }
            Extra::Times | Extra::Mark => {}
            // Its signature, a number that says how much was meant, and then nothing.
            Extra::Padding => {
                let zeros = body.strip_prefix(&[0x28, 0xA0]).and_then(|rest| rest.get(2..));
                if !zeros.is_some_and(|zeros| zeros.iter().all(|&b| b == 0)) {
                    return refused("something in the padding");
                }
            }
        }
    }
    for (i, kind) in seen.iter().enumerate() {
        if *kind != 0 && seen.iter().skip(i.saturating_add(1)).any(|other| other == kind) {
            return refused("an extra field given twice");
        }
    }
    let Some(mut long) = long else { return Ok(fields) };
    let mut out = fields;
    for field in &mut out {
        if *field == IN_64_32 {
            *field = u64_le(&mut long)
                .map_err(|_e| Error::Refused("a 64-bit field that lacks a number"))?;
        }
    }
    if !long.is_at_end() {
        return refused("a 64-bit field with a number that is not asked for");
    }
    Ok(out)
}

/// An entry's own header.
struct Header<'a> {
    flags: u16,
    method: Method,
    crc: u32,
    packed: u64,
    size: u64,
    name: &'a [u8],
}

impl<'a> Header<'a> {
    /// The outer error is that of the data's end.
    fn read(
        r: &mut Reader<'a>,
        rules: Rules,
    ) -> Result<Result<Self, Error>, mainsheet_bytes::Error> {
        if r.take(MAGIC.len())? != MAGIC {
            return Ok(refused("an entry is not where it is said to be"));
        }
        // The version needed: what is needed shows by itself.
        r.skip(2)?;
        let (flags, number) = (r.u16_le()?, r.u16_le()?);
        // When it was made.
        r.skip(4)?;
        let crc = r.u32_le()?;
        let (packed, size) = (u64::from(r.u32_le()?), u64::from(r.u32_le()?));
        let (name_len, extra_len) = (usize::from(r.u16_le()?), usize::from(r.u16_le()?));
        let name = r.take(name_len)?;
        let extra = r.take(extra_len)?;
        Ok((|| {
            let [size, packed] = in_64(extra, (rules, name), [size, packed])?;
            Ok(Self { flags, method: method_of(number)?, crc, packed, size, name })
        })())
    }
}

/// Whether the bytes between an entry's data and the next entry are the record of its sizes, in one of its
/// four forms: with a signature or without, sizes in 32 bits or 64 (APPNOTE 4.3.9).
fn is_sizes_record(bytes: &[u8], listed: &Listed<'_>) -> bool {
    // By its length alone it is known which form it has to be.
    let (rest, long) = match bytes.len() {
        12 => (Some(bytes), false),
        16 => (bytes.strip_prefix(b"PK\x07\x08"), false),
        20 => (Some(bytes), true),
        24 => (bytes.strip_prefix(b"PK\x07\x08"), true),
        _ => (None, false),
    };
    let read = |rest: &[u8]| {
        let mut r = Reader::new(rest);
        let size = |r: &mut Reader<'_>| {
            if long { u64_le(r).ok() } else { r.u32_le().ok().map(u64::from) }
        };
        Some((r.u32_le().ok()?, size(&mut r)?, size(&mut r)?))
    };
    rest.and_then(read) == Some((listed.crc, listed.packed, listed.size))
}

/// Units of work for each byte of data that is looked through for the beginning of an entry.
const SEARCH_WORK: u64 = 2;

/// Refuses an entry whose data ends before it is said to, with another entry behind that. One who reads the file from its
/// front finds the end of this entry by its data alone, as its sizes come only then, and would find the other.
fn only_one(packed: &[u8], listed: &Listed<'_>, meter: &mut Meter) -> Result<(), Error> {
    meter.spend_for(packed.len(), SEARCH_WORK)?;
    let begins = |at: usize| packed.get(at..).is_some_and(|rest| rest.starts_with(MAGIC));
    let [first, ..] = *MAGIC else { return Ok(()) };
    let mut from = 0usize;
    let mut has_other = false;
    // (Of random data one in four thousand million places looks so.)
    while let Some(next) = packed.get(from..).and_then(|rest| rest.iter().position(|&b| b == first))
    {
        let at = from.saturating_add(next);
        if begins(at) {
            has_other = true;
            break;
        }
        from = at.saturating_add(1);
    }
    if !has_other {
        return Ok(());
    }
    // Data that is not packed says nothing of its end; what is packed does.
    if listed.method == Method::Stored || !crate::fills(packed, listed.size, meter)? {
        return refused("an entry within an entry");
    }
    Ok(())
}

/// Walks the entries in the order of their places, from the first byte to the directory, which begins at
/// `directory`.
pub(crate) fn check<'a>(
    data: &'a [u8],
    directory: usize,
    listed: &mut [Listed<'a>],
    rules: Rules,
    meter: &mut Meter,
) -> Result<Vec<Entry<'a>>, Error> {
    listed.sort_unstable_by_key(|entry| entry.at);
    let mut entries = Vec::new();
    entries.try_reserve_exact(listed.len()).map_err(|_e| Error::OutOfMemory)?;
    let nexts = listed.iter().skip(1).map(|entry| usize::try_from(entry.at).unwrap_or(usize::MAX));
    let mut at = 0usize;
    for (entry, next) in listed.iter().zip(nexts.chain([directory])) {
        if usize::try_from(entry.at) != Ok(at) {
            return refused("a gap before an entry, or two in one place");
        }
        // Up to the next entry, and not a byte of it: no header, name or data can reach into another's.
        let mine = data.get(..directory).and_then(|data| data.get(at..next));
        let Some(mine) = mine else {
            return refused("a gap before an entry, or two in one place");
        };
        entries.push(check_one(mine, entry, rules, meter)?);
        at = next;
    }
    if at != directory {
        return refused("something lies before the directory");
    }
    Ok(entries)
}

/// One entry, which has all of `mine` to itself.
fn check_one<'a>(
    mine: &'a [u8],
    listed: &Listed<'a>,
    rules: Rules,
    meter: &mut Meter,
) -> Result<Entry<'a>, Error> {
    let short = |_e| Error::Refused("an entry reaches into the next, or behind the last");
    let mut r = Reader::new(mine);
    let header = Header::read(&mut r, rules).map_err(short)??;
    // Extra fields and names are read in both places.
    meter.spend_for(r.position(), 1)?;
    if header.name != listed.name || header.flags != listed.flags || header.method != listed.method
    {
        return refused("the two headers of an entry disagree");
    }
    let packed_len = usize::try_from(listed.packed).unwrap_or(usize::MAX);
    let packed = r.take(packed_len).map_err(short)?;
    let said = (u64::from(header.crc), header.packed, header.size);
    let listed_so = (u64::from(listed.crc), listed.packed, listed.size);
    if listed.flags & SIZES_FOLLOW == 0 {
        if said != listed_so {
            return refused("the two headers of an entry disagree");
        }
        if !r.is_at_end() {
            return refused("something lies between two entries");
        }
    } else {
        // Its first header may say nothing yet, but nothing else than the truth.
        let fits = |said: u64, listed: u64| said == 0 || said == listed;
        if !(fits(said.0, listed_so.0) && fits(said.1, listed_so.1) && fits(said.2, listed_so.2)) {
            return refused("the two headers of an entry disagree");
        }
        if !is_sizes_record(r.rest(), listed) {
            return refused("what follows an entry is not the record of its sizes");
        }
        only_one(packed, listed, meter)?;
    }
    let Ok(size) = usize::try_from(listed.size) else {
        return Err(Error::Limit("the size of an entry"));
    };
    if listed.method == Method::Stored && size != packed.len() {
        return refused("an entry that is not packed has two sizes");
    }
    let entry = Entry { name: listed.name, packed, size, crc: listed.crc, method: listed.method };
    // Packed, nothing is these two bytes: a last block of fixed codes, and its end.
    if entry.is_folder() && !(size == 0 && matches!(packed, [] | [3, 0])) {
        return refused("a folder with something in it");
    }
    Ok(entry)
}
