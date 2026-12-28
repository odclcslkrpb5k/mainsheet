#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! Zip files, for the formats that are kept in them (docs/plan-xps.md §5).
//!
//! The format says most things twice and leaves room between them, and readers that choose
//! differently see different files in one. This one chooses nothing: **every byte is accounted for**,
//! and a file that says a thing in two ways is refused. Entries stand one beside the other from the
//! first byte to the directory; the directory, and the records that end it, reach to the last.
//!
//! [`Archive::open`] checks all that without unpacking anything; [`Archive::read`] unpacks an entry
//! and checks its size and checksum. All work is charged to the caller's meter before it is done.

mod directory;
mod local;
mod names;

use std::cmp::Ordering;
use std::fmt;

/// The most entries of a file. The largest ordinary file seen has 1,147; this many cost 15 MB.
pub const MAX_ENTRIES: usize = 1 << 18;
/// The longest name of an entry, in bytes. The longest seen has some 100.
pub const MAX_NAME: usize = 1024;

/// Why a file, or an entry of it, is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It does not begin as a zip file does.
    NotAZip,
    /// It breaks the rule named: it says two things, or leaves room for another.
    Refused(&'static str),
    /// An entry's data is not what the directory says.
    Damaged(&'static str),
    /// More of something than the limits allow.
    Limit(&'static str),
    /// More work than the caller allows.
    WorkLimit,
    /// Memory could not be reserved.
    OutOfMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAZip => f.write_str("not a zip file"),
            Self::Refused(rule) => write!(f, "refused: {rule}"),
            Self::Damaged(what) => write!(f, "a damaged entry: {what}"),
            Self::Limit(what) => write!(f, "over the limit: {what}"),
            Self::WorkLimit => f.write_str("the file takes too much work"),
            Self::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}

/// What the caller allows, in units of about a nanosecond, and what was used of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meter {
    left: u64,
    used: u64,
}

impl Meter {
    #[must_use]
    pub fn new(allowed: u64) -> Self {
        Self { left: allowed, used: 0 }
    }

    /// What was charged so far, errors included.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.used
    }

    /// What is left to use.
    #[must_use]
    pub fn left(&self) -> u64 {
        self.left
    }

    /// Charges `units`, before the work is done.
    ///
    /// # Errors
    /// [`Error::WorkLimit`] if so many are not left; then none are.
    pub fn spend(&mut self, units: u64) -> Result<(), Error> {
        let Some(left) = self.left.checked_sub(units) else {
            self.used = self.used.saturating_add(self.left);
            self.left = 0;
            return Err(Error::WorkLimit);
        };
        self.left = left;
        self.used = self.used.saturating_add(units);
        Ok(())
    }

    /// [`Meter::spend`], `each` for so many.
    fn spend_for(&mut self, count: usize, each: u64) -> Result<(), Error> {
        self.spend(u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(each))
    }
}

/// Whose rules a file is held to, where those of the formats kept in zip files differ: what a name may be, and which
/// extra fields are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rules {
    /// The packages of XPS (ECMA-376 part 2): names are visible ASCII, and `%XX` in one stands for the character.
    Opc,
    /// The containers of EPUB (EPUB 3.3 §4): names are UTF-8, whether marked as such or not, and `%XX` is just that.
    Epub,
}

/// How an entry's data is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Stored,
    Deflated,
}

/// One entry, as both its headers have it.
#[derive(Debug, Clone, Copy)]
pub struct Entry<'a> {
    name: &'a [u8],
    packed: &'a [u8],
    size: usize,
    crc: u32,
    method: Method,
}

impl<'a> Entry<'a> {
    /// Its name as written: visible ASCII and spaces, or by the rules of EPUB any UTF-8 without control characters, in
    /// parts between `/` that are neither empty nor `.` nor `..`; a folder's ends with `/`.
    #[must_use]
    pub fn name(&self) -> &'a [u8] {
        self.name
    }

    /// How many bytes it unpacks to.
    #[must_use]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether it is a folder, which holds nothing.
    #[must_use]
    pub fn is_folder(&self) -> bool {
        self.name.ends_with(b"/")
    }
}

/// A zip file whose whole layout has been checked.
#[derive(Debug)]
pub struct Archive<'a> {
    /// In the order of [`names::order`].
    entries: Vec<Entry<'a>>,
    rules: Rules,
}

impl<'a> Archive<'a> {
    /// Checks the layout of the whole of `data`: both headers of every entry, that nothing lies between
    /// or behind them, and the names. Nothing is unpacked.
    ///
    /// Names that differ only in capitals are one, but by the rules of EPUB only in those of ASCII: of the others, and of
    /// accents that may be written in two ways, the caller knows more.
    ///
    /// # Errors
    /// Any [`Error`] but [`Error::Damaged`].
    pub fn open(data: &'a [u8], rules: Rules, meter: &mut Meter) -> Result<Self, Error> {
        if !data.starts_with(local::MAGIC) {
            return Err(Error::NotAZip);
        }
        let directory = directory::Directory::find(data)?;
        let mut listed = directory.entries(data, rules, meter)?;
        let mut entries = local::check(data, directory.start(), &mut listed, rules, meter)?;
        drop(listed);
        names::sort_and_check(&mut entries, rules, meter)?;
        Ok(Self { entries, rules })
    }

