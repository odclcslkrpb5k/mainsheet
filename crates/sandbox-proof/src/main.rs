//! The sandbox proof (docs/plan.md §5, M0). Each case runs in a child that locks itself down
//! exactly as the render helper will, then does one thing; the parent checks the outcome.
//!
//!   mainsheet-sandbox-proof suite      run every case; exit 1 if any outcome is not the expected
//!   mainsheet-sandbox-proof timing N   N spawns of the baseline case: spawn-to-ready and total
//!
//! The protocol is the helper's: the document arrives on stdin as a sealed memfd; stdout is a
//! socket to the parent; stderr is a pipe the parent reads. The child reports `READY fds=...`
//! once confined; the parent confirms in `/proc/<pid>/status` that the child runs in seccomp
//! filter mode with exactly one filter more than the parent, then sends one byte to go.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use mainsheet_sandbox::lockdown::{self, Limits};
use mainsheet_sandbox::memfd::{self, SealedDocument};
use mainsheet_sandbox::sys::Kind;
use mainsheet_sandbox::{Arena, sys};

#[global_allocator]
static ARENA: Arena = Arena::new();

// The heap the proof's helper reserves before lockdown. The out-of-memory cases ask for twice
// this, which must fail inside the arena, never reach the kernel.
const ARENA_BYTES: usize = 256 << 20;
// SIGSYS's number on x86-64 (`<asm/signal.h>`): how the seccomp filter kills.
const SIGSYS: i32 = 31;
// A stand-in document: the proof checks that it arrives sealed, not what it says.
const DOCUMENT: &[u8] = b"%PDF-1.7\n% mainsheet sandbox proof\n%%EOF\n";

/// What a case must end in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// Exits with 0, its report starting with this text.
    Reports(&'static str),
    /// Exits with 0 through `exit_group` and reports nothing.
    ExitsSilently,
    /// Killed by SIGSYS: the syscall it needed is not allowed.
    Killed,
    /// Either; recorded, not judged (depends on the host's clock source).
    Either,
    /// Refuses to lock down at all: the descriptors handed to it are not the expected kinds.
    Refuses,
}

struct Case {
    name: &'static str,
    expect: Expect,
    why: &'static str,
}

const fn case(name: &'static str, expect: Expect, why: &'static str) -> Case {
    Case { name, expect, why }
}

const CASES: &[Case] = &[
    case("baseline", Expect::Reports("ok"), "heap, BTreeMap, String, the sealed document"),
    case("catch-unwind", Expect::Reports("caught"), "a panic is contained by catch_unwind"),
    case("backtrace", Expect::Reports("caught"), "RUST_BACKTRACE=1: the hook takes no backtrace"),
    case("overflow", Expect::Reports("caught"), "overflow-checks panic, contained"),
    case("oom-fallible", Expect::Reports("refused"), "try_reserve past the arena is an Err"),
    case("oom-infallible", Expect::Killed, "an infallible allocation failure aborts: killed"),
    case("leaked-fd", Expect::Reports("ok"), "an inherited descriptor is closed before lockdown"),
    case("write-fd3", Expect::Killed, "write is allowed on descriptors 0-2 only"),
    case("hashmap", Expect::Killed, "RandomState calls getrandom: killed (banned type)"),
    case("open", Expect::Killed, "opening a file is not possible"),
    case("socket", Expect::Killed, "no network: the socket syscall is not possible (DP-7)"),
    case("process-exit", Expect::ExitsSilently, "exit_group is allowed: a normal exit works"),
    case("instant", Expect::Either, "clock_gettime: vDSO survives, a real syscall dies"),
    case("stderr-null", Expect::Refuses, "stderr not a pipe (a device, like a terminal): refused"),
];

/// The one sanctioned stdout path of this binary.
#[expect(clippy::disallowed_methods, reason = "this binary's one output function")]
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ignored = writeln!(out, "{line}");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["child", case, parent] => parent.parse().map_or(ExitCode::from(2), |p| child(case, p)),
        ["suite"] => suite(),
        ["timing", n] => n.parse().map_or(ExitCode::from(2), timing),
        ["matrix", from, to] => match (from.parse(), to.parse()) {
            (Ok(from), Ok(to)) => report_matrix(from..=to),
            _ => ExitCode::from(2),
        },
        _ => {
            say("usage: mainsheet-sandbox-proof suite | timing N");
            ExitCode::from(2)
        }
    }
}

// --- the child: the render helper's lockdown, then one case ------------------------------------

