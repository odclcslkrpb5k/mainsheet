//! Raw Linux syscalls on x86-64, without libc or rustix (docs/plan.md §3, red-team #14).
//!
//! Each wrapper is safe to call: it takes only plain integers or Rust references whose lifetimes
//! outlive the call, and turns the kernel's `-errno` into [`Errno`]. The only `unsafe` is the
//! `syscall` instruction itself and building a slice over a mapping this module made.
#![expect(
    unsafe_code,
    reason = "the syscall instruction and mapped memory; counted by tools/check-structure"
)]

use core::arch::asm;
use std::fmt;

/// A failed syscall's error number (`errno`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub i32);

impl Errno {
    // The numbers Linux gives these on x86-64 (uapi asm-generic/errno-base.h): a call a signal cut
    // short, a descriptor that is not open, no memory, and an argument that makes no sense.
    pub const EINTR: Self = Self(4);
    pub const EBADF: Self = Self(9);
    pub const ENOMEM: Self = Self(12);
    pub const EINVAL: Self = Self(22);
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "errno {}", self.0)
    }
}

impl std::error::Error for Errno {}

// Syscall numbers, x86-64 (arch/x86/entry/syscalls/syscall_64.tbl).
const SYS_READ: usize = 0;
const SYS_WRITE: usize = 1;
const SYS_POLL: usize = 7;
const SYS_LSEEK: usize = 8;
const SYS_MMAP: usize = 9;
const SYS_EXIT_GROUP: usize = 231;
const SYS_FSTAT: usize = 5;
const SYS_GETPPID: usize = 110;
const SYS_FCNTL: usize = 72;
const SYS_DUP2: usize = 33;
const SYS_FTRUNCATE: usize = 77;
const SYS_PRCTL: usize = 157;
const SYS_PRLIMIT64: usize = 302;
const SYS_MEMFD_CREATE: usize = 319;
const SYS_CLOSE_RANGE: usize = 436;

/// Issues a syscall with up to six arguments.
///
/// # Safety
/// The caller guarantees the syscall reads and writes only memory it may, for as long as the
/// kernel uses it. Every caller below passes integers, or pointers into live Rust values.
unsafe fn syscall6(nr: usize, args: [usize; 6]) -> isize {
    let ret: isize;
    // SAFETY: the x86-64 Linux syscall ABI: number in rax, arguments in rdi, rsi, rdx, r10, r8,
    // r9; the kernel clobbers rcx and r11 and returns in rax. Memory safety is the caller's.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr.cast_signed() => ret,
            in("rdi") args[0],
            in("rsi") args[1],
            in("rdx") args[2],
            in("r10") args[3],
            in("r8") args[4],
            in("r9") args[5],
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    ret
}

/// The kernel returns `-errno` in `[-4095, -1]` and a value otherwise.
fn check(ret: isize) -> Result<usize, Errno> {
    if (-4095..0).contains(&ret) {
        Err(Errno(i32::try_from(ret.unsigned_abs()).unwrap_or(i32::MAX)))
    } else {
        Ok(ret.cast_unsigned())
    }
}

fn int(fd: i32) -> usize {
    // File descriptors and flag words go to the kernel as their bit pattern.
    usize::try_from(fd).unwrap_or(usize::MAX)
}

/// `read(2)` into `buf`; returns the number of bytes read (0 at end of file).
///
/// # Errors
/// The kernel's error, e.g. [`Errno::EBADF`].
pub fn read(fd: i32, buf: &mut [u8]) -> Result<usize, Errno> {
    // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`, which is borrowed mutably
    // for the duration of the call.
    let ret = unsafe { syscall6(SYS_READ, [int(fd), buf.as_mut_ptr().addr(), buf.len(), 0, 0, 0]) };
    check(ret)
}

/// `write(2)` from `buf`; returns the number of bytes written.
///
/// # Errors
/// The kernel's error, e.g. [`Errno::EBADF`].
pub fn write(fd: i32, buf: &[u8]) -> Result<usize, Errno> {
    // SAFETY: the kernel reads at most `buf.len()` bytes from `buf`, borrowed for the call.
    let ret = unsafe { syscall6(SYS_WRITE, [int(fd), buf.as_ptr().addr(), buf.len(), 0, 0, 0]) };
    check(ret)
}

