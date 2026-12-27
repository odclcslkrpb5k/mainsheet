//! PostScript: any bytes as a program, and, from the first byte, words put together from real operators with operands that
//! fit, which get further than bytes do. A program ends, or is ended by its allowance; it is never a panic, and it comes
//! to the same end, by the same pages, in slices of any size.
#![no_main]

use std::cell::RefCell;
use std::rc::Rc;

use libfuzzer_sys::fuzz_target;
use mainsheet_pdf_interp::{Feature, Options, render_page};
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_ps_lang::{End, Machine, Progress, names};
use mainsheet_ps_page::Paper;

/// Units for a program: a millisecond or two.
const ALLOWANCE: u64 = 1 << 20;

/// Paper of a megabyte that can be looked at while the machine has it.
#[derive(Debug, Clone, Default)]
struct Shared(Rc<RefCell<Vec<u8>>>);

/// Small, so that some programs fill it: what a page too large looks like is tried too.
const ROOM: usize = 1 << 20;

impl Paper for Shared {
    fn put(&mut self, bytes: &[u8]) -> bool {
        let mut all = self.0.borrow_mut();
        let fits = all.len() + bytes.len() <= ROOM;
        if fits {
            all.extend_from_slice(bytes);
        }
        fits
    }
    fn room(&self) -> u64 {
        (ROOM - self.0.borrow().len()) as u64
    }
    fn cut(&mut self, length: u64) {
        self.0.borrow_mut().truncate(length as usize);
    }
}

/// How `program` ends, how many operands it leaves, how many pages it makes, and the first few of them.
fn run(program: &[u8], slice: u64) -> Option<(End, usize, usize, Vec<Vec<u8>>)> {
    let paper = Shared::default();
    let mut machine = Machine::small(program, ALLOWANCE, Box::new(paper.clone())).ok()?;
    let (mut count, mut pages) = (0, Vec::new());
    loop {
        match machine.run(slice) {
            Progress::NotYet => {}
            Progress::Page(page) => {
                let bytes = paper.0.borrow();
                assert_eq!(bytes.len() as u64, page.length);
                count += 1;
                if pages.len() < 4 {
                    pages.push(bytes.clone());
                }
            }
            Progress::End(end) => return Some((end, machine.operands().len(), count, pages)),
        }
    }
}

/// Words that are operands, or build them.
const OPERANDS: [&str; 32] = [
    "0",
    "1",
    "-1",
    "2",
    "3",
    "0.5",
    "16",
    "255",
    "65535",
    "-2147483648",
    "1e30",
    "()",
    "(abc)",
    "(a b c 1 2)",
    "<00ff80>",
    "/a",
    "/b",
    "a",
    "b",
    "true",
    "false",
    "null",
    "[",
    "]",
    "{",
    "}",
    "<<",
    ">>",
    "10 string",
    "5 array",
    "9 dict",
    "currentfile",
];

fuzz_target!(|data: &[u8]| {
    // What a file is wrapped in, and what its comments say of its page: always a page there can be.
    if let Some(program) = mainsheet_ps_run::program(data) {
        let (width, height) = mainsheet_ps_run::comments::read(program).sheet.shown();
        assert!((1.0..=14_400.0).contains(&width) && (1.0..=14_400.0).contains(&height));
    }
    let Some((&choice, rest)) = data.split_first() else { return };
    let mut program = Vec::new();
    if choice & 1 == 0 {
        program.extend_from_slice(rest);
    } else {
        let operators: Vec<&str> = names().filter(|n| !n.starts_with('%')).collect();
        for byte in rest {
            let byte = usize::from(*byte);
            let word = OPERANDS
                .get(byte)
                .copied()
                .or_else(|| operators.get((byte - 32) % operators.len()).copied());
            program.extend_from_slice(word.unwrap_or("pop").as_bytes());
            program.push(b' ');
        }
    }
    let whole = run(&program, ALLOWANCE);
    let slices = run(&program, 1 << (choice >> 3).min(20) | 1);
    // Where the allowance cuts it off depends on where it stood, and nothing else.
    if !matches!(whole, Some((End::DocumentWork, ..))) {
        assert!(whole == slices, "in slices it comes to something else");
    }
    // Every page is a PDF that needs no repair, of one page, with nothing in it that our reader does not know.
    for page in whole.iter().flat_map(|w| &w.3) {
        let doc = Document::open(page, Limits::default()).expect("a page is a document");
        let pages = doc.pages().expect("with pages");
        assert_eq!(pages.len(), 1);
        let options = Options { dpi: 9.0, budget: 1 << 22, ..Options::default() };
        if let Ok(drawn) = render_page(&doc, &pages[0], &options) {
            assert!(
                !drawn.features.iter().any(|f| f != Feature::Exhausted),
                "{:?}",
                drawn.features
            );
        }
    }
});
