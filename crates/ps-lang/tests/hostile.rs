//! Programs that mean harm (docs/plan-postscript.md §9): each ends, in little memory and by a limit that has a name.

use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress};

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn machine(program: &str, allowance: u64) -> Machine<'_> {
    Machine::new(program.as_bytes(), allowance).unwrap()
}

/// Runs `program` in slices, and says how it ended and what is on the stack.
fn run(program: &str) -> (End, Vec<String>) {
    let mut machine = self::machine(program, DOCUMENT_WORK);
    let end = finish(&mut machine, 1 << 24);
    (end, machine.operands().iter().map(|o| machine.shown(*o)).collect())
}

#[expect(clippy::panic, reason = "a test helper: a failure is a test failure")]
fn finish(machine: &mut Machine<'_>, slice: u64) -> End {
    // The document's allowance in slices: no program gets more.
    let mut slices = 0;
    while slices <= DOCUMENT_WORK / slice {
        match machine.run(slice) {
            Progress::End(end) => return end,
            Progress::NotYet => slices += 1,
            // A page ends a slice early.
            Progress::Page(_) => {}
        }
    }
    panic!("it goes on past its allowance");
}

/// What `program` is stopped with.
fn caught(program: &str) -> String {
    let (end, stack) = run(&format!(
        "/yes {{$error /errorname get}} def /no {{(no error)}} def {{{program}}} stopped /yes load /no load ifelse"
    ));
    assert_eq!(end, End::Finished, "{program}");
    stack.last().cloned().unwrap_or_default()
}

#[test]
fn what_never_ends_is_ended() {
    for program in [
        "{} loop",
        "{1 pop} loop",
        "/f {f} def f",
        "/f /f cvx def f",
        "{{exit} loop} loop",
        "0 {1 add dup 1000 mod pop} loop",
        "{{1 0 div} stopped pop clear} loop",
        "errordict /undefined {pop nosuch} put nosuch",
        "{save restore} loop",
        "{0 0 9 9 rectfill} loop",
        "{0 0 9 9 rectclip} loop",
        "{showpage} loop",
        "{copypage} loop",
        "/n 0 def {/n n 7 add def n 99 mod n 89 mod moveto 99 {n 97 mod n 83 mod lineto /n n 1 add def} repeat clip clippath} loop",
        "[0.001 0.001] 0 setdash 0.001 setlinewidth {0 0 moveto 99999 99999 lineto strokepath newpath} loop",
        "1 setlinecap 1e9 setlinewidth {0 0 moveto 9 9 lineto strokepath newpath} loop",
        "{(1 2 add pop) cvx exec} loop",
        "currentfile 0 (x) /SubFileDecode filter pop {(abc) (b) search pop pop pop pop} loop",
    ] {
        // Some milliseconds' allowance does as well as ten minutes', and is a second in a debug build.
        let end = finish(&mut machine(program, 1 << 26), 1 << 24);
        assert_eq!(end, End::DocumentWork, "{program}");
    }
}

/// Runs `program`, which the error `limit` ends.
fn meets(program: &str, limit: &str) {
    assert_eq!(caught(program), limit, "{program}");
}