/// Writes all of `buf`, retrying short writes.
///
/// # Errors
/// The kernel's error, or [`Errno::EINVAL`] if a write makes no progress.
pub fn write_all(fd: i32, mut buf: &[u8]) -> Result<(), Errno> {
    while !buf.is_empty() {
        let n = write(fd, buf)?;
        buf = buf.get(n..).filter(|_| n > 0).ok_or(Errno::EINVAL)?;
    }
    Ok(())
}

/// Ends the process with `exit_group`, without running `atexit` handlers or flushing anything
/// (write with [`write_all`] first). Every thread ends with it, so no thread outlives data it
/// borrowed; `SYS_exit` would end only the calling thread.
pub fn exit(code: u8) -> ! {
    // SAFETY: exit_group takes an integer and never returns; the whole process ends, so no Rust
    // object is left half-alive.
    unsafe {
        asm!(
            "syscall",
            in("rax") SYS_EXIT_GROUP,
            in("rdi") usize::from(code),
            options(noreturn, nostack),
        );
    }
}

/// Arguments that make any syscall fail harmlessly if it were ever let through: a non-canonical
/// address (every pointer faults, every address range is invalid), and as a 32-bit integer a
/// large negative number that is not -1 (no such pid, process group, descriptor or signal).
pub const POISON: usize = 0xdead_0000_dead_0000;

/// The syscall ABIs the sandbox proof's matrix attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abi {
    /// The native `syscall` instruction (x32 numbers are x86-64 numbers with bit 30 set).
    X86_64,
    /// The legacy `int 0x80` gate.
    I386,
}

/// Attempts syscall `nr` on `abi` with [`POISON`] arguments; see [`attempt_poisoned`].
///
/// # Safety
/// As [`attempt_poisoned`].
#[must_use]
pub unsafe fn attempt_poisoned_on(abi: Abi, nr: usize) -> isize {
    match abi {
        // SAFETY: forwarded from the caller.
        Abi::X86_64 => unsafe { attempt_poisoned(nr) },
        // SAFETY: forwarded from the caller.
        Abi::I386 => unsafe { attempt_poisoned_i386(nr) },
    }
}

/// Attempts syscall `nr` on the x86-64 ABI with [`POISON`] arguments, for the sandbox proof's
/// matrix, and returns what the kernel answered if it answered at all.
///
/// # Safety
/// Call only from a confined process: the filter kills it before the kernel runs the call.
/// Unconfined, the poison arguments make calls fail, but some calls (exit, pause) still act.
#[must_use]
pub unsafe fn attempt_poisoned(nr: usize) -> isize {
    // SAFETY: the caller guarantees confinement; the arguments are integers no call can use.
    unsafe { syscall6(nr, [POISON; 6]) }
}

/// Attempts syscall `nr` on the i386 ABI (`int 0x80`) with [`POISON`] arguments, for the
/// sandbox proof's matrix.
///
/// # Safety
/// As [`attempt_poisoned`].
#[must_use]
pub unsafe fn attempt_poisoned_i386(nr: usize) -> isize {
    let ret: isize;
    // SAFETY: the i386 syscall ABI through int 0x80: number in eax, arguments in ebx, ecx,
    // edx, esi, edi, ebp (rbx is saved around it, being reserved by the compiler). The caller
    // guarantees confinement, which kills the process on the wrong architecture.
    unsafe {
        asm!(
            "push rbx",
            "mov rbx, {poison}",
            "int 0x80",
            "pop rbx",
            poison = in(reg) POISON,
            inlateout("rax") nr.cast_signed() => ret,
            in("rcx") POISON,
            in("rdx") POISON,
            in("rsi") POISON,
            in("rdi") POISON,
        );
    }
    ret
}

/// `prctl(2)` with integer arguments. Private: some options make the kernel write through
/// `arg2`; the typed operations below use only options that take plain integers.
fn prctl(option: i32, arg2: usize, arg3: usize) -> Result<usize, Errno> {
    // SAFETY: every caller below passes an option that takes integer arguments only.
    let ret = unsafe { syscall6(SYS_PRCTL, [int(option), arg2, arg3, 0, 0, 0]) };
    check(ret)
}

