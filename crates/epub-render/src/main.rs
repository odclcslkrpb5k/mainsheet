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
//! `mainsheet-epub-render`: the confined EPUB render helper (docs/plan-epub.md §4). The viewer
//! starts it as
//!
//!   mainsheet-epub-render --parent PID --arena-mib N
//!
//! with the document as a sealed memfd on stdin, a socket to the viewer on stdout, a pipe on
//! stderr and the framebuffer memfd as descriptor 3. It maps the document and the framebuffer,
//! locks itself down (after which it can only read and write descriptors 0–2 and exit), says
//! READY, and reads the document only once the viewer has checked the lockdown and said GO.
//! Every exit is `exit_group`: 0 when the viewer quits or hangs up, 2 for bad arguments, 3 when
//! the lockdown fails, 4 when the viewer breaks the protocol, 70 after a contained panic.

use mainsheet_ipc::{FRAME, Failure, Reply, Request};
use paranoid_sandbox::Arena;
use paranoid_sandbox::confined::{self, Breach, Confined, read_frame, send_frame};

#[global_allocator]
static ARENA: Arena = Arena::new();

#[expect(unsafe_code, reason = "confined::run: nothing of ours owns a descriptor above 2")]
fn main() {
    // SAFETY: this is the first thing in main, before anything is opened; Rust's runtime holds no descriptor.
    unsafe { confined::run(&ARENA, serve) }
}

fn send(reply: &Reply) -> Result<(), Breach> {
    send_frame(&reply.encode())
}

/// READY (with the descriptors `fds`), GO, the document, then requests until QUIT or hang-up. (The format has no
/// passwords: one is a breach.)
fn serve(confined: &mut Confined) -> Result<(), Breach> {
    let Confined { document, shared, fds } = confined;
    send(&Reply::Ready { fds: *fds })?;
    match read_frame::<FRAME>().map(|f| Request::decode(&f)) {
        Some(Ok(Request::Go)) => {}
        None | Some(Ok(Request::Quit)) => return Ok(()),
        Some(_) => return Err(Breach),
    }
    let session = match mainsheet_epub_render::open(document.bytes()) {
        Ok(session) => session,
        Err(why) => return send(&Reply::Refused(why)),
    };
    send(&session.opened())?;
    // Whether a page was read or drawn before. What that leaves of the memory may be too little for one that is no larger.
    let mut is_used = false;
    ARENA.take_refused();
    while let Some(frame) = read_frame::<FRAME>() {
        match Request::decode(&frame) {
            Ok(Request::Quit) => return Ok(()),
            Ok(request) => {
                let alone = request.alone();
                let mut reply = session.handle(request, shared.bytes_mut());
                // The viewer asks a fresh helper then, whose answer stands.
                if ARENA.take_refused()
                    && is_used
                    && let Some(id) = alone
                {
                    reply = Some(Reply::Failed { id, why: Failure::OutOfMemory });
                }
                is_used |= alone.is_some();
                if let Some(reply) = reply {
                    send(&reply)?;
                }
            }
            Err(_) => return Err(Breach),
        }
    }
    Ok(())
}
