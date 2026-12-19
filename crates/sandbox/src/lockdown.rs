//! The render helper's lockdown sequence (docs/plan.md §5), in the order it must run:
//!
//! 0. `sys::close_inherited`, first thing in `main` (it is `unsafe`: the caller vouches that it
//!    owns no descriptor yet).
//! 1. [`prepare`]: no new privileges, killed with the parent (and the parent still the one that
//!    spawned it), no core dumps, address-space and CPU limits, first in line for the OOM killer.
//! 2. [`check_descriptors`]: the helper checks for itself which descriptors are open and what
//!    they are. It is still trusted here: it has not read a document byte yet.
//! 3. [`prepare_panics`]: warm the unwinder up, and a panic message that needs no backtrace and no
//!    file.
//! 4. [`confine`]: the seccomp filter in `crate::filter`. From here only read and write on
//!    descriptors 0-2, exit and sigreturn; anything else is SIGSYS.
//!
//! The viewer then confirms in `/proc/<pid>/status` that the helper runs one more seccomp filter
//! than the viewer itself does before it sends the go-ahead.

use std::fmt;

use crate::sys::{self, Errno, Kind, Rlimit};

// Resource numbers from `<asm-generic/resource.h>`, which x86-64 uses.
const RLIMIT_CPU: i32 = 0;
const RLIMIT_CORE: i32 = 4;
const RLIMIT_AS: i32 = 9;

/// Which step of the lockdown failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NoNewPrivs(Errno),
    ParentDeathSignal(Errno),
    /// The parent that spawned the helper is gone (or another process adopted it) by the time
    /// the parent-death signal was set: it would never fire.
    ParentGone {
        expected: u32,
        found: u32,
    },
    NotDumpable(Errno),
    Limit(Errno),
    OomScore,
    /// The open descriptors are not exactly the expected ones, of the expected kinds.
    Descriptors(String),
    Seccomp(Errno),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoNewPrivs(e) => write!(f, "setting no_new_privs: {e}"),
            Self::ParentDeathSignal(e) => write!(f, "setting the parent-death signal: {e}"),
            Self::ParentGone { expected, found } => {
                write!(f, "the parent {expected} is gone (parent is now {found})")
            }
            Self::NotDumpable(e) => write!(f, "making the process not dumpable: {e}"),
            Self::Limit(e) => write!(f, "setting a resource limit: {e}"),
            Self::OomScore => f.write_str("raising oom_score_adj"),
            Self::Descriptors(what) => write!(f, "unexpected descriptors: {what}"),
            Self::Seccomp(e) => write!(f, "installing the seccomp filter: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// Resource limits for the helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `RLIMIT_AS` in bytes: must cover the arena, the mapped document and the binary.
    pub address_space: u64,
    /// `RLIMIT_CPU` in seconds: SIGXCPU at the soft limit, SIGKILL one second later.
    pub cpu_seconds: u64,
}

/// Step 1: the process-wide settings that need syscalls the filter will not allow. `parent` is
/// the pid of the viewer that spawned this helper (it passes its own pid): the parent-death
/// signal fires on the exit of the *thread* that spawned the helper, so the viewer spawns helpers
/// from its main thread; and a parent that died before the signal was set is caught here.
///
/// # Errors
/// The step that failed.
pub fn prepare(parent: u32, limits: Limits) -> Result<(), Error> {
    sys::set_no_new_privs().map_err(Error::NoNewPrivs)?;
    sys::kill_with_parent().map_err(Error::ParentDeathSignal)?;
    let found = sys::parent_pid();
    if found != parent {
        return Err(Error::ParentGone { expected: parent, found });
    }
    sys::set_rlimit(RLIMIT_CORE, Rlimit { soft: 0, hard: 0 }).map_err(Error::Limit)?;
    let cpu_hard = limits.cpu_seconds.saturating_add(1);
    sys::set_rlimit(RLIMIT_CPU, Rlimit { soft: limits.cpu_seconds, hard: cpu_hard })
        .map_err(Error::Limit)?;
    sys::set_rlimit(RLIMIT_AS, Rlimit { soft: limits.address_space, hard: limits.address_space })
        .map_err(Error::Limit)?;
    // Raising one's own OOM score needs no privilege; a bomb that fills RAM is killed first.
    std::fs::write("/proc/self/oom_score_adj", b"1000").map_err(|_ignored| Error::OomScore)?;
    Ok(())
}