// `prctl` options from `<linux/prctl.h>`; SIGKILL's number on x86-64 (`<asm/signal.h>`).
const PR_SET_PDEATHSIG: i32 = 1;
const PR_SET_DUMPABLE: i32 = 4;
const PR_SET_NO_NEW_PRIVS: i32 = 38;
const SIGKILL: usize = 9;

/// `prctl(PR_SET_NO_NEW_PRIVS, 1)`.
///
/// # Errors
/// The kernel's error.
pub fn set_no_new_privs() -> Result<(), Errno> {
    prctl(PR_SET_NO_NEW_PRIVS, 1, 0).map(|_| ())
}

/// `prctl(PR_SET_PDEATHSIG, SIGKILL)`: SIGKILL when the thread that spawned this process exits.
///
/// # Errors
/// The kernel's error.
pub fn kill_with_parent() -> Result<(), Errno> {
    prctl(PR_SET_PDEATHSIG, SIGKILL, 0).map(|_| ())
}

/// `prctl(PR_SET_DUMPABLE, 0)`.
///
/// # Errors
/// The kernel's error.
pub fn set_not_dumpable() -> Result<(), Errno> {
    prctl(PR_SET_DUMPABLE, 0, 0).map(|_| ())
}

/// The parent's process id (`getppid`).
#[must_use]
pub fn parent_pid() -> u32 {
    // SAFETY: getppid takes no arguments and touches no memory.
    let ret = unsafe { syscall6(SYS_GETPPID, [0; 6]) };
    check(ret).ok().and_then(|p| u32::try_from(p).ok()).unwrap_or(0)
}

/// Installs a seccomp filter: `prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog)`. Needs
/// `no_new_privs` (set by `lockdown::prepare`).
///
/// # Errors
/// The kernel's error; [`Errno::EINVAL`] for a program longer than BPF allows.
pub fn install_seccomp_filter(program: &[crate::filter::Instruction]) -> Result<(), Errno> {
    // From `<linux/prctl.h>` and `<linux/seccomp.h>`.
    const PR_SET_SECCOMP: usize = 22;
    const SECCOMP_MODE_FILTER: usize = 2;
    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *const crate::filter::Instruction,
    }
    let prog = SockFprog {
        len: u16::try_from(program.len()).map_err(|_ignored| Errno::EINVAL)?,
        filter: program.as_ptr(),
    };
    // SAFETY: the kernel copies `prog` and the `len` instructions it points to during the call;
    // both live on this frame or in `program`, borrowed for the call. `Instruction` has the
    // layout of `struct sock_filter`.
    let ret = unsafe {
        syscall6(
            SYS_PRCTL,
            [PR_SET_SECCOMP, SECCOMP_MODE_FILTER, (&raw const prog).addr(), 0, 0, 0],
        )
    };
    check(ret).map(|_| ())
}

/// `close_range(first, last, 0)`: closes every descriptor in the range.
///
/// # Safety
/// No Rust object of this process may own a descriptor in the range (I/O safety): its owner would
/// later close or use a number that may by then name another file. The one caller closes the
/// descriptors a process inherited, before it has created any of its own.
///
/// # Errors
/// The kernel's error.
pub(crate) unsafe fn close_range(first: u32, last: u32) -> Result<(), Errno> {
    // SAFETY: integers only; ownership is the caller's contract above.
    let ret = unsafe {
        syscall6(
            SYS_CLOSE_RANGE,
            [
                usize::try_from(first).unwrap_or(usize::MAX),
                usize::try_from(last).unwrap_or(usize::MAX),
                0,
                0,
                0,
                0,
            ],
        )
    };
    check(ret).map(|_| ())
}

