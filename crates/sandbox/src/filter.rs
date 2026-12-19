//! The render helper's seccomp filter (docs/plan.md §5).
//!
//! `SECCOMP_MODE_STRICT` was the plan, but the kernel refuses it in any process that already runs
//! under a seccomp filter (a container, a systemd unit with `SystemCallFilter=`, a snap, a child
//! of a browser): a process may not change seccomp mode. So the helper installs this filter
//! instead, which stacks on any filter it inherits and allows strictly less than strict mode:
//!
//! - `read` and `write`, on descriptors 0, 1 and 2 only (strict mode allows any descriptor);
//! - `exit`, `exit_group` and `rt_sigreturn`;
//! - nothing else: any other syscall, any other descriptor, or another syscall ABI (x32, i386)
//!   kills the process with SIGSYS, which tells the viewer a confinement violation from an OOM
//!   kill (SIGKILL).

/// One classic-BPF instruction, as `struct sock_filter`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// `BPF_LD | BPF_W | BPF_ABS`: load the 32-bit word at offset `k` of `struct seccomp_data`.
pub const LD_ABS_W: u16 = 0x20;
/// `BPF_JMP | BPF_JEQ | BPF_K`.
pub const JEQ: u16 = 0x15;
/// `BPF_JMP | BPF_JGT | BPF_K`.
pub const JGT: u16 = 0x25;
/// `BPF_RET | BPF_K`.
pub const RET: u16 = 0x06;

/// Filter verdicts from `<linux/seccomp.h>` (`SECCOMP_RET_KILL_PROCESS`, `SECCOMP_RET_ALLOW`),
/// and x86-64's audit architecture from `<linux/audit.h>`: `EM_X86_64` (62) with the 64-bit and
/// little-endian flags (`0x8000_0000 | 0x4000_0000`).
pub const RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const RET_ALLOW: u32 = 0x7fff_0000;
pub const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

/// Offsets into `struct seccomp_data`: `nr`, `arch`, then `args[0]` as two little-endian words.
pub const OFFSET_NR: u32 = 0;
pub const OFFSET_ARCH: u32 = 4;
pub const OFFSET_ARG0_LOW: u32 = 16;
pub const OFFSET_ARG0_HIGH: u32 = 20;

/// x86-64 system call numbers (`arch/x86/entry/syscalls/syscall_64.tbl`): the five the render
/// helper keeps.
pub const NR_READ: u32 = 0;
pub const NR_WRITE: u32 = 1;
pub const NR_RT_SIGRETURN: u32 = 15;
pub const NR_EXIT: u32 = 60;
pub const NR_EXIT_GROUP: u32 = 231;

/// The highest descriptor `read` and `write` may use.
pub const HIGHEST_FD: u32 = 2;

const fn ins(code: u16, jt: u8, jf: u8, k: u32) -> Instruction {
    Instruction { code, jt, jf, k }
}

/// The filter program. Jumps are relative to the next instruction; the layout is fixed, so the
/// offsets are written out and checked by the interpreter in the tests below.
pub const PROGRAM: [Instruction; 15] = [
    /* 0 */ ins(LD_ABS_W, 0, 0, OFFSET_ARCH),
    /* 1 */ ins(JEQ, 0, 12, AUDIT_ARCH_X86_64), // not x86-64: kill (14)
    /* 2 */ ins(LD_ABS_W, 0, 0, OFFSET_NR),
    /* 3 */ ins(JEQ, 9, 0, NR_EXIT), // allow (13)
    /* 4 */ ins(JEQ, 8, 0, NR_EXIT_GROUP), // allow (13)
    /* 5 */ ins(JEQ, 7, 0, NR_RT_SIGRETURN), // allow (13)
    /* 6 */ ins(JEQ, 2, 0, NR_READ), // check the descriptor (9)
    /* 7 */ ins(JEQ, 1, 0, NR_WRITE), // check the descriptor (9)
    /* 8 */ ins(RET, 0, 0, RET_KILL_PROCESS),
    /* 9 */ ins(LD_ABS_W, 0, 0, OFFSET_ARG0_HIGH),
    /* 10 */ ins(JEQ, 0, 3, 0), // high word set: kill (14)
    /* 11 */ ins(LD_ABS_W, 0, 0, OFFSET_ARG0_LOW),
    /* 12 */ ins(JGT, 1, 0, HIGHEST_FD), // above 2: kill (14)
    /* 13 */ ins(RET, 0, 0, RET_ALLOW),
    /* 14 */ ins(RET, 0, 0, RET_KILL_PROCESS),
];

