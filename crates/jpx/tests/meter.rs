//! The decoder's meter is honest: a unit of work costs about the same whatever a file does with
//! it. Every file of the suite is timed, and the hostile classes a small file can make large.

mod support;

use std::time::Duration;

use mainsheet_jpx::{Limits, decode_metered};
use support::{decode, read, side_by_side, suite};

/// How many times what it costs in an ordinary file a unit of work may cost: the dearest class is
/// at about 1.6, and "many passes" at about 23 when coding passes go uncharged. (Less is no danger.)
const MOST: f64 = 6.0;
/// The ordinary file: large and nearly empty, whose cost is the wavelet's and owes nothing to the
/// charge for a coding pass.
const ORDINARY: &str = "empty large";
/// Time a class is run for, at least, so that the clock's step does not matter.
const ENOUGH: Duration = Duration::from_millis(8);

/// The time this thread has spent running, whatever else the machine is doing: Linux's count, in
/// nanoseconds, brought up to date by giving way first.
#[expect(clippy::unwrap_used, clippy::disallowed_methods, reason = "a test reads its own clock")]
fn on_cpu() -> Duration {
    std::thread::yield_now();
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    Duration::from_nanos(stat.split_whitespace().next().unwrap().parse().unwrap())
}

/// Times every file is run, the best counting: each round goes over all the files, so that a busy
/// moment of the machine spoils one run of a file and not all of them.
const ROUNDS: usize = 3;

/// Nanoseconds a unit of work takes on `data`.
fn rate(data: &[u8]) -> f64 {
    let limits = Limits { max_samples: 1 << 26, max_bytes: 1 << 28, max_work: 1 << 25 };
    let (start, mut work) = (on_cpu(), 0u64);
    let took = loop {
        let _outcome = decode_metered(data, 0, limits, &mut work);
        let took = on_cpu().saturating_sub(start);
        if took >= ENOUGH {
            break took;
        }
    };
    let units = f64::from(u32::try_from(work.max(1)).unwrap_or(u32::MAX));
    took.as_secs_f64() * 1e9 / units
}

/// A codestream of one component `width × height`, five levels deep, its blocks `2^(side + 2)` a
/// side and of `style`, then `body` as its only tile-part.
fn stream(width: u32, height: u32, side: u8, style: u8, wavelet: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51, 0, 41, 0, 0];
    for n in [width, height, 0, 0, width, height, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    out.extend([0, 1, 7, 1, 1]);
    out.extend([0xFF, 0x52, 0, 12, 0, 0, 0, 1, 0, 5, side, side, style, wavelet]);
    // Steps derived from one, which serves either wavelet: of exponent 29, so that a block has up to
    // thirty planes.
    out.extend([0xFF, 0x5C, 0, 5, 0x41, 0xE8, 0x00]);
    out.extend([0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF, 0x93]);
    out.extend(body);
    out
}

/// Bits as a packet's header holds them: after a byte of ones, the next has seven.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    byte: u8,
    free: u8,
}

impl Bits {
    fn new() -> Self {
        Self { free: 8, ..Self::default() }
    }

    fn put(&mut self, value: u32, count: u32) {
        for n in (0..count).rev() {
            self.free -= 1;
            self.byte |= u8::from(value >> n & 1 == 1) << self.free;
            if self.free == 0 {
                self.end();
            }
        }
    }

    fn end(&mut self) {
        self.out.push(self.byte);
        self.free = if self.byte == 0xFF { 7 } else { 8 };
        self.byte = 0;
    }
}

/// Passes the blocks of `dense` have: three for each of the 26 planes of the finest bands, less the
/// two the first plane does without.
const PASSES: u32 = 76;

