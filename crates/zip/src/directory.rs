//! The end of a zip file: the records that say where the directory is, and the directory
//! (APPNOTE 4.3.12 to 4.3.16).

use crate::{Error, MAX_ENTRIES, MAX_NAME, Meter, Method, Rules};
use mainsheet_bytes::Reader;

/// Bytes of the end record, without a comment.
const END_LEN: usize = 22;
/// Bytes of the record that says where the 64-bit end record is.
const LOCATOR_LEN: usize = 20;
/// Bytes of the 64-bit end record, without what may be added to it.
const END64_LEN: usize = 56;
/// What a field of 16 or 32 bits holds if the number is in the 64-bit form.
const IN_64_16: u64 = 0xFFFF;
pub(crate) const IN_64_32: u64 = 0xFFFF_FFFF;
/// Units of work for an entry of the directory, besides its name: both its headers, and its share of
/// putting the entries in order.
const ENTRY_WORK: u64 = 400;

fn refused<T>(rule: &'static str) -> Result<T, Error> {
    Err(Error::Refused(rule))
}

pub(crate) fn u64_le(r: &mut Reader<'_>) -> Result<u64, mainsheet_bytes::Error> {
    Ok(u64::from_le_bytes(r.array::<8>()?))
}

/// Where the directory is, by all the records that say it.
pub(crate) struct Directory {
    start: usize,
    end: usize,
    count: usize,
}

/// What an end record says: this disk, the directory's disk, entries here, entries in all, the directory's
/// size and place.
struct End {
    disks: [u64; 2],
    counts: [u64; 2],
    size: u64,
    start: u64,
}

fn short_end(data: &[u8]) -> Option<(usize, End)> {
    let at = data.len().checked_sub(END_LEN)?;
    let mut r = Reader::new(data.get(at..)?);
    if r.array::<4>().ok()? != *b"PK\x05\x06" {
        return None;
    }
    let mut small = || r.u16_le().map(u64::from).ok();
    let (disks, counts) = ([small()?, small()?], [small()?, small()?]);
    let (size, start) = (u64::from(r.u32_le().ok()?), u64::from(r.u32_le().ok()?));
    // The length of a comment, of which there is none.
    (r.u16_le().ok()? == 0).then_some((at, End { disks, counts, size, start }))
}

/// The 64-bit end record, if the 20 bytes before `end` point to one: where it begins, and what it says.
fn long_end(data: &[u8], end: usize) -> Result<Option<(usize, End)>, Error> {
    let Some(locator) = end.checked_sub(LOCATOR_LEN).and_then(|at| data.get(at..end)) else {
        return Ok(None);
    };
    let Some(locator) = locator.strip_prefix(b"PK\x06\x07") else { return Ok(None) };
    let wrong = |_e| Error::Refused("the 64-bit end record is not where it is said to be");
    let mut r = Reader::new(locator);
    let disk = r.u32_le().map_err(wrong)?;
    let start = u64_le(&mut r).map_err(wrong)?;
    if disk != 0 || r.u32_le().map_err(wrong)? != 1 {
        return refused("more than one disk");
    }
    // It must reach exactly to the record that points to it.
    let at = end.saturating_sub(LOCATOR_LEN).checked_sub(END64_LEN);
    let at = at.filter(|&at| u64::try_from(at) == Ok(start));
    let record = at.and_then(|at| data.get(at..)).and_then(|rest| rest.get(..END64_LEN));
    let Some((at, record)) = at.zip(record.and_then(|r| r.strip_prefix(b"PK\x06\x06"))) else {
        return refused("the 64-bit end record is not where it is said to be");
    };
    let mut r = Reader::new(record);
    // Its length after this field; then two versions, which say nothing about the content.
    if u64_le(&mut r).map_err(wrong)? != 44 {
        return refused("the 64-bit end record has more in it");
    }
    r.skip(4).map_err(wrong)?;
    let disks = [r.u32_le().map_err(wrong)?.into(), r.u32_le().map_err(wrong)?.into()];
    let mut next = || u64_le(&mut r).map_err(wrong);
    let (counts, size, start) = ([next()?, next()?], next()?, next()?);
    Ok(Some((at, End { disks, counts, size, start })))
}

impl Directory {
    /// Finds the directory by the records at the very end of `data`.
    pub(crate) fn find(data: &[u8]) -> Result<Self, Error> {
        let Some((mut end, mut said)) = short_end(data) else {
            return refused("the end record is not the last thing in the file, or has a comment");
        };
        if let Some((at, long)) = long_end(data, end)? {
            let agree = |short: u64, long: u64, see_long| short == see_long || short == long;
            let all = agree(said.size, long.size, IN_64_32)
                && agree(said.start, long.start, IN_64_32)
                && said.counts.iter().zip(long.counts).all(|(&s, l)| agree(s, l, IN_64_16))
                && said.disks.iter().zip(long.disks).all(|(&s, l)| agree(s, l, IN_64_16));
            if !all {
                return refused("the two end records disagree");
            }
            (end, said) = (at, long);
        }
        let [here, in_all] = said.counts;
        if said.disks != [0, 0] || here != in_all {
            return refused("more than one disk");
        }
        let count = usize::try_from(in_all).unwrap_or(usize::MAX);
        if count > MAX_ENTRIES {
            return Err(Error::Limit("the number of entries"));
        }
        let start = usize::try_from(said.start).ok();
        let size = usize::try_from(said.size).ok();
        match start.zip(size).and_then(|(start, size)| Some((start, start.checked_add(size)?))) {
            Some((start, reaches)) if reaches == end => Ok(Self { start, end, count }),
            _ => refused("the directory does not reach to its end record"),
        }
    }