/// Step 2: the open descriptors among 0..1024 (probed with `F_GETFD`, since opening
/// `/proc/self/fd` would itself add one) must be exactly `expected`, each of its kind. A terminal
/// left on stderr, for instance, would let a compromised helper write escape sequences to it.
///
/// # Errors
/// [`Error::Descriptors`], naming what was found.
pub fn check_descriptors(expected: &[(i32, Kind)]) -> Result<(), Error> {
    let open: Vec<i32> = (0..1024).filter(|&fd| sys::is_open(fd)).collect();
    let found: Vec<(i32, Option<Kind>)> = open.iter().map(|&fd| (fd, sys::kind(fd).ok())).collect();
    let wanted: Vec<(i32, Option<Kind>)> = expected.iter().map(|&(fd, k)| (fd, Some(k))).collect();
    if found == wanted { Ok(()) } else { Err(Error::Descriptors(format!("{found:?}"))) }
}

/// Makes the process not dumpable: no core file, and other processes of this user cannot ptrace
/// it or read most of its `/proc` entries. `/proc/<pid>/status` stays readable.
///
/// # Errors
/// The kernel's error.
pub fn set_not_dumpable() -> Result<(), Error> {
    sys::set_not_dumpable().map_err(Error::NotDumpable)
}

/// Step 3: makes panics safe to contain under the filter. First one silent panic is caught: the
/// unwinder initialises itself on its first use with a `futex` call (seen with strace on glibc,
/// 2026-12-18), which the filter would kill, so it must happen now. Then a hook is installed
/// that writes one fixed line to `fd` and nothing else: the default hook may capture a
/// backtrace (`RUST_BACKTRACE`), which opens files.
///
/// # Panics
/// Never: its one panic is caught here.
pub fn prepare_panics(fd: i32) {
    std::panic::set_hook(Box::new(|_info| {}));
    #[expect(clippy::panic, reason = "the warm-up panic, caught at once")]
    let _warmed = std::panic::catch_unwind(|| panic!("unwinder warm-up"));
    std::panic::set_hook(Box::new(move |_info| {
        // A failed write has nowhere to be reported.
        let _ignored = sys::write_all(fd, b"render helper: panic\n");
    }));
}

/// Step 4: installs [`crate::filter::PROGRAM`]. After this only `read` and `write` on
/// descriptors 0-2, `exit`, `exit_group` and `rt_sigreturn` are allowed; anything else kills the
/// process with SIGSYS. Strict mode is not used: the kernel refuses it in a process that already
/// runs under a filter (see `crate::filter`).
///
/// # Errors
/// The kernel's error (filters need `no_new_privs`, set by [`prepare`]).
pub fn confine() -> Result<(), Error> {
    sys::install_seccomp_filter(&crate::filter::PROGRAM).map_err(Error::Seccomp)
}

/// The `Seccomp:` mode and `Seccomp_filters:` count in a process's status (`pid` or "self").
fn seccomp_of(pid: &str) -> Option<(String, u32)> {
    #[expect(clippy::disallowed_methods, reason = "the trusted viewer reads /proc, not a document")]
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let field =
        |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).map(|v| v.trim().to_owned());
    Some((field("Seccomp:")?, field("Seccomp_filters:")?.parse().ok()?))
}

/// What the viewer checks before it lets a helper read the document: the helper `pid` runs in
/// seccomp filter mode (2) with exactly one filter more than the calling process, its own.
#[must_use]
pub fn is_confined(pid: u32) -> bool {
    match (seccomp_of("self"), seccomp_of(&pid.to_string())) {
        (Some((_, parent)), Some((mode, child))) => {
            mode == "2" && Some(child) == parent.checked_add(1)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::Error;
    use crate::sys::Errno;

    #[test]
    fn each_failure_names_its_step() {
        assert_eq!(Error::NoNewPrivs(Errno(1)).to_string(), "setting no_new_privs: errno 1");
        assert_eq!(
            Error::ParentGone { expected: 7, found: 1 }.to_string(),
            "the parent 7 is gone (parent is now 1)"
        );
        assert_eq!(Error::Descriptors("[3]".to_owned()).to_string(), "unexpected descriptors: [3]");
        assert_eq!(
            Error::Seccomp(Errno(22)).to_string(),
            "installing the seccomp filter: errno 22"
        );
    }
}
