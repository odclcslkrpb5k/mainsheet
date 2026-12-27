//! What a program does that reads a document for a viewer, before it reads it (docs/plan.md §5): the start of every
//! confined helper, from its first line to the filter. The programs differ only in what they do with the document then.
//!
//! The viewer starts one as `PROGRAM --parent PID --arena-mib N`, with the document as a sealed memfd on stdin, a
//! socket to itself on stdout, a pipe on stderr, and memory they share (what is drawn into) as descriptor 3. The
//! program maps the document and that memory, and locks itself down: after that it can only read and write
//! descriptors 0 to 2 and exit. Every exit is `exit_group`: 0 when it is done or the viewer hangs up, 2 for bad
//! arguments, 3 when the lockdown fails, 4 when the viewer breaks the protocol, 70 after a contained panic.

use std::os::fd::AsFd;

use crate::Arena;
use crate::lockdown::{self, Limits};
use crate::memfd::{Framebuffer, SealedDocument};
use crate::sys::{self, Errno, Kind};

/// The descriptor of the shared memory, as the viewer hands it over: the first after the standard three.
const SHARED_FD: i32 = 3;

/// Address space beyond the arena, the document and the shared memory: the binary, its stack and what the C library
/// maps at start-up. Static musl needs a few MiB; this leaves room to spare.
const ADDRESS_SPACE_SLACK: u64 = 256 << 20;

/// CPU seconds a helper may use over its whole life. Each request is bounded by an allowance of work and by the
/// viewer's deadline; this only stops a helper the viewer somehow failed to stop.
const CPU_SECONDS: u64 = 3600;

/// The largest arena a viewer may ask for, in MiB: 64 GiB, far beyond any page's needs, so a typo cannot ask the
/// kernel for terabytes.
const MAX_ARENA_MIB: u64 = 64 << 10;

/// Exit codes (see the module documentation).
const EXIT_ARGUMENTS: u8 = 2;
const EXIT_LOCKDOWN: u8 = 3;
const EXIT_PROTOCOL: u8 = 4;
const EXIT_PANIC: u8 = 70;

/// What a confined program has to work with.
#[derive(Debug)]
pub struct Confined {
    pub document: SealedDocument,
    /// The memory shared with the viewer.
    pub shared: Framebuffer,
    /// The descriptors open below 32, as a bit set, asked for while that was still allowed: the viewer checks them.
    pub fds: u32,
}

/// The viewer has said something it may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breach;

/// Confines this process, with `arena` as its heap, has `serve` do its work, and exits.
///
/// # Safety
/// It is the first thing that `main` does: nothing in the process owns a descriptor above 2, for they are closed.
#[expect(
    unsafe_code,
    reason = "close_inherited: the caller vouches that nothing owns a descriptor above 2"
)]
pub unsafe fn run(arena: &Arena, serve: impl FnOnce(&mut Confined) -> Result<(), Breach>) -> ! {
    // SAFETY: as above; descriptor 3 is left, a number that no object owns.
    let closed = unsafe { sys::close_inherited(3) };
    let shared =
        closed.map_err(|_e| ()).and_then(|()| Framebuffer::map(SHARED_FD).map_err(|_e| ()));
    let Ok(shared) = shared else { sys::exit(EXIT_LOCKDOWN) };
    // SAFETY: as above. The mapping stays and the descriptor does not, so the lockdown finds exactly 0 to 2.
    if unsafe { sys::close_inherited(2) }.is_err() {
        sys::exit(EXIT_LOCKDOWN)
    }
    let Some((parent, arena_mib)) = arguments() else { sys::exit(EXIT_ARGUMENTS) };
    let Ok((document, fds)) = lock_down(arena, parent, arena_mib, shared.len()) else {
        sys::exit(EXIT_LOCKDOWN)
    };
    // Confined from here: only descriptors 0 to 2, read, write and exit.
    let mut confined = Confined { document, shared, fds };
    let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| serve(&mut confined)));
    match served {
        Ok(Ok(())) => sys::exit(0),
        Ok(Err(Breach)) => sys::exit(EXIT_PROTOCOL),
        Err(_panic) => sys::exit(EXIT_PANIC),
    }
}

/// `--parent PID --arena-mib N`, exactly.
fn arguments() -> Option<(u32, u64)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--parent", parent, "--arena-mib", mib] => {
            let mib: u64 = mib.parse().ok().filter(|m| (1..=MAX_ARENA_MIB).contains(m))?;
            Some((parent.parse().ok()?, mib))
        }
        _ => None,
    }
}

/// The lockdown, in the order `lockdown.rs` gives and tools/check-structure checks. Returns the document and the open
/// descriptors, probed while `fcntl` is still allowed.
fn lock_down(
    heap: &Arena,
    parent: u32,
    arena_mib: u64,
    shared: usize,
) -> Result<(SealedDocument, u32), ()> {
    let arena = arena_mib.checked_mul(1 << 20).ok_or(())?;
    heap.reserve(usize::try_from(arena).map_err(|_e| ())?).map_err(|_e: Errno| ())?;
    let document = SealedDocument::map(std::io::stdin().as_fd()).map_err(|_e| ())?;
    let address_space = [document.bytes().len(), shared]
        .iter()
        .try_fold(arena.checked_add(ADDRESS_SPACE_SLACK).ok_or(())?, |sum, &n| {
            sum.checked_add(u64::try_from(n).ok()?)
        })
        .ok_or(())?;
    lockdown::prepare(parent, Limits { address_space, cpu_seconds: CPU_SECONDS })
        .map_err(|_e| ())?;
    lockdown::check_descriptors(&[(0, Kind::Regular), (1, Kind::Socket), (2, Kind::Pipe)])
        .map_err(|_e| ())?;
    let fds = (0..32).filter(|&fd| sys::is_open(fd)).fold(0u32, |set, fd| {
        set | u32::try_from(fd).ok().and_then(|fd| 1u32.checked_shl(fd)).unwrap_or(0)
    });
    lockdown::set_not_dumpable().map_err(|_e| ())?;
    lockdown::prepare_panics(2);
    lockdown::confine().map_err(|_e| ())?;
    Ok((document, fds))
}

/// Reads one whole frame from the viewer; `None` when it hangs up or sends a part of one.
#[must_use]
pub fn read_frame<const FRAME: usize>() -> Option<[u8; FRAME]> {
    let mut frame = [0u8; FRAME];
    let mut filled = 0usize;
    while let Some(rest) = frame.get_mut(filled..).filter(|r| !r.is_empty()) {
        match sys::read(1, rest) {
            Ok(0) | Err(_) => return None,
            Ok(n) => filled = filled.checked_add(n)?,
        }
    }
    Some(frame)
}

/// Sends one frame to the viewer.
///
/// # Errors
/// [`Breach`] if it has hung up.
pub fn send_frame(frame: &[u8]) -> Result<(), Breach> {
    sys::write_all(1, frame).map_err(|_e| Breach)
}
