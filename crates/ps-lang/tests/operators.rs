//! Every operator by small programs (`data/operators.txt`), and the table of operators held to its list.

use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress};

/// What `program` leaves on the stack, and the error it ends with, as the list writes them.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn result(program: &str) -> String {
    let mut machine = Machine::new(program.as_bytes(), DOCUMENT_WORK).unwrap();
    let end = loop {
        match machine.run(1 << 24) {
            Progress::NotYet | Progress::Page => {}
            Progress::End(end) => break end,
        }
    };
    let mut words: Vec<String> = machine.operands().iter().map(|o| machine.shown(*o)).collect();
    match end {
        End::Finished => {}
        End::Error(error) => words.push(format!("!{error}")),
        End::PageWork | End::Decoding | End::DocumentWork => words.push(format!("!{end:?}")),
    }
    words.join(" ")
}

/// The programs of the list with what is expected of each. A program may have several lines.
fn list() -> Vec<(String, String)> {
    let mut all = Vec::new();
    let mut program = String::new();
    let mut is_head = true;
    for line in include_str!("data/operators.txt").lines() {
        if line.starts_with("---") {
            is_head = false;
            continue;
        }
        if is_head {
            continue;
        }
        program.push_str(line);
        program.push('\n');
        if let Some((text, expected)) = program.rsplit_once("==>") {
            all.push((
                text.strip_suffix(' ').unwrap_or(text).to_owned(),
                expected.trim().to_owned(),
            ));
            program.clear();
        }
    }
    all
}

#[test]
fn each_program_leaves_what_the_reference_says() {
    let list = list();
    assert!(list.len() > 200, "{}", list.len());
    let wrong: Vec<String> = list
        .iter()
        .filter_map(|(program, expected)| {
            let got = result(program);
            (got != *expected).then(|| format!("{program}\n   gave {got}\n    not {expected}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Operators that come with a later milestone; the list gets shorter with each.
const NOT_YET: &str = "\
    concat concatmatrix currentmatrix defaultmatrix dtransform identmatrix idtransform initmatrix \
    invertmatrix itransform matrix rotate scale setmatrix transform translate \
    copypage currentpagedevice nulldevice pdfmark setpagedevice showpage execform makepattern \
    setpattern ashow awidthshow composefont cshow currentfont definefont findencoding \
    findfont FontDirectory GlobalFontDirectory glyphshow internaldict ISOLatin1Encoding kshow makefont \
    rootfont scalefont selectfont setcachedevice setcachedevice2 setcharwidth setfont SharedFontDirectory \
    show StandardEncoding stringwidth undefinefont widthshow xshow xyshow yshow \
    currentblackgeneration currentcmykcolor currentcolor currentcolorrendering currentcolorscreen currentcolorspace currentcolortransfer currentdash \
    currentflat currentgray currenthalftone currenthsbcolor currentoverprint currentrgbcolor currentscreen currentsmoothness \
    currentstrokeadjust currenttransfer currentundercolorremoval setblackgeneration setcmykcolor setcolor setcolorrendering setcolorscreen \
    setcolorspace setcolortransfer setdash setflat setgray sethalftone sethsbcolor setoverprint \
    setrgbcolor setscreen setsmoothness settransfer setundercolorremoval ineofill infill instroke \
    inueofill inufill inustroke cliprestore clipsave currentgstate currentlinecap currentlinejoin \
    currentlinewidth currentmiterlimit grestore grestoreall gsave gstate initgraphics setgstate \
    setlinecap setlinejoin setlinewidth setmiterlimit setstrokeadjust eofill erasepage fill \
    rectfill rectstroke shfill stroke ueofill ufill ustroke arc \
    arcn arct arcto charpath clip clippath closepath currentpoint \
    curveto eoclip flattenpath initclip lineto moveto newpath pathbbox \
    pathforall rcurveto rectclip reversepath rlineto rmoveto setbbox strokepath \
    uappend ucache upath ustrokepath colorimage image imagemask findcolorrendering \
    UserObjects";

#[test]
fn the_table_of_operators_is_the_list() {
    let listed: Vec<(&str, &str)> = include_str!("../../../docs/postscript-operators.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t').skip(1);
            (fields.next().unwrap(), fields.next().unwrap())
        })
        .collect();
    let ours: Vec<&str> = mainsheet_ps_lang::names().filter(|n| !n.starts_with('%')).collect();
    let mut machine = Machine::new(b"", DOCUMENT_WORK).unwrap();
    let missing: Vec<&str> = listed
        .iter()
        .filter(|(name, verdict)| {
            *verdict != "not there"
                && !machine.knows(name)
                && !NOT_YET.split_whitespace().any(|n| n == *name)
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(missing.is_empty(), "{} in the list and not there: {missing:?}", missing.len());
    let extra: Vec<&&str> = ours
        .iter()
        .filter(|name| !listed.iter().any(|(n, v)| n == *name && *v != "not there"))
        .collect();
    assert!(extra.is_empty(), "there and not in the list: {extra:?}");
}
