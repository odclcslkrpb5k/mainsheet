//! What a unit of work costs, whatever a program does with it: the counter is the only defence there is against
//! programs that run on, so it has to mean about the same everywhere.

use std::fs;

use mainsheet_ps_lang::{DOCUMENT_WORK, Machine, Progress};

/// The time this thread has run, in nanoseconds, whatever else the machine is doing.
#[expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "a test measures its own thread"
)]
fn thread_time() -> u64 {
    let all = fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    all.split_whitespace().next().unwrap().parse().unwrap()
}

/// Programs that each do one thing over and over.
const CLASSES: [(&str, &str); 59] = [
    ("nothing", "{} loop"),
    ("arithmetic", "0 {1 add 3 mul 7 mod} loop"),
    ("names", "/a 1 def 5 dict begin 5 dict begin {a pop} loop"),
    ("definitions", "/a 1 def {/a 2 def} loop"),
    ("small arrays", "{save 100 {[1 2 3] pop} repeat restore} loop"),
    ("large arrays", "{save 100000 array pop restore} loop"),
    ("large strings", "{save 1000000 string pop restore} loop"),
    ("copies", "/s 1000000 string def /t 1000000 string def {s t copy pop} loop"),
    ("array copies", "/a 100000 array def /b 100000 array def {a b copy pop} loop"),
    ("rolls", "10000 {1} repeat {10000 1 roll} loop"),
    ("dictionaries", "{save /d 9 dict def 0 1 1000 {d exch 1 put} for restore} loop"),
    (
        "dictionary copies",
        "/d 9 dict def 0 1 9999 {d exch 1 put} for {save 9 dict d exch copy pop restore} loop",
    ),
    ("searches", "/s 1000000 string def /n 1000 string def n 999 1 put {s n search pop pop} loop"),
    ("text of numbers", "/s 20 string def {1.234567 s cvs pop} loop"),
    ("words", "/s (1 2.5 /abc (def) pop pop pop pop ) def {s cvx exec} loop"),
    ("saves", "100000 array pop {save restore} loop"),
    ("binding", "/p {1 {2 {3 add} add} add pop pop pop pop} def {/p load bind pop} loop"),
    ("errors", "{{1 0 div} stopped pop pop pop} loop"),
    ("matrices", "{matrix currentmatrix 2 3 4 5 6 7 6 array astore matrix concatmatrix pop} loop"),
    ("lines", "{0 0 moveto 100 {3 4 rlineto} repeat newpath} loop"),
    ("arcs", "{0 0 9 0 360 arc newpath} loop"),
    ("fills", "{0 0 moveto 9 0 lineto 9 9 lineto fill} loop"),
    ("long fills", "{0 0 moveto 10000 {1.234 0.777 1 2 3.33 4 rcurveto} repeat fill} loop"),
    ("strokes", "[3 1] 0 setdash {0 0 moveto 9 0 lineto 9 9 lineto stroke} loop"),
    ("slanted strokes", "[1 0 7 3 0 0] concat {0 0 moveto 9 0 lineto 9 9 lineto stroke} loop"),
    ("states", "{gsave grestore} loop"),
    ("shared paths", "0 0 moveto 10000 {1 1 rlineto} repeat {gsave 1 1 rlineto grestore} loop"),
    ("clips", "{gsave 0 0 9 9 rectclip 0 0 5 5 rectfill grestore} loop"),
    (
        "clips on clips",
        "{gsave 1 1 90 {0 exch 0 exch 90 0 360 arc closepath clip newpath} for clippath grestore} loop",
    ),
    ("flattening", "{0 0 moveto 0 700 700 700 700 0 curveto flattenpath newpath} loop"),
    (
        "outlines",
        "[3 5] 0 setdash {0 0 moveto 0 700 700 700 700 0 curveto strokepath newpath} loop",
    ),
    (
        "walking a path",
        "0 0 moveto 1000 {1 1 rlineto} repeat {{pop pop} {pop pop} {} {} pathforall} loop",
    ),
    ("user paths", "{{0 0 9 9 setbbox 0 0 moveto 9 0 lineto 9 9 lineto closepath} ufill} loop"),
    ("text", "/Times-Roman 10 selectfont {0 0 moveto (The quick brown fox jumps) show} loop"),
    (
        "new letters",
        "{/x /Times-Roman findfont dup length dict copy definefont setfont 0 0 moveto (abcdefgh) show erasepage} loop",
    ),
    (
        "measuring text",
        "/Courier 10 selectfont {(The quick brown fox jumps) stringwidth pop pop} loop",
    ),
    (
        "letters by procedures",
        "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
         /BuildChar {pop pop 1 0 setcharwidth 0 0 1 1 rectfill} def end definefont setfont \
         {0 0 moveto (abcdefgh) show erasepage} loop",
    ),
    ("fonts scaled", "/Courier findfont {save exch dup 9 scalefont pop exch restore} loop"),
    ("images", "/s 30000 string def {300 100 8 [300 0 0 100 0 0] s image erasepage} loop"),
    (
        "woven images",
        "/s 3000 string def {300 100 8 [300 0 0 100 0 0] {s} {s} {s} true 3 colorimage erasepage} loop",
    ),
    ("small masks", "{8 8 true [8 0 0 8 0 0] {<0011223344556677>} imagemask erasepage} loop"),
    ("inks", "[/Separation /X /DeviceRGB {dup 0.5 mul 0}] setcolorspace {0.5 setcolor} loop"),
    (
        "shadings",
        "/s << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> def \
         {s shfill erasepage} loop",
    ),
    (
        "patterns",
        "/p << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /PaintProc {pop 0 0 5 5 rectfill} >> \
         matrix makepattern def {p setpattern 0 0 99 99 rectfill erasepage} loop",
    ),
    ("pages copied", "{copypage} loop"),
    ("pages set up", "{<< /PageSize [100 100] >> setpagedevice} loop"),
    (
        "hexadecimal",
        "/s 200000 string def 0 1 199999 {s exch 65 put} for {save s /ASCIIHexDecode filter flushfile restore} loop",
    ),
    (
        "flate",
        "{save <789cedcfd3da10060000d06cdb36ff6c1b6bd9b66ddb3656adb66c63cbb66ddb762fd155df396f70020200000000000000000000000000000000000000000000000000000000007e8d408183040d163c44c850a1c3840d173e42c44891a3448d163d46cc58b1e3c48d173f41c2448993244d963c45ca54a9d3a44d973e43c6804c99b364cd963d47ce5cb9f3e4cd97bf40c142858b142d56bc44c952a5cb94fda3dc9fe52b54ac54b94ad56ad56bd4ac55bb4edd7af51b346cd4b849d366cd5bb46cd5ba4ddb76ed3b74ecd4b94bd76edd7bf4ecd5bb4fdf7efd070c1c3478c8d061c3478c1c357accd871e3274c9c3479cad469d367cc9cf5d7ec3973ff9e37ff9f7f172c5cb478c9d265cb57ac5cb57acdda75eb376cdcb479cbd6fffedfb67dc7ce5dbbf7ecddb7ffc0c143878f1c3d76fcc4c953a7cf9c3d77fec2c54b97af5cbd76fdc6cd5bb7efdcbd77ffc1c3478f9f3c7df6fcc5cb57afdfbc7df7fec3c74f9fbf7cfdf6fd87bfbfbfbfbfbfbfbfbfbfbfbfbfbfbfbfbfffeffcff09a3baf0d2> /FlateDecode filter flushfile restore} loop",
    ),
    // What an outsider found that cost far more than it was charged (claude-notes/red-team.md): each looked into something
    // large, or a long way back, and nobody counted that.
    ("numbers in long strings", "/s 1000000 string def {{s cvi} stopped pop pop} loop"),
    ("long strings executed", "/s 1000000 string def {{s cvx exec} stopped clear} loop"),
    ("long strings compared", "/s 1000000 string def /t 1000000 string def {s t eq pop} loop"),
    ("samples that never come", "{1000 1000 8 [1 0 0 1 0 0] () image erasepage} loop"),
    (
        "long samples in turns",
        "/s 1000000 string def {1 10000 8 [1 0 0 1 0 0] {s} image erasepage} loop",
    ),
    ("marks far down", "mark 90000 {0} repeat {counttomark pop} loop"),
    ("long names of fonts", "/n 4000 string cvn def {n findfont pop} loop"),
    ("saves deep down", "/f {dup 0 eq {{save restore} loop} {1 sub f 1 pop} ifelse} def 3000 f"),
    (
        "the file deep down",
        "/f {dup 0 eq {{currentfile pop} loop} {1 sub f 1 pop} ifelse} def 3000 f",
    ),
    (
        "rows set aside",
        "{(a) << /Predictor 12 /Columns 1000000 >> /FlateDecode filter closefile} loop",
    ),
    (
        "too many sources",
        "/d << /ImageType 1 /Width 9 /Height 9 /BitsPerComponent 8 /ImageMatrix [1 0 0 1 0 0] \
      /DataSource 100000 array >> def {{d image} stopped clear} loop",
    ),
];