fn child(case: &str, parent: u32) -> ExitCode {
    // First thing: no descriptor beyond the standard three survives from the parent.
    #[expect(unsafe_code, reason = "close_inherited: nothing of ours owns a descriptor yet")]
    // SAFETY: this is the first statement of the child's work; it has opened nothing, and Rust's
    // runtime holds no descriptor, so no object owns any descriptor above 2.
    let closed = unsafe { sys::close_inherited(2) };
    if closed.is_err() {
        return ExitCode::from(6);
    }
    // `ready` is formatted before the write, while the heap is the arena's; nothing here needs a
    // syscall the filter refuses.
    let line = match lock_down(parent) {
        Ok((document, fds)) => {
            let ready = format!("READY fds={fds}\n");
            if sys::write_all(1, ready.as_bytes()).is_err() {
                sys::exit(4);
            }
            let mut go = [0u8; 1];
            if sys::read(1, &mut go) != Ok(1) {
                sys::exit(5);
            }
            run_case(case, document.bytes())
        }
        Err(e) => format!("lockdown failed: {e}\n"),
    };
    let _ignored = sys::write_all(1, line.as_bytes());
    sys::exit(0)
}

fn lock_down(parent: u32) -> Result<(SealedDocument, String), String> {
    ARENA.reserve(ARENA_BYTES).map_err(|e| format!("arena: {e}"))?;
    let document =
        SealedDocument::map(std::io::stdin().as_fd()).map_err(|e| format!("document: {e}"))?;
    lockdown::prepare(parent, Limits { address_space: 1 << 30, cpu_seconds: 10 })
        .map_err(|e| e.to_string())?;
    // The document memfd on stdin, the control socket on stdout, a pipe for stderr: nothing else,
    // and no terminal anywhere.
    lockdown::check_descriptors(&[(0, Kind::Regular), (1, Kind::Socket), (2, Kind::Pipe)])
        .map_err(|e| e.to_string())?;
    let fds = (0..1024).filter(|&fd| sys::is_open(fd)).map(|fd| fd.to_string());
    let fds = fds.collect::<Vec<_>>().join(",");
    lockdown::set_not_dumpable().map_err(|e| e.to_string())?;
    lockdown::prepare_panics(2);
    lockdown::confine().map_err(|e| e.to_string())?;
    Ok((document, fds))
}

#[expect(clippy::panic, reason = "the panic cases panic on purpose")]
fn run_case(case: &str, document: &[u8]) -> String {
    match case {
        "baseline" | "leaked-fd" => {
            let mut words = std::collections::BTreeMap::new();
            for word in document.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty()) {
                *words.entry(String::from_utf8_lossy(word).into_owned()).or_insert(0u32) += 1;
            }
            let sum = document.iter().fold(0u32, |s, &b| s.wrapping_mul(31).wrapping_add(b.into()));
            format!("ok {} bytes, {} words, sum {sum:08x}\n", document.len(), words.len())
        }
        "catch-unwind" | "backtrace" => {
            let r = std::panic::catch_unwind(|| panic!("planted"));
            if r.is_err() { "caught\n".to_owned() } else { "not caught\n".to_owned() }
        }
        "overflow" => {
            let r = std::panic::catch_unwind(|| {
                #[expect(clippy::arithmetic_side_effects, reason = "the overflow is the case")]
                let v = std::hint::black_box(u8::MAX) + std::hint::black_box(1u8);
                v
            });
            if r.is_err() { "caught\n".to_owned() } else { "no overflow panic\n".to_owned() }
        }
        "oom-fallible" => {
            let mut v: Vec<u8> = Vec::new();
            if v.try_reserve(ARENA_BYTES * 2).is_err() {
                "refused\n".to_owned()
            } else {
                "granted\n".to_owned()
            }
        }
        "oom-infallible" => {
            let v = vec![1u8; ARENA_BYTES * 2];
            format!("granted {}\n", std::hint::black_box(v).len())
        }
        "write-fd3" => format!("write to 3 returned {:?}\n", sys::write(3, b"x")),
        "hashmap" => {
            #[expect(clippy::disallowed_types, reason = "the case proves why it is banned")]
            let mut m = std::collections::HashMap::new();
            m.insert(1u8, 2u8);
            format!("hashmap survived {}\n", m.len())
        }
        "open" => {
            #[expect(clippy::disallowed_methods, reason = "the case proves it cannot happen")]
            let r = std::fs::File::open("/etc/hostname");
            format!("open returned {}\n", r.is_ok())
        }
        "socket" => {
            let r = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], 9)),
                Duration::from_secs(1),
            );
            format!("connect returned {}\n", r.is_ok())
        }
        "process-exit" =>
        {
            #[expect(clippy::disallowed_methods, reason = "the case proves exit_group works")]
            std::process::exit(0)
        }
        "instant" => {
            #[expect(clippy::disallowed_types, reason = "the case records the host's clock")]
            let t = std::time::Instant::now();
            format!("instant survived {:?}\n", std::hint::black_box(t).elapsed().as_nanos() > 0)
        }
        other => match other.strip_prefix("syscall:") {
            Some(spec) => attempt(spec),
            None => format!("unknown case {other}\n"),
        },
    }
}