#[test]
fn what_grows_for_ever_meets_a_limit() {
    for (program, limit) in [
        ("{1} loop", "/stackoverflow"),
        ("{1 dict begin} loop", "/dictstackoverflow"),
        ("/f {f 1 pop} def f", "/execstackoverflow"),
        ("{save} loop", "/limitcheck"),
        ("/a [] def {/a [a] def} loop", "/VMerror"),
        ("{16000000 string pop} loop", "/VMerror"),
        ("16777217 string", "/limitcheck"),
        ("16777217 array", "/limitcheck"),
        ("2000000000 dict", "/limitcheck"),
        ("{1 dict pop} loop", "/VMerror"),
        ("true setglobal {60000 array pop} loop", "/VMerror"),
        ("/d 1 dict def 0 {d 1 index 0 put 1 add} loop", "/VMerror"),
        ("/n 0 def {/n n 1 add def n 9 string cvs cvn pop} loop", "/VMerror"),
        ("/f currentfile def {/f f 0 (x) /SubFileDecode filter def} loop", "/limitcheck"),
        ("0 0 moveto {1 1 rlineto} loop", "/limitcheck"),
        ("0 0 moveto {gsave 9000 {1 1 rlineto} repeat} loop", "/limitcheck"),
        // The same path a hundred times over, each a line longer.
        ("0 0 moveto 90000 {1 1 rlineto} repeat {gsave 1 1 rlineto} loop", "/limitcheck"),
        ("0 0 moveto 999 {1 1 rlineto} repeat {strokepath} loop", "/limitcheck"),
        ("0 0 moveto 99999 {9 99999 99 0 0 0 rcurveto} repeat flattenpath", "/limitcheck"),
        ("[0.1] 0 setdash 0 setlinewidth 0 0 moveto 99999 99999 lineto strokepath", "/limitcheck"),
        // A font that shows itself, and one whose subroutine calls itself.
        (
            "/f 8 dict dup begin /FontType 3 def /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def \
             /BuildChar {pop setfont 0 0 moveto (a) show} def end definefont setfont 0 0 moveto (a) show",
            "/limitcheck",
        ),
        (
            "/f 8 dict dup begin /FontType 1 def /FontMatrix [1 0 0 1 0 0] def /Encoding StandardEncoding def \
             /Private 2 dict dup /lenIV -1 put dup /Subrs [<8b0a>] put def \
             /CharStrings 2 dict dup /.notdef <8b0a> put def end definefont setfont 0 0 moveto (a) show",
            "/invalidfont",
        ),
        // A TrueType file that is one string of ten million bytes a hundred times over; maps without end, and one that has none.
        (
            "/s 10000000 string def /f 9 dict dup begin /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /Encoding \
             StandardEncoding def /CharStrings 1 dict dup /.notdef 0 put def /sfnts [100 {s} repeat] def end \
             definefont setfont 0 0 moveto (a) show",
            "/limitcheck",
        ),
        (
            "/CIDInit /ProcSet findresource begin 9 dict begin {begincmap 1 begincodespacerange <00> <ff> \
             endcodespacerange endcmap} loop",
            "/limitcheck",
        ),
        (
            "/CIDInit /ProcSet findresource begin begincmap {1 begincidrange <00> <ff> 1 endcidrange} loop",
            "/limitcheck",
        ),
        ("2000000000 1 8 [1 0 0 1 0 0] {()} image", "/limitcheck"),
        // A mask that would be held whole.
        (
            "/d << /ImageType 1 /Width 99999 /Height 99999 /BitsPerComponent 1 /ImageMatrix [9 0 0 9 0 0] /DataSource {(a)} >> def \
             << /ImageType 3 /InterleaveType 3 /DataDict d /MaskDict d >> image",
            "/limitcheck",
        ),
        ("1 1 8 [1 0 0 1 0 0] {1 1 8 [1 0 0 1 0 0] {()} image (a)} image nosuch", "/undefined"),
        ("/p {1 1 8 [1 0 0 1 0 0] /p load image} def p", "/execstackoverflow"),
        (
            "{<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /PaintProc {pop} >> matrix makepattern pop} loop",
            "/limitcheck",
        ),
        (
            "/f << /FunctionType 3 /Domain [0 1] /Bounds [] /Encode [0 1] /Functions 1 array >> def f /Functions get 0 f put \
          << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function f >> shfill",
            "/limitcheck",
        ),
        (
            "/p {{} pop} def /p load 0 /p load put << /ShadingType 2 /ColorSpace [/Separation /X /DeviceGray /p load] \
          /Coords [0 0 1 0] >> shfill",
            "/limitcheck",
        ),
        (
            "<< /ShadingType 2 /ColorSpace [/DeviceN 99999 array /DeviceGray {}] /Coords [0 0 1 0] >> shfill",
            "/limitcheck",
        ),
        ("{gsave} loop", "/limitcheck"),
        ("{clipsave} loop", "/limitcheck"),
        ("<< /BeginPage {pop showpage} >> setpagedevice", "/execstackoverflow"),
        ("<< /EndPage {pop pop showpage false} >> setpagedevice showpage", "/execstackoverflow"),
        ("{gstate pop} loop", "/limitcheck"),
        ("0 0 moveto 20 {1e38 1e38 scale} repeat 1 1 lineto", "/limitcheck"),
        ("20 {1e38 1e38 scale} repeat 0 0 1 0 360 arc", "/limitcheck"),
        ("0 0 1 0 1e38 arc 0 0 1 1e38 0 arcn 1 0 div", "/undefinedresult"),
        ("[2000 {1} repeat] 0 setdash", "/limitcheck"),
        ("/p {{} {} {} {p} pathforall} def 0 0 moveto closepath p", "/execstackoverflow"),
        ("{(a) /ASCIIHexDecode filter pop} loop", "/limitcheck"),
        // Each holds a table, or a copy of a large string: together they meet a limit of their own.
        ("{(a) /FlateDecode filter pop} loop", "/VMerror"),
        ("/s 10000000 string def {s 0 () /SubFileDecode filter pop} loop", "/VMerror"),
        ("{(a) cvx {} pop exec} pop {/x {x} cvx def} pop mark {mark} loop", "/stackoverflow"),
    ] {
        meets(program, limit);
    }
}

