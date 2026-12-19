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

/// The seals a framebuffer must carry: its size is fixed for good, so no process that maps it
/// (the X server above all) can be made to fault by another one truncating it. Writes stay
/// allowed: the helper renders into it.
pub const FRAMEBUFFER_SEALS: usize = F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL;

/// Why a sealed document could not be made or mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A syscall failed.
    Sys(Errno),
    /// The descriptor lacks some of the seals it needs; `present` is what it has.
    NotSealed { present: usize },
    /// The document is empty; there is nothing to map.
    Empty,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sys(e) => write!(f, "{e}"),
            Self::NotSealed { present } => write!(f, "missing seals (has {present:#x})"),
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

/// Makes a framebuffer of `len` bytes: a memfd of that size, sealed with [`FRAMEBUFFER_SEALS`].
/// It is sparse: a page of it takes memory only once something writes there.
///
/// # Errors
/// [`Error::Sys`] if a syscall fails.
pub fn create_framebuffer(name: &[u8], len: usize) -> Result<OwnedFd, Error> {
    let fd = sys::owned(sys::memfd_create(name, MFD_CLOEXEC | MFD_ALLOW_SEALING)?);
    sys::ftruncate(fd.as_raw_fd(), len)?;
    sys::add_seals(fd.as_raw_fd(), FRAMEBUFFER_SEALS)?;
    Ok(fd)
}

/// A framebuffer mapped read-write and shared: what the render helper draws into.
#[derive(Debug)]
pub struct Framebuffer {
    mapping: Mapping,
}

impl Framebuffer {
    /// Maps descriptor `fd` (inherited from the viewer, so given as a number) after checking it
    /// carries every one of [`FRAMEBUFFER_SEALS`]. The mapping outlives the descriptor: the
    /// caller may close it afterwards.
    ///
    /// # Errors
    /// [`Error::NotSealed`] if a seal is missing, [`Error::Empty`] for no bytes, [`Error::Sys`]
    /// if a syscall fails (`fd` is not open, or not a memfd).
    pub fn map(fd: i32) -> Result<Self, Error> {
        let present = sys::get_seals(fd)?;
        if present & FRAMEBUFFER_SEALS != FRAMEBUFFER_SEALS {
            return Err(Error::NotSealed { present });
        }
        let len = sys::size_by_seek(fd)?;
        if len == 0 {
            return Err(Error::Empty);
        }
        let mapping = sys::mmap(len, sys::PROT_READ | sys::PROT_WRITE, sys::MAP_SHARED, fd)?;
        Ok(Self { mapping })
    }

    /// The framebuffer's bytes.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        sys::shared_bytes_mut(&mut self.mapping)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.mapping.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.mapping.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::{AsFd, AsRawFd};

    use super::{
        DOCUMENT_SEALS, Error, FRAMEBUFFER_SEALS, Framebuffer, MFD_ALLOW_SEALING, MFD_CLOEXEC,
        create_framebuffer, create_sealed, seals,
    };
    use crate::sys;

    #[test]
    fn a_framebuffer_is_writable_and_its_size_is_fixed() {
        let fd = create_framebuffer(b"test\0", 1 << 20).unwrap();
        assert_eq!(seals(fd.as_fd()).unwrap() & FRAMEBUFFER_SEALS, FRAMEBUFFER_SEALS);
        let mut fb = Framebuffer::map(fd.as_raw_fd()).unwrap();
        assert_eq!(fb.len(), 1 << 20);
        fb.bytes_mut()[12345] = 7;
        assert_eq!(fb.bytes_mut()[12345], 7);
        assert!(sys::ftruncate(fd.as_raw_fd(), 1).is_err(), "shrinking is sealed off");
        assert!(sys::ftruncate(fd.as_raw_fd(), 2 << 20).is_err(), "growing is sealed off");
    }

    #[test]
    fn only_a_sealed_writable_memfd_maps_as_a_framebuffer() {
        let bare =
            sys::owned(sys::memfd_create(b"bare\0", MFD_CLOEXEC | MFD_ALLOW_SEALING).unwrap());
        sys::ftruncate(bare.as_raw_fd(), 4096).unwrap();
        assert_eq!(Framebuffer::map(bare.as_raw_fd()).err(), Some(Error::NotSealed { present: 0 }));
        // A document's seals include F_SEAL_WRITE: it cannot be mapped for writing.
        let document = create_sealed(b"doc\0", b"x").unwrap();
        assert_eq!(seals(document.as_fd()).unwrap(), DOCUMENT_SEALS);
        assert!(matches!(Framebuffer::map(document.as_raw_fd()), Err(Error::Sys(_))));
        assert!(Framebuffer::map(-1).is_err());
    }

    #[test]
    fn a_document_must_carry_every_seal() {
        use super::SealedDocument;
        let bare =
            sys::owned(sys::memfd_create(b"bare\0", MFD_CLOEXEC | MFD_ALLOW_SEALING).unwrap());
        sys::ftruncate(bare.as_raw_fd(), 16).unwrap();
        assert_eq!(SealedDocument::map(bare.as_fd()).err(), Some(Error::NotSealed { present: 0 }));
        sys::add_seals(bare.as_raw_fd(), super::F_SEAL_SHRINK).unwrap();
        assert!(matches!(SealedDocument::map(bare.as_fd()), Err(Error::NotSealed { .. })));
        let sealed = create_sealed(b"doc\0", b"hello").unwrap();
        assert_eq!(SealedDocument::map(sealed.as_fd()).unwrap().bytes(), b"hello");
        let fb = Framebuffer::map(create_framebuffer(b"fb\0", 4096).unwrap().as_raw_fd()).unwrap();
        assert!(!fb.is_empty());
        assert_eq!(Error::NotSealed { present: 2 }.to_string(), "missing seals (has 0x2)");
        assert_eq!(Error::Empty.to_string(), "the document is empty");
        assert_eq!(Error::Sys(sys::Errno(1)).to_string(), "errno 1");
    }
}