/// Closes every descriptor above `highest_kept`: the ones a process inherited without asking.
///
/// # Safety
/// Call it first thing in `main`, before this process creates any descriptor of its own: no Rust
/// object may own a descriptor above `highest_kept` (I/O safety). Rust's runtime holds none.
///
/// # Errors
/// The kernel's error.
pub unsafe fn close_inherited(highest_kept: u32) -> Result<(), Errno> {
    match highest_kept.checked_add(1) {
        // SAFETY: forwarded; the caller guarantees nothing in the range is owned.
        Some(first) => unsafe { close_range(first, u32::MAX) },
        None => Ok(()),
    }
}

/// A resource limit, as `struct rlimit64`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rlimit {
    pub soft: u64,
    pub hard: u64,
}

/// `prlimit64(0, resource, new, NULL)`: sets this process's limit.
///
/// # Errors
/// The kernel's error, e.g. [`Errno::EINVAL`] if soft exceeds hard.
pub(crate) fn set_rlimit(resource: i32, limit: Rlimit) -> Result<(), Errno> {
    // SAFETY: the kernel reads one `Rlimit` from `limit`, which lives on this frame for the call;
    // the old-limit pointer is null.
    let ret =
        unsafe { syscall6(SYS_PRLIMIT64, [0, int(resource), (&raw const limit).addr(), 0, 0, 0]) };
    check(ret).map(|_| ())
}

/// `memfd_create(name, flags)`; returns the new descriptor.
///
/// # Errors
/// The kernel's error; [`Errno::EINVAL`] if `name` has no terminating NUL.
pub(crate) fn memfd_create(name: &[u8], flags: u32) -> Result<i32, Errno> {
    if name.last() != Some(&0) {
        return Err(Errno::EINVAL);
    }
    // SAFETY: the kernel reads `name` up to its NUL, which the check above guarantees is inside it.
    let ret = unsafe {
        syscall6(
            SYS_MEMFD_CREATE,
            [name.as_ptr().addr(), usize::try_from(flags).unwrap_or(0), 0, 0, 0, 0],
        )
    };
    check(ret).and_then(|fd| i32::try_from(fd).map_err(|_ignored| Errno::EINVAL))
}

/// `fcntl(fd, cmd, arg)` with an integer argument. Private: some commands make the kernel write
/// through `arg`; the typed operations use only commands that take plain integers.
fn fcntl(fd: i32, cmd: i32, arg: usize) -> Result<usize, Errno> {
    // SAFETY: every caller passes a command that takes an integer argument (F_GETFD, F_SETFD,
    // F_ADD_SEALS, F_GET_SEALS).
    let ret = unsafe { syscall6(SYS_FCNTL, [int(fd), int(cmd), arg, 0, 0, 0]) };
    check(ret)
}

// `fcntl` commands from `<asm-generic/fcntl.h>`, and the seal commands from `<linux/fcntl.h>`
// (`F_LINUX_SPECIFIC_BASE`, 1024, plus 9 and 10).
const F_GETFD: i32 = 1;
const F_SETFD: i32 = 2;
const F_ADD_SEALS: i32 = 1033;
const F_GET_SEALS: i32 = 1034;

/// Whether `fd` names an open descriptor (`F_GETFD`).
#[must_use]
pub fn is_open(fd: i32) -> bool {
    fcntl(fd, F_GETFD, 0) != Err(Errno::EBADF)
}

/// Clears close-on-exec on `fd`, so a child inherits it.
///
/// # Errors
/// The kernel's error.
pub fn inherit_on_exec(fd: std::os::fd::BorrowedFd<'_>) -> Result<(), Errno> {
    use std::os::fd::AsRawFd;
    fcntl(fd.as_raw_fd(), F_SETFD, 0).map(|_| ())
}

/// Adds seals to a memfd (`F_ADD_SEALS`).
pub(crate) fn add_seals(fd: i32, seals: usize) -> Result<(), Errno> {
    fcntl(fd, F_ADD_SEALS, seals).map(|_| ())
}

/// The seals on a memfd (`F_GET_SEALS`).
pub(crate) fn get_seals(fd: i32) -> Result<usize, Errno> {
    fcntl(fd, F_GET_SEALS, 0)
}

/// What kind of file a descriptor names, from `fstat`'s `st_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Regular,
    Socket,
    Pipe,
    CharDevice,
    Other,
}

