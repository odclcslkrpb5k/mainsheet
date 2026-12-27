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
//! `mainsheet-ps-run`: the confined PostScript runner (docs/plan-postscript.md §4). It starts and is confined as every
//! helper is (`mainsheet_sandbox::confined`); the memory it shares with the viewer is where it writes each page. It
//! says READY, reads the document only once the viewer has checked the lockdown and said GO, and then runs one slice
//! for every ON.

use mainsheet_ipc::FRAME;
use mainsheet_ipc::run::{Answer, Order};
use mainsheet_ps_run::Run;
use mainsheet_sandbox::Arena;
use mainsheet_sandbox::confined::{self, Breach, Confined, read_frame, send_frame};

#[global_allocator]
static ARENA: Arena = Arena::new();

#[expect(unsafe_code, reason = "confined::run: nothing of ours owns a descriptor above 2")]
fn main() {
    // SAFETY: this is the first thing in main, before anything is opened; Rust's runtime holds no descriptor.
    unsafe { confined::run(&ARENA, serve) }
}

/// The next order; `None` when the viewer has hung up.
fn order() -> Result<Option<Order>, Breach> {
    let frame = read_frame::<FRAME>();
    frame.map(|f| Order::decode(&f)).transpose().map_err(|_e| Breach)
}

fn serve(confined: &mut Confined) -> Result<(), Breach> {
    let say = |answer: Answer| send_frame(&answer.encode());
    say(Answer::Ready { fds: confined.fds })?;
    let allowance = match order()? {
        Some(Order::Go(allowance)) => allowance,
        None | Some(Order::Quit) => return Ok(()),
        Some(Order::On) => return Err(Breach),
    };
    let mut run = Run::new(confined.document.bytes(), confined.shared.bytes_mut(), allowance);
    say(run.size())?;
    loop {
        match order()? {
            None | Some(Order::Quit) => return Ok(()),
            Some(Order::On) => say(run.on())?,
            Some(Order::Go(_)) => return Err(Breach),
        }
    }
}