    pub(crate) fn start(&self) -> usize {
        self.start
    }

    /// Reads the directory, which must fill its place exactly.
    pub(crate) fn entries<'a>(
        &self,
        data: &'a [u8],
        rules: Rules,
        meter: &mut Meter,
    ) -> Result<Vec<Listed<'a>>, Error> {
        // (Its place was found to be within the data.)
        let mut r = Reader::new(data.get(self.start..self.end).unwrap_or_default());
        meter.spend_for(self.count, ENTRY_WORK)?;
        // So many cannot be there: refused before memory is taken for them.
        if self.count > r.remaining() / LISTED_LEN {
            return refused("the directory holds fewer entries than it says");
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.count).map_err(|_e| Error::OutOfMemory)?;
        for _ in 0..self.count {
            let entry = Listed::read(&mut r, rules)
                .map_err(|_e| Error::Refused("the directory holds fewer entries than it says"))??;
            entries.push(entry);
        }
        if !r.is_at_end() {
            return refused("the directory holds more than its entries");
        }
        Ok(entries)
    }
}

/// Bytes of a directory's entry, without its name and extra fields.
const LISTED_LEN: usize = 46;

/// An entry as the directory has it.
pub(crate) struct Listed<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) flags: u16,
    pub(crate) method: Method,
    pub(crate) crc: u32,
    pub(crate) packed: u64,
    pub(crate) size: u64,
    /// Where its own header is.
    pub(crate) at: u64,
}

/// Flags that may be set: the sizes follow the data (3), the name is UTF-8 (11), and how hard the
/// compression tried (1 and 2), which says nothing about the content. Not among them: encryption, patches.
const FLAGS: u16 = SIZES_FOLLOW | 1 << 11 | 1 << 1 | 1 << 2;
pub(crate) const SIZES_FOLLOW: u16 = 1 << 3;

/// What a method's number stands for (APPNOTE 4.4.5).
fn method(number: u16) -> Result<Method, Error> {
    match number {
        0 => Ok(Method::Stored),
        8 => Ok(Method::Deflated),
        _ => refused("a compression other than deflate"),
    }
}

/// The newest version of the format that an entry may need: 4.5, which brought 64-bit sizes. Later ones brought other
/// compressions and encryption.
const NEWEST: u16 = 45;

/// Whether what an entry's attributes say of its kind is what its name says: a file, or a folder if that is what it is.
/// Some readers go by these, and would make it a link or an empty folder.
fn is_plain(attributes: u32, is_folder: bool) -> bool {
    // MS-DOS: a volume's label, and a folder.
    let (label, folder) = (0x08, 0x10);
    if attributes & label != 0 || (attributes & folder != 0 && !is_folder) {
        return false;
    }
    // Unix: the kind of file, in the highest four of 32 bits.
    match attributes >> 28 {
        0 => true,
        0x8 => !is_folder,
        0x4 => is_folder,
        _ => false,
    }
}

impl<'a> Listed<'a> {
    /// One entry of the directory: the outer error is that of the data's end.
    fn read(
        r: &mut Reader<'a>,
        rules: Rules,
    ) -> Result<Result<Self, Error>, mainsheet_bytes::Error> {
        if r.array::<4>()? != *b"PK\x01\x02" {
            return Ok(refused("something other than an entry in the directory"));
        }
        // The version that made it says nothing; one that is needed and is not known would make others leave it out.
        r.skip(2)?;
        let version = r.u16_le()?;
        let (flags, number) = (r.u16_le()?, r.u16_le()?);
        // When it was made.
        r.skip(4)?;
        let crc = r.u32_le()?;
        let (packed, size) = (u64::from(r.u32_le()?), u64::from(r.u32_le()?));
        let name_len = usize::from(r.u16_le()?);
        let extra_len = usize::from(r.u16_le()?);
        let (comment, disk) = (r.u16_le()?, r.u16_le()?);
        // Attributes: whether it is text, which says nothing; and what kind of thing it is where it was made.
        r.skip(2)?;
        let kind = r.u32_le()?;
        let at = u64::from(r.u32_le()?);
        let name = r.take(name_len)?;
        let extra = r.take(extra_len)?;
        Ok((|| {
            if comment != 0 {
                return refused("a comment on an entry");
            }
            if disk != 0 {
                return refused("more than one disk");
            }
            if flags & !FLAGS != 0 {
                return refused("a flag that is not known, or encryption");
            }
            if version > NEWEST {
                return refused("an entry that needs what is not known");
            }
            if !is_plain(kind, name.ends_with(b"/")) {
                return refused("an entry that is another kind of thing than its name says");
            }
            if name_len > MAX_NAME {
                return Err(Error::Limit("the length of a name"));
            }
            let [size, packed, at] = crate::local::in_64(extra, (rules, name), [size, packed, at])?;
            Ok(Self { name, flags, method: method(number)?, crc, packed, size, at })
        })())
    }
}

/// [`method`], for the header beside the data.
pub(crate) fn method_of(number: u16) -> Result<Method, Error> {
    method(number)
}