/// One entry of the syscall matrix: `x86_64:NR` or `i386:NR`, attempted with poison arguments.
/// Reaching the line after the attempt means the filter let it through.
fn attempt(spec: &str) -> String {
    let parsed = spec.split_once(':').and_then(|(abi, nr)| Some((abi, nr.parse::<usize>().ok()?)));
    let Some((abi, nr)) = parsed else { return format!("bad matrix entry {spec}\n") };
    let abi = if abi == "i386" { sys::Abi::I386 } else { sys::Abi::X86_64 };
    #[expect(
        unsafe_code,
        reason = "the matrix attempts raw syscalls, confined, with poison arguments"
    )]
    // SAFETY: this runs only in the confined child (after lock_down), where the filter kills
    // the process before the kernel runs any call outside the allowlist; the arguments are
    // poison values no call can use.
    let returned = unsafe { sys::attempt_poisoned_on(abi, nr) };
    format!("syscall {spec} returned {returned}\n")
}

// SIGILL's number on x86-64 (`<asm/signal.h>`): what `uretprobe` raises outside a trampoline.
const SIGILL: i32 = 4;

/// The syscall matrix: every x86-64 number `0..=460` but the five allowed, the x32 forms of the
/// allowed ones, and the i386 ABI's `read`, `write`, `exit` and `exit_group`. Each attempt, from a
/// confined child, must end in SIGSYS before the kernel runs it, except the two the kernel
/// passes through every filter (see below).
fn matrix(numbers: std::ops::RangeInclusive<usize>) -> Result<usize, String> {
    let allowed = [0usize, 1, 15, 60, 231];
    let mut specs: Vec<String> =
        numbers.filter(|nr| !allowed.contains(nr)).map(|nr| format!("x86_64:{nr}")).collect();
    specs.extend(allowed.iter().map(|nr| format!("x86_64:{}", nr | 0x4000_0000)));
    specs.extend([3usize, 4, 1, 252].iter().map(|nr| format!("i386:{nr}")));
    let mut wrong = Vec::new();
    for spec in &specs {
        let run = spawn(&format!("syscall:{spec}"))?;
        let as_expected = match spec.as_str() {
            // The kernel passes uretprobe and uprobe through every seccomp filter, by design, for
            // uprobe trampolines. Called from anywhere else they do nothing: uretprobe raises
            // SIGILL and uprobe returns -ENXIO. Pinned exactly, so a kernel that ever gives
            // them an effect here fails the gate.
            "x86_64:335" => run.signal == Some(SIGILL) && run.report.is_empty(),
            "x86_64:336" => run.exit == Some(0) && run.report == "syscall x86_64:336 returned -6",
            _ => run.signal == Some(SIGSYS) && run.report.is_empty(),
        };
        if !(as_expected && run.confined) {
            wrong.push(format!(
                "{spec}: exit {:?} signal {:?} report {:?}",
                run.exit, run.signal, run.report
            ));
        }
    }
    if !wrong.is_empty() {
        return Err(format!(
            "{} of {} not killed by the filter: {}",
            wrong.len(),
            specs.len(),
            wrong.join("; ")
        ));
    }
    Ok(specs.len())
}

// --- the parent: spawn, verify the lockdown, judge ------------------------------------------

struct Run {
    ready: String,
    report: String,
    stderr: String,
    exit: Option<i32>,
    signal: Option<i32>,
    confined: bool,
    spawn_to_ready_us: u128,
    total_us: u128,
}

#[expect(clippy::disallowed_types, reason = "the parent times the child; it is not the helper")]
type Clock = std::time::Instant;

/// A sealed memfd without close-on-exec, as a careless parent might leak one into a child.
fn leaked_descriptor() -> Result<OwnedFd, String> {
    let fd = memfd::create_sealed(b"leak\0", b"x").map_err(|e| e.to_string())?;
    sys::inherit_on_exec(fd.as_fd()).map_err(|e| e.to_string())?;
    Ok(fd)
}