#[cfg(test)]
mod tests {
    use super::{
        AUDIT_ARCH_X86_64, Instruction, JEQ, JGT, LD_ABS_W, NR_EXIT, NR_EXIT_GROUP, NR_READ,
        NR_RT_SIGRETURN, NR_WRITE, PROGRAM, RET, RET_ALLOW, RET_KILL_PROCESS,
    };

    /// A classic-BPF interpreter for the four instructions the filter uses, over a
    /// `struct seccomp_data`. Unknown instructions, loads out of range and running off the end
    /// fail the test.
    #[expect(clippy::arithmetic_side_effects, reason = "test interpreter over a fixed program")]
    fn run(program: &[Instruction], arch: u32, nr: u32, arg0: u64) -> u32 {
        let mut data = [0u8; 64];
        data[0..4].copy_from_slice(&nr.to_le_bytes());
        data[4..8].copy_from_slice(&arch.to_le_bytes());
        data[16..24].copy_from_slice(&arg0.to_le_bytes());
        let mut acc = 0u32;
        let mut pc = 0usize;
        loop {
            let i = program[pc];
            pc += 1;
            match i.code {
                LD_ABS_W => {
                    let at = usize::try_from(i.k).unwrap();
                    acc = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                }
                JEQ => pc += usize::from(if acc == i.k { i.jt } else { i.jf }),
                JGT => pc += usize::from(if acc > i.k { i.jt } else { i.jf }),
                RET => return i.k,
                other => panic!("unexpected instruction {other:#x}"),
            }
        }
    }

    fn verdict(arch: u32, nr: u32, arg0: u64) -> u32 {
        run(&PROGRAM, arch, nr, arg0)
    }

    #[test]
    fn allows_only_reads_and_writes_on_the_three_standard_descriptors() {
        for fd in 0..=2 {
            assert_eq!(verdict(AUDIT_ARCH_X86_64, NR_READ, fd), RET_ALLOW, "read {fd}");
            assert_eq!(verdict(AUDIT_ARCH_X86_64, NR_WRITE, fd), RET_ALLOW, "write {fd}");
        }
        for fd in [3, 4, 255, 1 << 31, u64::from(u32::MAX), 1 << 32, (1 << 32) | 1, u64::MAX] {
            assert_eq!(verdict(AUDIT_ARCH_X86_64, NR_READ, fd), RET_KILL_PROCESS, "read {fd}");
            assert_eq!(verdict(AUDIT_ARCH_X86_64, NR_WRITE, fd), RET_KILL_PROCESS, "write {fd}");
        }
    }

    #[test]
    fn allows_exits_and_sigreturn_whatever_the_arguments() {
        for nr in [NR_EXIT, NR_EXIT_GROUP, NR_RT_SIGRETURN] {
            for arg in [0, 7, u64::MAX] {
                assert_eq!(verdict(AUDIT_ARCH_X86_64, nr, arg), RET_ALLOW, "nr {nr} arg {arg}");
            }
        }
    }

    #[test]
    fn kills_every_other_syscall() {
        let allowed = [NR_READ, NR_WRITE, NR_RT_SIGRETURN, NR_EXIT, NR_EXIT_GROUP];
        // Every x86-64 syscall number and then some, plus the x32 ABI's numbers for read/write.
        for nr in (0..600).chain([0x4000_0000, 0x4000_0001, u32::MAX]) {
            if allowed.contains(&nr) {
                continue;
            }
            assert_eq!(verdict(AUDIT_ARCH_X86_64, nr, 1), RET_KILL_PROCESS, "nr {nr}");
        }
    }

    #[test]
    fn kills_other_architectures_even_for_allowed_numbers() {
        // `EM_386` (3) with the little-endian flag, from `<linux/audit.h>`: 32-bit x86.
        const AUDIT_ARCH_I386: u32 = 0x4000_0003;
        for nr in [NR_READ, NR_WRITE, NR_EXIT] {
            assert_eq!(verdict(AUDIT_ARCH_I386, nr, 1), RET_KILL_PROCESS);
            assert_eq!(verdict(0, nr, 1), RET_KILL_PROCESS);
        }
    }
}
