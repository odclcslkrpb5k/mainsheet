//! The decoder's meter is honest: a unit of work costs about the same whatever a file does with
//! it. Every file of the suite is timed, and the hostile classes a small file can make large.

mod support;

use std::time::Duration;

use mainsheet_jbig2::{Limits, decode_metered};
use support::{decode, picture, read, suite};

/// How many times what it costs in ordinary fax decoding a unit of work may cost: the dearest class
/// is at about 1.5. (Less is no danger: an empty segment is charged more than it takes.)
const MOST: f64 = 6.0;
/// The ordinary file: fax rows, whose cost owes nothing to the charge for an arithmetic pixel.
const ORDINARY: &str = "bitmap-mmr.jbig2";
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
fn rate(data: &[u8], sides: (u32, u32)) -> f64 {
    let limits = Limits { max_pixels: 1 << 26, max_bytes: 1 << 27, max_work: 1 << 23 };
    let (start, mut work) = (on_cpu(), 0u64);
    let took = loop {
        let _outcome = decode_metered(&[], data, sides.0, sides.1, limits, &mut work);
        let took = on_cpu().saturating_sub(start);
        if took >= ENOUGH {
            break took;
        }
    };
    let units = f64::from(u32::try_from(work.max(1)).unwrap_or(u32::MAX));
    took.as_secs_f64() * 1e9 / units
}

fn segment(number: u32, kind: u8, refers: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend([kind, u8::try_from(refers.len()).unwrap_or(7) << 5]);
    out.extend(refers);
    out.push(1);
    out.extend(u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    out.extend(data);
    out
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// A page of 1000 × 1000, then `segments`.
fn page(segments: &[Vec<u8>]) -> Vec<u8> {
    let mut info = numbers(&[1000, 1000, 0, 0]);
    info.extend([0, 0, 0]);
    let mut out = segment(0, 48, &[], &info);
    out.extend(segments.concat());
    out
}

/// Classes a small file can make cost much: each a name and a file.
fn hostile() -> Vec<(&'static str, Vec<u8>)> {
    let region = |w: u32, h: u32| {
        let mut out = numbers(&[w, h, 0, 0]);
        out.push(0);
        out
    };
    // A grid of `side` cells a side, all drawn on one spot from two patterns of 255 × 255.
    let patterns = [vec![0, 255, 255], numbers(&[1]), vec![0; 64]].concat();
    let halftone = |side: u32, step: u8| {
        let head = [vec![0], numbers(&[side, side, 0, 0]), vec![0, step, 0, 0]].concat();
        [region(900, 900), head, vec![0x55; 4000]].concat()
    };
    let generic = |flags: u8, adaptive: &[u8], fill: u8| {
        [region(1000, 1000), vec![flags], adaptive.to_vec(), vec![fill; 200_000]].concat()
    };
    vec![
        (
            "noise",
            page(&[segment(1, 38, &[], &generic(0, &[3, 255, 253, 255, 2, 254, 254, 254], 0x5A))]),
        ),
        (
            "far adaptive pixels",
            page(&[segment(1, 38, &[], &generic(0, &[3, 128, 253, 128, 2, 128, 254, 128], 0x5A))]),
        ),
        (
            "rows like the one above",
            page(&[segment(1, 38, &[], &generic(8, &[3, 255, 253, 255, 2, 254, 254, 254], 0))]),
        ),
        ("fax rows of a bit", page(&[segment(1, 38, &[], &generic(1, &[], 0xFF))])),
        (
            "large patterns",
            page(&[segment(1, 16, &[], &patterns), segment(2, 23, &[1], &halftone(200, 0))]),
        ),
        (
            "cells off the region",
            page(&[segment(1, 16, &[], &patterns), segment(2, 23, &[1], &halftone(200, 255))]),
        ),
        ("empty segments", page(&vec![segment(1, 62, &[], &[]); 20_000])),
        (
            "empty regions",
            page(&vec![segment(1, 38, &[], &[region(0, 0), vec![0; 9]].concat()); 5000]),
        ),
        (
            "tables",
            page(&vec![
                segment(
                    1,
                    53,
                    &[],
                    &[vec![0x0E], numbers(&[0, 100]), vec![0x11; 200]].concat()
                );
                2000
            ]),
        ),
    ]
}

#[test]
fn a_unit_of_work_costs_about_the_same_in_every_class() {
    let mut files: Vec<(String, Vec<u8>, (u32, u32))> =
        suite().into_iter().map(|(name, data)| (name, data, support::SIDES)).collect();
    files.extend(hostile().into_iter().map(|(name, data)| (name.to_owned(), data, (1000, 1000))));
    let mut rates: Vec<(String, f64)> =
        files.iter().map(|(name, ..)| (name.clone(), f64::INFINITY)).collect();
    for _ in 0..ROUNDS {
        for ((_, best), (_, data, sides)) in rates.iter_mut().zip(&files) {
            *best = best.min(rate(data, *sides));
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
    assert_eq!(decode(&support::embedded(&read("bitmap.jbig2"))).unwrap().data, picture());
}