/// The kind of file `fd` names.
///
/// # Errors
/// The kernel's error, e.g. [`Errno::EBADF`].
pub fn kind(fd: i32) -> Result<Kind, Errno> {
    // `struct stat` on x86-64 is 144 bytes; `st_mode` is the u32 at offset 24.
    let mut stat = [0u8; 144];
    // SAFETY: the kernel writes one `struct stat` (144 bytes on x86-64) into `stat`, borrowed
    // mutably for the call.
    let ret = unsafe { syscall6(SYS_FSTAT, [int(fd), stat.as_mut_ptr().addr(), 0, 0, 0, 0]) };
    check(ret)?;
    let mode = stat.get(24..28).and_then(|b| b.try_into().ok()).map_or(0, u32::from_ne_bytes);
    Ok(match mode & 0o170_000 {
        0o100_000 => Kind::Regular,
        0o140_000 => Kind::Socket,
        0o010_000 => Kind::Pipe,
        0o020_000 => Kind::CharDevice,
        _ => Kind::Other,
    })
}

/// `ftruncate(fd, len)`.
///
/// # Errors
/// The kernel's error.
pub(crate) fn ftruncate(fd: i32, len: usize) -> Result<(), Errno> {
    // SAFETY: integers only.
    let ret = unsafe { syscall6(SYS_FTRUNCATE, [int(fd), len, 0, 0, 0, 0]) };
    check(ret).map(|_| ())
}

/// The size of the file behind `fd`, by `lseek(fd, 0, SEEK_END)`. Moves the file offset.
///
/// # Errors
/// The kernel's error.
pub(crate) fn size_by_seek(fd: i32) -> Result<usize, Errno> {
    // `whence` for "from the end" (`<linux/fs.h>`).
    const SEEK_END: usize = 2;
    // SAFETY: integers only.
    let ret = unsafe { syscall6(SYS_LSEEK, [int(fd), 0, SEEK_END, 0, 0, 0]) };
    check(ret)
}

/// Takes ownership of a descriptor this module's caller just received from the kernel.
pub(crate) fn owned(fd: i32) -> std::os::fd::OwnedFd {
    use std::os::fd::FromRawFd;
    // SAFETY: called only on a descriptor fresh from `memfd_create`, which nothing else owns.
    unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) }
}

/// `mmap` protections and flags as x86-64 defines them: `<asm-generic/mman-common.h>`,
/// `<asm-generic/mman.h>` (`MAP_NORESERVE`) and `<linux/mman.h>` (`MAP_SHARED`, `MAP_PRIVATE`).
pub const PROT_READ: usize = 1;
pub const PROT_WRITE: usize = 2;
pub const MAP_SHARED: usize = 0x01;
pub const MAP_PRIVATE: usize = 0x02;
pub const MAP_ANONYMOUS: usize = 0x20;
pub const MAP_NORESERVE: usize = 0x4000;

/// A region this process mapped with `mmap(2)`. Nothing unmaps it: the render helper's mappings
/// live as long as the process (munmap is not allowed under the filter), so this crate has no
/// munmap at all and a slice over a mapping can never dangle.
#[derive(Debug)]
pub struct Mapping {
    addr: usize,
    len: usize,
}

impl Mapping {
    /// The first address of the region.
    #[must_use]
    pub fn addr(&self) -> usize {
        self.addr
    }

