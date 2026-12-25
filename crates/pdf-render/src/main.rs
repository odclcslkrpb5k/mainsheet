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
//! `mainsheet-pdf-render`: the confined PDF render helper (docs/plan.md §4, §5). The viewer
//! starts it as
//!
//!   mainsheet-pdf-render --parent PID --arena-mib N
//!
//! with the document as a sealed memfd on stdin, a socket to the viewer on stdout, a pipe on
//! stderr and the framebuffer memfd as descriptor 3. It maps the document and the framebuffer,
//! locks itself down (after which it can only read and write descriptors 0–2 and exit), says
//! READY, and reads the document only once the viewer has checked the lockdown and said GO.
//! Every exit is `exit_group`: 0 when the viewer quits or hangs up, 2 for bad arguments, 3 when
//! the lockdown fails, 4 when the viewer breaks the protocol, 70 after a contained panic.

use std::os::fd::AsFd;

use mainsheet_ipc::{FRAME, Frame, MAX_PASSWORD, Reply, Request};
use mainsheet_sandbox::lockdown::{self, Limits};
use mainsheet_sandbox::memfd::{Framebuffer, SealedDocument};
use mainsheet_sandbox::sys::{self, Kind};
use mainsheet_sandbox::{Arena, sys::Errno};

#[global_allocator]
static ARENA: Arena = Arena::new();

/// The framebuffer's descriptor, as the viewer hands it over: the first after the standard three.
const FRAMEBUFFER_FD: i32 = 3;

/// Address space beyond the arena, the document and the framebuffer: the binary, its stack and
/// what the C library maps at start-up. Static musl needs a few MiB; this leaves room to spare.
const ADDRESS_SPACE_SLACK: u64 = 256 << 20;

/// CPU seconds the helper may use over its whole life. Each render is bounded by its budget and
/// by the viewer's deadline; this only stops a helper the viewer somehow failed to stop.
const CPU_SECONDS: u64 = 3600;

/// The largest arena a viewer may ask for, in MiB: 64 GiB, far beyond any page's needs, so a
/// typo cannot ask the kernel for terabytes.
const MAX_ARENA_MIB: u64 = 64 << 10;

/// Exit codes (see the module documentation).
const EXIT_ARGUMENTS: u8 = 2;
const EXIT_LOCKDOWN: u8 = 3;
const EXIT_PROTOCOL: u8 = 4;
const EXIT_PANIC: u8 = 70;

fn main() {
    let Ok(mut framebuffer) = inherit() else { sys::exit(EXIT_LOCKDOWN) };
    let Some((parent, arena_mib)) = arguments() else { sys::exit(EXIT_ARGUMENTS) };
    let Ok((document, fds)) = lock_down(parent, arena_mib, framebuffer.len()) else {
        sys::exit(EXIT_LOCKDOWN)
    };
    // Confined from here: only descriptors 0–2, read, write and exit.
    let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        serve(fds, document.bytes(), framebuffer.bytes_mut())
    }));
    match served {
        Ok(Ok(())) => sys::exit(0),
        Ok(Err(())) => sys::exit(EXIT_PROTOCOL),
        Err(_panic) => sys::exit(EXIT_PANIC),
    }
}

/// The first thing the helper does: closes every inherited descriptor but 0–3, maps the
/// framebuffer from 3, then closes 3 too. The mapping stays; the descriptor does not, so the
/// lockdown's descriptor check finds exactly 0–2.
#[expect(unsafe_code, reason = "close_inherited: nothing of ours owns a descriptor above 2")]
fn inherit() -> Result<Framebuffer, ()> {
    // SAFETY: this runs first in main, before anything is opened; Rust's runtime holds no
    // descriptor, so no object owns any descriptor above 3.
    unsafe { sys::close_inherited(3) }.map_err(|_e| ())?;
    let framebuffer = Framebuffer::map(FRAMEBUFFER_FD).map_err(|_e| ())?;
    // SAFETY: as above; descriptor 3 is now only a number we mapped from, owned by no object.
    unsafe { sys::close_inherited(2) }.map_err(|_e| ())?;
    Ok(framebuffer)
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

/// The lockdown, in the order `crates/sandbox/src/lockdown.rs` gives and tools/check-structure
/// checks.
/// Returns the document and the open descriptors below 32 as a bit set, probed while `fcntl` is
/// still allowed.
fn lock_down(parent: u32, arena_mib: u64, framebuffer: usize) -> Result<(SealedDocument, u32), ()> {
    let arena = arena_mib.checked_mul(1 << 20).ok_or(())?;
    ARENA.reserve(usize::try_from(arena).map_err(|_e| ())?).map_err(|_e: Errno| ())?;
    let document = SealedDocument::map(std::io::stdin().as_fd()).map_err(|_e| ())?;
    let address_space = [document.bytes().len(), framebuffer]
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

/// Reads one whole frame from the viewer; `None` when it hangs up or sends a partial frame.
fn read_frame() -> Option<Frame> {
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

fn send(reply: &Reply) -> Result<(), ()> {
    sys::write_all(1, &reply.encode()).map_err(|_e| ())
}

/// READY (with the descriptors `fds`), then the password's pieces if there is one, GO, the document,
/// then requests until QUIT or hang-up.
fn serve(fds: u32, bytes: &[u8], framebuffer: &mut [u8]) -> Result<(), ()> {
    send(&Reply::Ready { fds })?;
    let mut password = Vec::new();
    loop {
        match read_frame().map(|f| Request::decode(&f)) {
            Some(Ok(Request::Password(piece))) => {
                password.extend_from_slice(piece.bytes());
                if password.len() > MAX_PASSWORD {
                    return Err(());
                }
            }
            Some(Ok(Request::Go)) => break,
            None | Some(Ok(Request::Quit)) => return Ok(()),
            Some(_) => return Err(()),
        }
    }
    let session = match mainsheet_pdf_render::open(bytes, &password) {
        Ok(session) => session,
        Err(why) => return send(&Reply::Refused(why)),
    };
    send(&session.opened())?;
    while let Some(frame) = read_frame() {
        match Request::decode(&frame) {
            Ok(Request::Quit) => return Ok(()),
            Ok(request) => {
                if let Some(reply) = session.handle(request, framebuffer) {
                    send(&reply)?;
                }
            }
            Err(_) => return Err(()),
        }
    }
    Ok(())
}
