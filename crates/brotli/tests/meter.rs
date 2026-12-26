//! What a unit of work costs: about the same, whatever a stream does. A caller pays a unit for each byte read and
//! written, and what [`decode_metered`] charges; if some stream cost much more than it is charged, its caller's
//! allowance would not bound the time.
#![expect(clippy::unwrap_used, reason = "a failure is a test failure")]

mod support;

use std::time::Duration;

use mainsheet_brotli::decode_metered;
use support::{Writer, command, distance};

/// The time this thread has run, which another's work does not add to; in nanoseconds, from the kernel.
#[expect(clippy::disallowed_methods, reason = "a test reads its own clock")]
fn on_cpu() -> Duration {
    std::thread::yield_now();
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    Duration::from_nanos(stat.split_whitespace().next().unwrap().parse().unwrap())
}

/// Units that are spent on each class, or more; and how much dearer a unit may be in one than in another.
const UNITS: u64 = 1 << 21;
const MOST: f64 = 16.0;

/// `n` meta-blocks that `one` writes.
fn repeated(n: usize, one: impl Fn(&mut Writer)) -> Vec<u8> {
    let mut w = Writer::new();
    for _ in 0..n {
        one(&mut w);
    }
    w.last().finish()
}

/// The header of 256 types of blocks (eight bits of flags, 255 and the least, 1) with codes of one symbol each,
/// which take no bits.
fn types(w: &mut Writer, size: u32) {
    w.bits(1, 1).bits(7, 3).bits(127, 7).code(size + 2, &[1]).code(26, &[25]).bits(0, 24);
}

type Class = (&'static str, fn(usize) -> Vec<u8>);

const CLASSES: [Class; 8] = [
    ("blocks of nothing", |n| repeated(n, |w| _ = w.metadata(b""))),
    ("stored bytes", |n| repeated(n / 64 + 1, |w| _ = w.stored(&[7; 4096]))),
    ("256 types of all, one byte", |n| {
        repeated(n / 1024 + 1, |w| {
            w.bits(0b000, 3).bits(0, 16).bits(0, 1);
            for size in [256, 256, 256] {
                types(w, size);
            }
            // No postfix, no direct distances; a mode for each type; one tree for all contexts.
            w.bits(0, 6).bits(0, 512).bits(0, 2).code(256, &[9]);
            for _ in 0..256 {
                w.code(704, &[command(1, 2)]);
            }
            w.code(64, &[16]);
        })
    }),
    ("a map of 256 types, moved", |n| {
        repeated(n / 1024 + 1, |w| {
            w.bits(0b000, 3).bits(0, 16).bits(0, 1);
            types(w, 256);
            // The largest value each time, brought to the front: 255 of 256 codes.
            w.bits(0, 2).bits(0, 6).bits(0, 512).bits(1, 1).bits(7, 3).bits(127, 7).bits(0, 1);
            w.code(256, &[255]).bits(1, 1).bits(0, 1);
            for _ in 0..256 {
                w.code(256, &[9]);
            }
            w.code(704, &[command(1, 2)]).code(64, &[16]);
        })
    }),
    ("256 codes of 256 lengths", |n| {
        repeated(n / 1024 + 1, |w| {
            // One type of each block, and a map of 64 contexts for 256 codes.
            w.bits(0b000, 3).bits(0, 16).bits(0, 1).bits(0b000, 3).bits(0, 6).bits(0, 2);
            w.bits(1, 1).bits(7, 3).bits(127, 7).bits(0, 1).code(256, &[0]).bits(0, 1).bits(0, 1);
            for _ in 0..256 {
                w.even_code();
            }
            w.code(704, &[command(1, 2)]).code(64, &[16]).bits(0, 8);
        })
    }),
    ("a literal and two bytes", |n| {
        repeated(n / 1024 + 1, |w| {
            w.header(3 * 4096).code(256, &[9]).code(704, &[command(1, 2)]).code(64, &[16]);
            w.bits(0, 4096);
        })
    }),
    ("words of the dictionary", |_| {
        // Six letters each time, whose shape makes capitals of them all: 44 times 2048 words before the beginning,
        // which moves on by six. One symbol reaches so far, with 15 bits.
        let words = 1300;
        let mut w = Writer::new();
        let (symbol, _, _) = distance(44 * 2048 + 1);
        w.header(6 * words).code(256, &[9]).code(704, &[command(0, 6)]).code(64, &[symbol]);
        for written in (0..).step_by(6).take(words) {
            let (same, bits, width) = distance(44 * 2048 + 1 + written);
            assert_eq!(same, symbol);
            w.bits(bits, width);
        }
        w.last().finish()
    }),
    ("blocks of one literal", |n| {
        repeated(n / 1024 + 1, |w| {
            // Two types of literals, each block's the other one, and of one byte: neither takes a bit but for the
            // two that add nothing to the count.
            w.bits(0b000, 3).bits(3 * 4096 - 1, 16).bits(0, 1);
            w.bits(0b0001, 4).code(4, &[0]).code(26, &[0]).bits(0, 2).bits(0, 2);
            w.bits(0, 6)
                .bits(0, 4)
                .bits(0, 2)
                .code(256, &[9])
                .code(704, &[command(1, 2)])
                .code(64, &[16]);
            w.bits(0, 1);
            w.bits(0, 3 * 4095);
        })
    }),
];

#[test]
fn a_unit_of_work_costs_about_the_same_whatever_the_stream_does() {
    let mut rates = Vec::new();
    for (name, make) in CLASSES {
        let stream = make(1 << 16);
        let mut rate = f64::MAX;
        for _ in 0..3 {
            let (mut units, mut took) = (0, Duration::ZERO);
            while units < UNITS {
                let mut work = 0;
                let before = on_cpu();
                let out = decode_metered(&stream, 1 << 26, u64::MAX, &mut work);
                took += on_cpu().saturating_sub(before);
                assert_eq!(out.problem, None, "{name}");
                units += work + u64::try_from(stream.len() + out.data.len()).unwrap();
            }
            rate = rate.min(took.as_secs_f64() * 1e9 / f64::from(u32::try_from(units).unwrap()));
        }
        #[expect(clippy::print_stderr, reason = "the measurements, shown with --nocapture")]
        {
            eprintln!("{name:28} {rate:7.2} ns/unit");
        }
        rates.push((name, rate));
    }
    let least = rates.iter().map(|r| r.1).fold(f64::MAX, f64::min);
    // Bytes stored are copied whole: they cost next to nothing, and say nothing of the others.
    let least = rates
        .iter()
        .filter(|r| r.0 != "stored bytes")
        .map(|r| r.1)
        .fold(f64::MAX, f64::min)
        .max(least);
    for (name, rate) in rates {
        assert!(rate <= least * MOST, "{name}: {rate:.2} ns a unit, the cheapest {least:.2}");
    }
}