    /// The length of the region in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the region is empty (never, for a successful mapping).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// `mmap(NULL, len, prot, flags, fd, 0)`. Crate-private: a caller passing `MAP_FIXED` could
/// replace memory Rust still uses; the two callers pass fixed, safe flag sets.
///
/// # Errors
/// The kernel's error; [`Errno::EINVAL`] for a zero length.
pub(crate) fn mmap(len: usize, prot: usize, flags: usize, fd: i32) -> Result<Mapping, Errno> {
    if len == 0 {
        return Err(Errno::EINVAL);
    }
    // SAFETY: a null hint lets the kernel choose a fresh range, so no existing Rust memory is
    // replaced; integers only otherwise.
    let ret = unsafe { syscall6(SYS_MMAP, [0, len, prot, flags, int(fd), 0]) };
    check(ret).map(|addr| Mapping { addr, len })
}

/// A read-only view of a mapping whose contents no one can change: the caller has verified that
/// the backing memfd carries `F_SEAL_WRITE` (see `crate::memfd`).
pub(crate) fn sealed_bytes(mapping: &Mapping) -> &[u8] {
    let ptr = std::ptr::with_exposed_provenance::<u8>(mapping.addr);
    // SAFETY: `mapping` is a live read mapping of exactly `len` bytes made by `mmap`, and nothing
    // in this crate unmaps anything. Its memfd is sealed against writes, so no
    // process can change the bytes while this slice exists.
    unsafe { std::slice::from_raw_parts(ptr, mapping.len) }
}

/// A writable view of a shared mapping. Taking `&mut Mapping` makes it the only view in this
/// process while it lives; other processes (the X server reading a framebuffer) may read the
/// same pages, which is no concern of Rust's aliasing rules for this process.
pub(crate) fn shared_bytes_mut(mapping: &mut Mapping) -> &mut [u8] {
    let ptr = std::ptr::with_exposed_provenance_mut::<u8>(mapping.addr);
    // SAFETY: `mapping` is a live read-write mapping of exactly `len` bytes made by `mmap`, and
    // nothing in this crate unmaps anything; the `&mut` borrow of the mapping makes this the
    // only reference to its bytes in this process.
    unsafe { std::slice::from_raw_parts_mut(ptr, mapping.len) }
}

/// One descriptor for [`poll`]: `struct pollfd` of `<poll.h>`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

/// `poll` events (`<asm-generic/poll.h>`): data to read, an error, the other end hung up.
pub const POLLIN: i16 = 0x1;
pub const POLLERR: i16 = 0x8;
pub const POLLHUP: i16 = 0x10;

/// `poll(2)`: waits until one of `fds` is ready or `timeout_ms` passes (negative: no limit);
/// returns how many are ready, each with its `revents` set. The viewer's one wait: for the X
/// server, the helper and the clock together.
///
/// # Errors
/// The kernel's error; [`Errno::EINTR`] when a signal interrupted the wait (call again).
pub fn poll(fds: &mut [PollFd], timeout_ms: i32) -> Result<usize, Errno> {
    // SAFETY: the kernel reads and writes `fds.len()` `struct pollfd`s at `fds`, whose layout
    // `PollFd` matches (`repr(C)`: i32, i16, i16), borrowed mutably for the call.
    let ret = unsafe {
        syscall6(SYS_POLL, [fds.as_mut_ptr().addr(), fds.len(), int(timeout_ms), 0, 0, 0])
    };
    check(ret)
}

/// Arranges for `command`'s child to receive `fd` as descriptor `target`, after its standard
/// descriptors are set up and just before it runs the program: the child's `dup2(fd, target)`,
/// whose copy does not close on exec. `fd` must stay open until the spawn; if it is closed or
/// its number reused by then, the child gets the wrong file or none, and the spawn fails or the
/// child's own checks (seals) refuse it, but nothing unsound happens.
pub fn give_descriptor(
    command: &mut std::process::Command,
    fd: std::os::fd::BorrowedFd<'_>,
    target: i32,
) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let source = fd.as_raw_fd();
    let hook = move || {
        // dup2 onto itself does nothing, close-on-exec included: then clear the flag instead.
        let ret = if source == target {
            fcntl(source, F_SETFD, 0).map(|_| 0)
        } else {
            // SAFETY: integers only; dup2 is async-signal-safe, as code between fork and exec
            // must be.
            check(unsafe { syscall6(SYS_DUP2, [int(source), int(target), 0, 0, 0, 0]) })
        };
        ret.map(|_| ()).map_err(|e| std::io::Error::from_raw_os_error(e.0))
    };
    // SAFETY: the hook runs in the forked child before exec and only makes one raw syscall: it
    // allocates nothing, takes no lock, and touches no memory shared with the parent.
    unsafe { command.pre_exec(hook) };
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    use super::{
        Errno, Kind, POLLHUP, POLLIN, PollFd, Rlimit, SYS_PRCTL, inherit_on_exec, kill_with_parent,
        kind, poll, set_not_dumpable, set_rlimit, syscall6,
    };