    /// All entries, folders too, in the order of their names.
    #[must_use]
    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }

    /// The entry of this name, whatever its capitals.
    #[must_use]
    pub fn find(&self, name: &[u8]) -> Option<&Entry<'a>> {
        let at = self
            .entries
            .binary_search_by(|entry| names::order(self.rules, entry.name, name))
            .ok()?;
        self.entries.get(at)
    }

    /// Unpacks an entry of at most `limit` bytes, and checks that it is what the file says: its size, its
    /// checksum, and that nothing lies behind the end of the packed data.
    ///
    /// # Errors
    /// [`Error::Damaged`], [`Error::Limit`], [`Error::WorkLimit`], [`Error::OutOfMemory`].
    pub fn read(entry: &Entry<'_>, limit: usize, meter: &mut Meter) -> Result<Vec<u8>, Error> {
        if entry.size > limit {
            return Err(Error::Limit("the size of an entry"));
        }
        meter.spend(READ_WORK)?;
        meter.spend_for(entry.size, BYTE_WORK)?;
        let data = match entry.method {
            Method::Stored => {
                let mut data = Vec::new();
                data.try_reserve_exact(entry.size).map_err(|_e| Error::OutOfMemory)?;
                data.extend_from_slice(entry.packed);
                data
            }
            Method::Deflated => {
                meter.spend_for(entry.packed.len(), PACKED_WORK)?;
                inflate(entry, meter)?
            }
        };
        if paranoid_inflate::crc32(&[&data]) != entry.crc {
            return Err(Error::Damaged("its checksum is another"));
        }
        Ok(data)
    }
}

/// Units for reading an entry, however small: finding memory for it, and giving it back.
const READ_WORK: u64 = 200;
/// Units for each byte an entry unpacks to: written, and read again for the checksum.
const BYTE_WORK: u64 = 4;
/// Units for each byte of packed data.
const PACKED_WORK: u64 = 4;

/// The most bytes that one packed byte can come to: a match of 258 bytes takes two bits at least (RFC 1951).
const MOST_RATIO: usize = 1032;

fn inflate(entry: &Entry<'_>, meter: &mut Meter) -> Result<Vec<u8>, Error> {
    let how = paranoid_inflate::Raw {
        limit: entry.size,
        // A size that these bytes cannot come to is a lie: no memory is taken for it.
        reserve: entry.size.min(entry.packed.len().saturating_mul(MOST_RATIO)),
        max_work: meter.left(),
    };
    let mut work = 0;
    let (out, used) = paranoid_inflate::inflate_used(entry.packed, how, &mut work);
    // Never more than was left.
    meter.spend(work.min(meter.left()))?;
    match out.problem {
        None if out.data.len() != entry.size => Err(Error::Damaged("its packed data")),
        // The packed data ends where the entry does.
        None if used != entry.packed.len() => {
            Err(Error::Damaged("something lies behind its packed data"))
        }
        None => Ok(out.data),
        Some(paranoid_inflate::Error::WorkLimit) => Err(Error::WorkLimit),
        Some(paranoid_inflate::Error::AllocationFailed) => Err(Error::OutOfMemory),
        Some(_) => Err(Error::Damaged("its packed data")),
    }
}

/// Whether packed data ends with the last of these bytes, and unpacks to no more than so many.
pub(crate) fn fills(packed: &[u8], size: u64, meter: &mut Meter) -> Result<bool, Error> {
    let Ok(size) = usize::try_from(size) else { return Ok(false) };
    let entry = Entry { name: &[], packed, size, crc: 0, method: Method::Deflated };
    meter.spend_for(size, BYTE_WORK)?;
    meter.spend_for(packed.len(), PACKED_WORK)?;
    match inflate(&entry, meter) {
        Ok(_) => Ok(true),
        Err(Error::Damaged(_)) => Ok(false),
        Err(other) => Err(other),
    }
}

/// The order the entries of a package ([`Rules::Opc`]) stand in: capitals are the same as small letters, and `/` comes before all else.
#[must_use]
pub fn compare_names(a: &[u8], b: &[u8]) -> Ordering {
    names::order(Rules::Opc, a, b)
}

/// Whether two names, one behind the other in that order, may both be in one file.
///
/// # Errors
/// [`Error::Refused`] if they are one name, or one is a file's and a folder's.
pub fn may_both_be(before: &[u8], after: &[u8]) -> Result<(), Error> {
    names::may_both_be(Rules::Opc, before, after)
}