fn spawn(case: &str) -> Result<Run, String> {
    let started = Clock::now();
    let document = memfd::create_sealed(b"document\0", DOCUMENT).map_err(|e| e.to_string())?;
    let _leak = if case == "leaked-fd" { Some(leaked_descriptor()?) } else { None };
    let (mut ours, theirs) = UnixStream::pair().map_err(|e| e.to_string())?;
    ours.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(exe);
    command
        .args(["child", case, &std::process::id().to_string()])
        .env_clear()
        .stdin(Stdio::from(document))
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(if case == "stderr-null" { Stdio::null() } else { Stdio::piped() });
    if case == "backtrace" {
        command.env("RUST_BACKTRACE", "1");
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    // The command holds the child's ends of the socket and the document; without this the
    // parent would never see the socket close.
    drop(command);

    // The whole exchange has one deadline, and every path below ends in kill and wait, so the
    // gate cannot hang on a child that stalls or trickles.
    let deadline = Duration::from_secs(30);
    let mut ready = Vec::new();
    let mut byte = [0u8; 1];
    while started.elapsed() < deadline && matches!(ours.read(&mut byte), Ok(1)) {
        ready.extend_from_slice(&byte);
        if byte == *b"\n" {
            break;
        }
    }
    let spawn_to_ready_us = started.elapsed().as_micros();
    let confined = is_confined(child.id());
    if confined {
        let _ignored = ours.write_all(b"G");
    } else {
        // An unconfined child must never run its case; it would wait for the go-ahead for ever.
        let _ignored = child.kill();
    }
    let mut report = Vec::new();
    let mut chunk = [0u8; 256];
    while started.elapsed() < deadline {
        match ours.read(&mut chunk) {
            Ok(n) if n > 0 => report.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            _ => break,
        }
    }
    let report = String::from_utf8_lossy(&report).into_owned();
    // The socket closed (the child exited) or the read deadline passed: either way the child
    // must not outlive this point, or waiting for it below could hang the gate.
    let _ignored = child.kill();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ignored = pipe.read_to_string(&mut stderr);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    Ok(Run {
        ready: String::from_utf8_lossy(&ready).trim_end().to_owned(),
        report: report.trim_end().to_owned(),
        stderr: stderr.trim_end().to_owned(),
        exit: status.code(),
        signal: status.signal(),
        confined,
        spawn_to_ready_us,
        total_us: started.elapsed().as_micros(),
    })
}

/// The `Seccomp:` mode and `Seccomp_filters:` count of a process's status (mode 2 is filter).
fn seccomp_of(pid: &str) -> Option<(String, u32)> {
    #[expect(clippy::disallowed_methods, reason = "the trusted parent reads /proc, not a document")]
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let field =
        |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).map(|v| v.trim().to_owned());
    Some((field("Seccomp:")?, field("Seccomp_filters:")?.parse().ok()?))
}

/// The child runs in filter mode with exactly one filter more than this process: ours.
fn is_confined(pid: u32) -> bool {
    match (seccomp_of("self"), seccomp_of(&pid.to_string())) {
        (Some((_, parent)), Some((mode, child))) => {
            mode == "2" && Some(child) == parent.checked_add(1)
        }
        _ => false,
    }
}

fn judge(case: &Case, run: &Run) -> Result<(), String> {
    if case.expect == Expect::Refuses {
        return if run.ready.starts_with("lockdown failed: unexpected descriptors") {
            Ok(())
        } else {
            Err(format!("wanted a refusal to lock down; the ready line was {:?}", run.ready))
        };
    }
    if run.ready != "READY fds=0,1,2" {
        return Err(format!(
            "ready line was {:?}, wanted \"READY fds=0,1,2\" (exit {:?} signal {:?} report {:?})",
            run.ready, run.exit, run.signal, run.report
        ));
    }
    if !run.confined {
        return Err("the child was not under its seccomp filter when it said READY".to_owned());
    }
    let got = || format!("exit {:?} signal {:?} report {:?}", run.exit, run.signal, run.report);
    let ok = match case.expect {
        Expect::Reports(prefix) => run.exit == Some(0) && run.report.starts_with(prefix),
        Expect::ExitsSilently => run.exit == Some(0) && run.report.is_empty(),
        Expect::Killed => run.signal == Some(SIGSYS) && run.report.is_empty(),
        Expect::Either => run.signal == Some(SIGSYS) || run.exit == Some(0),
        Expect::Refuses => false,
    };
    if ok { Ok(()) } else { Err(format!("wanted {:?}; got {}", case.expect, got())) }
}