#[test]
fn what_is_held_beside_the_memory_meets_a_limit() {
    for (program, limit) in [
        // What lies beside the program's memory: fonts and maps that are never given back; texts, samples and procedures
        // that wait for others within them; a shading of one large string many times over.
        ("/F /Courier findfont dup length dict copy def {/X F definefont pop} loop", "/limitcheck"),
        (
            "/CIDInit /ProcSet findresource begin 9 dict begin begincmap 256 begincodespacerange 256 {<00> <ff>} repeat \
             endcodespacerange endcmap /B currentdict end /CMap defineresource pop \
             {9 dict begin begincmap /B usecmap endcmap end} loop",
            "/limitcheck",
        ),
        (
            "/Courier 10 selectfont /s 16000000 string def /p {clear {p} s cshow} def p",
            "/limitcheck",
        ),
        (
            "/a 1000000 array def 0 1 999999 {a exch 0 put} for /s 1000000 string def /T 8 dict dup begin /FontType 3 def \
             /FontMatrix [1 0 0 1 0 0] def /Encoding 256 array def /BuildChar {pop pop 1 0 setcharwidth p} def end \
             definefont setfont /p {0 0 moveto s a xshow} def p",
            "/limitcheck",
        ),
        (
            "/f {/n 0 def {/n n 1 add def n 1 eq {({ )} {n 100 lt {ones} {f} ifelse} ifelse} 0 () /SubFileDecode filter \
             cvx exec} def /ones 16000 string def 0 2 15998 {ones exch 49 put} for f",
            "/limitcheck",
        ),
        (
            "/s 16000000 string def /f << /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 \
             /DataSource s >> def << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function [32 {f} repeat] >> \
             shfill",
            "/limitcheck",
        ),
        // Charstrings that are nearly all skipped, and that would be decrypted all the same.
        (
            "/f 8 dict dup begin /FontType 1 def /FontMatrix [1 0 0 1 0 0] def /Encoding StandardEncoding def \
             /Private 2 dict dup /lenIV 1000000 put def /CharStrings 2 dict dup /.notdef 1000000 string put def end \
             definefont setfont 0 0 moveto (a) show",
            "/invalidfont",
        ),
        // An outline of millions of moves.
        (
            "/c 2000000 string def 0 2 1999998 {dup c exch 139 put 1 add c exch 22 put} for \
             /f 8 dict dup begin /FontType 1 def /FontMatrix [1 0 0 1 0 0] def /Encoding StandardEncoding def \
             /Private 2 dict dup /lenIV -1 put def /CharStrings 2 dict dup /.notdef c put def end \
             definefont setfont 0 0 moveto (a) show",
            "/invalidfont",
        ),
    ] {
        meets(program, limit);
    }
}

#[test]
fn braces_in_braces_have_an_end() {
    let deep = |n: usize| format!("{}{}", "{".repeat(n), "}".repeat(n));
    assert_eq!(run(&deep(900)).0, End::Finished);
    let error = |program: &str| {
        let end = run(program).0;
        if let End::Error(error) = end { error.name() } else { "none" }
    };
    assert_eq!(error(&deep(1100)), "limitcheck");
    assert_eq!(error(&"{".repeat(5_000_000)), "limitcheck");
    assert_eq!(error(&format!("({}", "(".repeat(5_000_000))), "syntaxerror");
}

