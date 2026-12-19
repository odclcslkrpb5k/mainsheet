//! Sealed memory files: how a document crosses from the viewer to the render helper
//! (docs/plan.md §5). The viewer writes the bytes and seals them against any change before the
//! helper sees the descriptor; the helper refuses to map one that is not sealed.

use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};

use crate::sys::{self, Errno, Mapping};

// `memfd_create` flags from `<linux/memfd.h>`, and seals from `<linux/fcntl.h>`.
const MFD_CLOEXEC: u32 = 0x1;
const MFD_ALLOW_SEALING: u32 = 0x2;
pub const F_SEAL_SEAL: usize = 0x1;
pub const F_SEAL_SHRINK: usize = 0x2;
pub const F_SEAL_GROW: usize = 0x4;
pub const F_SEAL_WRITE: usize = 0x8;

/// The seals a document must carry: no writes, no size change, and no further seal changes.
pub const DOCUMENT_SEALS: usize = F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL;

/// Why a sealed document could not be made or mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A syscall failed.
    Sys(Errno),
    /// The descriptor lacks some of [`DOCUMENT_SEALS`]; `present` is what it has.
    NotSealed { present: usize },
    /// The document is empty; there is nothing to map.
    Empty,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sys(e) => write!(f, "{e}"),
            Self::NotSealed { present } => {
                write!(
                    f,
                    "the document is not sealed (seals {present:#x}, need {DOCUMENT_SEALS:#x})"
                )
            }
            Self::Empty => f.write_str("the document is empty"),
        }
    }
}

impl std::error::Error for Error {}

impl From<Errno> for Error {
    fn from(e: Errno) -> Self {
        Self::Sys(e)
    }
}

/// Copies `bytes` into a new memfd and seals it with [`DOCUMENT_SEALS`]. The seals are added after
/// the last write and before anyone maps it: `F_SEAL_WRITE` fails while a writable shared mapping
/// exists.
///
/// # Errors
/// [`Error::Sys`] if a syscall fails.
pub fn create_sealed(name: &[u8], bytes: &[u8]) -> Result<OwnedFd, Error> {
    let fd = sys::owned(sys::memfd_create(name, MFD_CLOEXEC | MFD_ALLOW_SEALING)?);
    let raw = fd.as_raw_fd();
    sys::ftruncate(raw, bytes.len())?;
    let mut written = 0usize;
    while let Some(rest) = bytes.get(written..).filter(|r| !r.is_empty()) {
        // pwrite is not wrapped; the fresh memfd's offset starts at 0 and only this loop moves it.
        let n = sys::write(raw, rest)?;
        if n == 0 {
            return Err(Error::Sys(Errno::EINVAL));
        }
        written = written.checked_add(n).ok_or(Error::Sys(Errno::EINVAL))?;
    }
    sys::add_seals(raw, DOCUMENT_SEALS)?;
    Ok(fd)
}

/// The seals on `fd`.
///
/// # Errors
/// [`Error::Sys`] if `fd` is not a memfd that allows sealing.
pub fn seals(fd: BorrowedFd<'_>) -> Result<usize, Error> {
    Ok(sys::get_seals(fd.as_raw_fd())?)
}

/// A document mapped read-only from a sealed memfd. Its bytes cannot change while it lives.
#[derive(Debug)]
pub struct SealedDocument {
    mapping: Mapping,
}

impl SealedDocument {
    /// Maps `fd` read-only, after checking it carries every one of [`DOCUMENT_SEALS`].
    ///
    /// # Errors
    /// [`Error::NotSealed`] if a seal is missing, [`Error::Empty`] for no bytes, [`Error::Sys`]
    /// if a syscall fails.
    pub fn map(fd: BorrowedFd<'_>) -> Result<Self, Error> {
        let present = seals(fd)?;
        if present & DOCUMENT_SEALS != DOCUMENT_SEALS {
            return Err(Error::NotSealed { present });
        }
        let len = sys::size_by_seek(fd.as_raw_fd())?;
        if len == 0 {
            return Err(Error::Empty);
        }
        let mapping = sys::mmap(len, sys::PROT_READ, sys::MAP_SHARED, fd.as_raw_fd())?;
        Ok(Self { mapping })
    }

    /// The document's bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        sys::sealed_bytes(&self.mapping)
    }
}