/// Nanoseconds after which a class is not run any further: it takes some 0.02 seconds, so one that comes to this is far
/// too dear already, and the test says which, and is not killed first.
const ENOUGH: u64 = 1_000_000_000;

/// How many times the middle one the dearest may cost, as in `crates/pdf-interp/tests/scaling.rs`.
const MOST: f64 = 6.0;

/// How many times more a program is measured that seems too dear.
const TRIES: usize = 6;

/// What a unit of `program` costs, in nanoseconds.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn rate(name: &str, program: &str) -> f64 {
    let mut machine = Machine::new(program.as_bytes(), DOCUMENT_WORK).unwrap();
    let start = thread_time();
    // In slices short enough to stop between them.
    while machine.work() < 1 << 23 {
        let progress = machine.run(1 << 14);
        let goes_on = matches!(progress, Progress::NotYet | Progress::Page(_));
        assert!(goes_on, "{name} came to its end: {progress:?}");
        if thread_time() - start > ENOUGH {
            break;
        }
    }
    let time = f64::from(u32::try_from(thread_time() - start).unwrap());
    time / f64::from(u32::try_from(machine.work()).unwrap())
}

#[test]
#[expect(clippy::print_stderr, reason = "the measurements, shown with --no-capture")]
fn a_unit_of_work_costs_about_the_same() {
    let mut rates: Vec<(f64, &str, &str)> = Vec::new();
    for (name, program) in CLASSES {
        let best = rate(name, program).min(rate(name, program));
        eprintln!("{name:20} {best:8.2} ns a unit");
        rates.push((best, name, program));
    }
    rates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let middle = rates[rates.len() / 2].0;
    // What else the machine does can make a program slower, never faster: one that seems too dear is tried again.
    for (best, name, program) in &mut rates {
        for _ in 0..TRIES {
            if *best >= middle * MOST {
                *best = best.min(rate(name, program));
            }
        }
    }
    rates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (dearest, name, _) = rates[rates.len() - 1];
    assert!(
        dearest < middle * MOST,
        "{name}: a unit of work costs {dearest:.1} ns, {:.1}x the middle",
        dearest / middle
    );
}