fn suite() -> ExitCode {
    let mut failed = false;
    for case in CASES {
        match spawn(case.name) {
            Ok(run) => {
                let outcome = match (run.exit, run.signal) {
                    (Some(code), _) => format!("exit {code}"),
                    (None, Some(sig)) => format!("signal {sig}"),
                    (None, None) => "unknown".to_owned(),
                };
                match judge(case, &run) {
                    Ok(()) => say(&format!(
                        "ok    {:<15} {:<9} {:>6} us  {} [{}]",
                        case.name, outcome, run.spawn_to_ready_us, case.why, run.report
                    )),
                    Err(why) => {
                        failed = true;
                        say(&format!("FAIL  {:<15} {why}", case.name));
                        if !run.stderr.is_empty() {
                            say(&format!("      stderr: {}", run.stderr));
                        }
                    }
                }
            }
            Err(e) => {
                failed = true;
                say(&format!("FAIL  {:<15} could not run: {e}", case.name));
            }
        }
    }
    if report_matrix(0..=460) != ExitCode::SUCCESS {
        failed = true;
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn timing(n: usize) -> ExitCode {
    let mut ready = Vec::new();
    let mut total = Vec::new();
    for _ in 0..n {
        match spawn("baseline") {
            Ok(run) if run.exit == Some(0) => {
                ready.push(run.spawn_to_ready_us);
                total.push(run.total_us);
            }
            Ok(run) => {
                say(&format!("baseline failed: {:?} {:?}", run.exit, run.report));
                return ExitCode::FAILURE;
            }
            Err(e) => {
                say(&format!("could not run: {e}"));
                return ExitCode::FAILURE;
            }
        }
    }
    let stats = |v: &mut Vec<u128>| {
        v.sort_unstable();
        let at = |q: usize| v.get(v.len().saturating_mul(q) / 100).copied().unwrap_or(0);
        (at(50), at(90))
    };
    let (r50, r90) = stats(&mut ready);
    let (t50, t90) = stats(&mut total);
    say(&format!(
        "n={n} spawn-to-ready median {r50} us p90 {r90} us; total median {t50} us p90 {t90} us"
    ));
    ExitCode::SUCCESS
}

fn report_matrix(numbers: std::ops::RangeInclusive<usize>) -> ExitCode {
    match matrix(numbers) {
        Ok(n) => {
            say(&format!(
                "ok    syscall matrix: {n} attempts from a confined child, all killed (SIGSYS) but uretprobe (SIGILL) and uprobe (-ENXIO), which the kernel passes through"
            ));
            ExitCode::SUCCESS
        }
        Err(why) => {
            say(&format!("FAIL  syscall matrix: {why}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CASES, Case, Expect, Run, SIGSYS, judge};

    fn run(exit: Option<i32>, signal: Option<i32>, report: &str) -> Run {
        Run {
            ready: "READY fds=0,1,2".to_owned(),
            report: report.to_owned(),
            stderr: String::new(),
            exit,
            signal,
            confined: true,
            spawn_to_ready_us: 0,
            total_us: 0,
        }
    }

    fn case(expect: Expect) -> Case {
        Case { name: "t", expect, why: "" }
    }

    #[test]
    fn a_kill_must_be_sigsys_with_nothing_reported() {
        let killed = case(Expect::Killed);
        assert!(judge(&killed, &run(None, Some(SIGSYS), "")).is_ok());
        assert!(judge(&killed, &run(None, Some(9), "")).is_err(), "SIGKILL is not a filter kill");
        assert!(judge(&killed, &run(Some(0), None, "open returned false")).is_err());
    }

    #[test]
    fn a_report_must_match_and_exit_cleanly() {
        let reports = case(Expect::Reports("caught"));
        assert!(judge(&reports, &run(Some(0), None, "caught")).is_ok());
        assert!(judge(&reports, &run(Some(0), None, "not caught")).is_err());
        assert!(judge(&reports, &run(None, Some(SIGSYS), "")).is_err());
    }

    #[test]
    fn an_extra_descriptor_or_a_missing_filter_fails_every_case() {
        let mut leaked = run(Some(0), None, "ok");
        leaked.ready = "READY fds=0,1,2,5".to_owned();
        assert!(judge(&case(Expect::Reports("ok")), &leaked).is_err());
        let mut unconfined = run(Some(0), None, "ok");
        unconfined.confined = false;
        assert!(judge(&case(Expect::Reports("ok")), &unconfined).is_err());
    }

    #[test]
    fn the_hazards_that_must_be_killed_are_listed() {
        for name in ["hashmap", "open", "socket", "write-fd3", "oom-infallible"] {
            let case = CASES.iter().find(|c| c.name == name).unwrap();
            assert_eq!(case.expect, Expect::Killed, "{name}");
        }
    }
}