    /// `prctl(PR_GET_DUMPABLE)` (3), which returns the flag.
    fn dumpable() -> isize {
        // SAFETY: integers only; PR_GET_DUMPABLE takes no pointer.
        unsafe { syscall6(SYS_PRCTL, [3, 0, 0, 0, 0, 0]) }
    }

    /// `prctl(PR_GET_PDEATHSIG)` (2), which writes the signal through its pointer argument.
    fn parent_death_signal() -> i32 {
        let mut signal = 0i32;
        // SAFETY: the kernel writes one int to `signal`, which lives for the call.
        let ret = unsafe { syscall6(SYS_PRCTL, [2, (&raw mut signal).addr(), 0, 0, 0, 0]) };
        assert_eq!(ret, 0);
        signal
    }

    // Each test runs in its own process (nextest), so changing this process's settings is safe.

    #[test]
    fn the_process_settings_take_effect() {
        assert_eq!(dumpable(), 1);
        set_not_dumpable().unwrap();
        assert_eq!(dumpable(), 0);
        assert_eq!(parent_death_signal(), 0);
        kill_with_parent().unwrap();
        assert_eq!(parent_death_signal(), 9, "SIGKILL");
        // RLIMIT_CORE (4) to nothing.
        set_rlimit(4, Rlimit { soft: 0, hard: 0 }).unwrap();
        #[expect(clippy::disallowed_methods, reason = "a test reads its own limits")]
        let limits = std::fs::read_to_string("/proc/self/limits").unwrap();
        let core = limits.lines().find(|l| l.starts_with("Max core file size")).unwrap();
        assert_eq!(
            core.split_whitespace().skip(4).take(2).collect::<Vec<_>>(),
            ["0", "0"],
            "{core}"
        );
    }

    #[test]
    fn a_descriptor_made_inheritable_reaches_a_child() {
        let fd = crate::memfd::create_sealed(b"inherit\0", b"x").unwrap();
        let probe = |fd: i32| {
            std::process::Command::new("sh")
                .args(["-c", &format!("test -e /proc/self/fd/{fd}")])
                .status()
                .unwrap()
                .success()
        };
        assert!(!probe(fd.as_raw_fd()), "close-on-exec by default");
        inherit_on_exec(std::os::fd::AsFd::as_fd(&fd)).unwrap();
        assert!(probe(fd.as_raw_fd()));
    }

    #[test]
    fn descriptors_are_told_apart() {
        #[expect(clippy::disallowed_methods, reason = "a test opens /dev/null for its kind")]
        let null = std::fs::File::options().write(true).open("/dev/null").unwrap();
        assert_eq!(kind(null.as_raw_fd()), Ok(Kind::CharDevice));
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(kind(a.as_raw_fd()), Ok(Kind::Socket));
        let memfd = crate::memfd::create_sealed(b"kind\0", b"x").unwrap();
        assert_eq!(kind(memfd.as_raw_fd()), Ok(Kind::Regular));
        let mut child = std::process::Command::new("true")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pipe = child.stdout.take().unwrap();
        assert_eq!(kind(pipe.as_raw_fd()), Ok(Kind::Pipe));
        child.wait().unwrap();
        assert_eq!(Errno(9).to_string(), "errno 9");
    }

    #[test]
    fn poll_reports_data_and_hang_ups_and_times_out() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let mut fds = [PollFd { fd: b.as_raw_fd(), events: POLLIN, revents: 0 }];
        assert_eq!(poll(&mut fds, 0), Ok(0), "nothing yet");
        a.write_all(b"x").unwrap();
        assert_eq!(poll(&mut fds, 1000), Ok(1));
        assert_eq!(fds[0].revents & POLLIN, POLLIN);
        drop(a);
        let mut fds = [PollFd { fd: b.as_raw_fd(), events: POLLIN, revents: 0 }];
        assert_eq!(poll(&mut fds, 1000), Ok(1));
        assert_eq!(fds[0].revents & POLLHUP, POLLHUP);
    }
}
