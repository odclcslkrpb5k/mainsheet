//! CP-3 fixtures (Rust appendix). tools/cp3 runs each mode from the release build and asserts its
//! exit status, because `cargo test --release` builds tests to unwind whatever the profile says,
//! and a member's profile is silently ignored. Adapted from Cartouche's crates/cp3.
//!
//! - `contained`:    a panic inside `catch_unwind` is caught; exits 0 (`panic = "unwind"`).
//! - `overflow A B`: `A + B` on u8 in release; overflow-checks makes it panic; exits 101.
//! - `double-panic`: a `Drop` that panics while a panic unwinds aborts the process even inside
//!   `catch_unwind`; exits 134 (SIGABRT). A residual risk: in the render helper the abort is a
//!   SIGKILL under strict seccomp, which the viewer reports as a crashed page.

use std::process::ExitCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Contained,
    Overflow(u8, u8),
    DoublePanic,
}

fn parse(args: &[String]) -> Option<Mode> {
    match args {
        [m] if m == "contained" => Some(Mode::Contained),
        [m] if m == "double-panic" => Some(Mode::DoublePanic),
        [m, a, b] if m == "overflow" => Some(Mode::Overflow(a.parse().ok()?, b.parse().ok()?)),
        _ => None,
    }
}

struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    #[expect(clippy::panic, reason = "CP-3 fixture: a Drop that panics during unwinding")]
    fn drop(&mut self) {
        panic!("planted: panic in Drop");
    }
}

#[expect(clippy::panic, reason = "CP-3 fixtures panic on purpose")]
fn run(mode: Mode) -> ExitCode {
    match mode {
        Mode::Contained => {
            let caught = std::panic::catch_unwind(|| -> u8 { panic!("planted decoder bug") });
            if caught.is_err() { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Mode::Overflow(a, b) => {
            #[expect(clippy::arithmetic_side_effects, reason = "the overflow is the fixture")]
            let sum = a + b;
            ExitCode::from(sum)
        }
        Mode::DoublePanic => {
            // The abort below is the fixture. Not dumpable: the host may pipe cores to
            // systemd-coredump, which ignores `ulimit -c 0`, and would keep one per gate run.
            if mainsheet_sandbox::lockdown::set_not_dumpable().is_err() {
                return ExitCode::from(5);
            }
            let survived = std::panic::catch_unwind(|| {
                let _bomb = PanicsOnDrop;
                panic!("planted: first panic");
            });
            // Not reached: the second panic aborts.
            if survived.is_err() { ExitCode::from(3) } else { ExitCode::from(4) }
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse(&args).map_or(ExitCode::from(2), run)
}

#[cfg(test)]
mod tests {
    use super::{Mode, parse};

    #[test]
    fn modes_parse() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse(&s(&["contained"])), Some(Mode::Contained));
        assert_eq!(parse(&s(&["double-panic"])), Some(Mode::DoublePanic));
        assert_eq!(parse(&s(&["overflow", "200", "100"])), Some(Mode::Overflow(200, 100)));
        assert_eq!(parse(&s(&["overflow", "300", "1"])), None);
        assert_eq!(parse(&s(&[])), None);
    }
}