/// A structure that is small in memory and endless, or very large, when it is walked.
#[test]
fn structures_that_contain_or_share_themselves_are_walked_once() {
    for program in [
        "/p {0} def /p load 0 /p load put /p load bind pop",
        "/a {0} def 60 {/a {a a} dup 0 /a load put dup 1 /a load put def} repeat /a load bind pop",
        "/a [0] def 24 {/a [a a] def} repeat a ==",
        "/a [0] def a 0 a put a dup eq pop a a eq pop a ==",
        "/a [] def 1000000 {/a [a] def} repeat save restore",
        "/d 2 dict def d /d d put d d eq pop d {pop pop} forall",
        "save /a [] def 100000 {/a [a] def} repeat restore",
    ] {
        assert_eq!(run(program).0, End::Finished, "{program}");
    }
}

/// `save` and `restore` give back all that was taken in between, in strings of every size.
#[test]
fn memory_comes_back_whatever_its_pieces() {
    let program = "1 1 23 {2 exch exp cvi /z exch def save 60000000 z idiv 60000 2 copy gt {exch} if pop
        {z string pop} repeat restore} for 50 {save 16000000 string pop 1000000 array pop restore} repeat (done)";
    let mut machine = self::machine(program, DOCUMENT_WORK);
    assert_eq!(finish(&mut machine, 1 << 26), End::Finished);
    assert!(machine.memory().used() < 1 << 20, "{} bytes are left", machine.memory().used());
}

/// Writing over the same variable is noted once for each `save`, not each time.
#[test]
fn the_journal_does_not_grow_with_every_change() {
    let program = "/i 0 def /a 100 array def save 3000000 {/i i 1 add def a i 100 mod i put} repeat restore i a 5 get";
    let (end, stack) = run(program);
    assert_eq!((end, stack.join(" ")), (End::Finished, "0 null".to_owned()));
}

#[test]
fn the_result_does_not_depend_on_the_slices() {
    let program = "/f {dup 1 gt {dup 1 sub f mul} if} def 10 f 0 1 1 1000 {add} for
        (abc) 0 (c) /SubFileDecode filter 9 string readstring
        /n 0 def {/n n 1 add def n 50 le {(4142)} {(>)} ifelse} /ASCIIHexDecode filter 99 string readstring
        rand usertime 0 ge {save restore} stopped [1 2 3] {} forall";
    let whole = run(program);
    assert_eq!(whole.0, End::Finished);
    for slice in [1, 7, 100, 12_345] {
        let mut machine = self::machine(program, DOCUMENT_WORK);
        assert_eq!(finish(&mut machine, slice), End::Finished);
        let stack: Vec<String> = machine.operands().iter().map(|o| machine.shown(*o)).collect();
        assert_eq!(stack, whole.1, "in slices of {slice}");
    }
}

/// A long needle in a long string costs their lengths, not the product.
#[test]
fn a_search_is_paid_by_the_length() {
    let program = "/s 8000000 string def /n 4000000 string def n 3999999 1 put s n search pop pop";
    let mut machine = self::machine(program, DOCUMENT_WORK);
    assert_eq!(finish(&mut machine, 1 << 26), End::Finished);
    assert!(machine.work() < 1 << 27, "{}", machine.work());
}

/// What a program finds out about the machine it runs on: nothing, twice the same.
#[test]
fn two_runs_are_the_same() {
    let program = "vmstatus product version realtime usertime rand currentuserparams /MaxOpStack get cachestatus";
    assert_eq!(run(program), run(program));
}

#[test]
fn an_error_ends_a_program_that_does_not_catch_it() {
    let (end, _) = run("1 2 add nosuch 3");
    assert!(
        matches!(end, End::Error(error) if error.name() == "undefined" && error.number() == 18)
    );
    // The program's own words stay its own.
    let (end, _) = run("$error /errorname (Mainsheet needs your password) cvn put stop");
    assert_eq!(end, End::Finished);
}