/// The packets of a picture `side × side` in blocks `block` a side, five levels deep, that say every
/// block has all its passes, and give each four bytes: the most passes for the least data.
fn dense(side: u32, block: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for resolution in 0..6u32 {
        let across = (side >> (5 - resolution.saturating_sub(1))).div_ceil(block);
        let bands = if resolution == 0 { 1 } else { 3 };
        let (mut header, mut blocks) = (Bits::new(), 0usize);
        header.put(1, 1);
        for _ in 0..bands {
            for (y, x) in (0..across).flat_map(|y| (0..across).map(move |x| (y, x))) {
                // The nodes of a tag tree this block is the first to need, all nought: a one each,
                // to say that it is there, and again that no plane of it is empty.
                let depth = across.next_power_of_two().trailing_zeros();
                let nodes = 1 + (x | y).trailing_zeros().min(depth);
                header.put(u32::MAX, nodes * 2);
                // The passes: nine ones, then what is over 37 in seven bits. The length: no more
                // bits than three and the six of the passes' logarithm.
                header.put(0x1FF, 9);
                header.put(PASSES - 37, 7);
                header.put(0, 1);
                header.put(4, 3 + PASSES.ilog2());
                blocks += 1;
            }
        }
        if header.free < 8 {
            header.end();
        }
        out.extend(header.out);
        out.extend([0x5A, 0x31, 0xC4, 0x77].repeat(blocks));
    }
    out
}

/// Classes a small file can make cost much: each a name and a file.
fn hostile() -> Vec<(&'static str, Vec<u8>)> {
    let noise: Vec<u8> = (0..60_000u32)
        .map(|n| u8::try_from(n.wrapping_mul(2_654_435_761) >> 24).unwrap_or(0))
        .collect();
    vec![
        ("empty large", stream(1024, 1024, 4, 0, 1, &[0; 64])),
        ("empty large real", stream(1024, 1024, 4, 0, 0, &[0; 64])),
        ("empty wide", stream(1 << 20, 1, 4, 0, 1, &[0; 64])),
        ("empty tall", stream(1, 1 << 20, 4, 0, 0, &[0; 64])),
        ("noise small blocks", stream(512, 512, 0, 0, 1, &noise)),
        ("noise large blocks", stream(512, 512, 4, 0, 1, &noise)),
        ("noise every style", stream(512, 512, 4, 0x3F, 0, &noise)),
        ("many passes", stream(512, 512, 4, 0, 1, &dense(512, 64))),
        ("many passes small", stream(512, 512, 0, 0, 1, &dense(512, 4))),
    ]
}

#[test]
fn a_unit_of_work_costs_about_the_same_in_every_class() {
    let mut files = suite();
    files.extend(hostile().into_iter().map(|(name, data)| (name.to_owned(), data)));
    let mut rates: Vec<(String, f64)> =
        files.iter().map(|(name, _)| (name.clone(), f64::INFINITY)).collect();
    for _ in 0..ROUNDS {
        for ((_, best), (_, data)) in rates.iter_mut().zip(&files) {
            *best = best.min(rate(data));
        }
    }
    rates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let ordinary = rates.iter().find(|r| r.0 == ORDINARY).unwrap().1;
    #[expect(clippy::print_stderr, reason = "the measurements, shown with --no-capture")]
    for (name, rate) in rates
        .iter()
        .filter(|r| r.0.contains(' '))
        .chain(&rates[..3])
        .chain(&rates[rates.len() - 5..])
    {
        eprintln!("{name:50} {rate:8.2} ns/unit");
    }
    let dear: Vec<String> = rates
        .iter()
        .filter(|(_, rate)| rate / ordinary >= MOST)
        .map(|(name, rate)| {
            format!(
                "{name}: a unit of work costs {rate:.1} ns, {:.0}x an ordinary one",
                rate / ordinary
            )
        })
        .collect();
    assert!(dear.is_empty(), "{}", dear.join("\n"));
    // The helpers this file does not otherwise use, used: the suite's picture still decodes.
    let image = decode(&read("openjpeg-lossless-rgba-u8-TLM.jp2"), 0).unwrap();
    assert_eq!((image.width, image.height), support::SIDES);
    assert_eq!(side_by_side(&image.components), read("ref.rgba"));
}
