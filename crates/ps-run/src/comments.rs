//! What a program says of itself in comments (Adobe's Document Structuring Conventions): how large its page is, and
//! which way up. They are hints from whoever wrote the file, and decide nothing else (docs/plan-postscript.md §6).

use mainsheet_ps_lang::Setup;
use mainsheet_ps_page::{Sheet, Turn};

/// How much of the beginning is looked at, and of the end, where a program may have put what it knew only then: far
/// more than comments take.
const LOOKED_AT: usize = 64 << 10;

/// The longest side of a page in points: 200 inches, as for a page the program sets.
const LONGEST: f64 = 14_400.0;

/// How far from the origin a drawing's box may lie.
const FARTHEST: f64 = 100_000.0;

/// Paper by the names that comments use, in points, as Adobe's printer descriptions have them.
const PAPERS: [(&str, f64, f64); 14] = [
    ("letter", 612.0, 792.0),
    ("a4", 595.0, 842.0),
    ("legal", 612.0, 1008.0),
    ("tabloid", 792.0, 1224.0),
    ("ledger", 1224.0, 792.0),
    ("executive", 522.0, 756.0),
    ("a0", 2384.0, 3370.0),
    ("a1", 1684.0, 2384.0),
    ("a2", 1191.0, 1684.0),
    ("a3", 842.0, 1191.0),
    ("a5", 420.0, 595.0),
    ("a6", 297.0, 420.0),
    ("b4", 729.0, 1032.0),
    ("b5", 516.0, 729.0),
];

/// What was found.
#[derive(Debug, Default)]
struct Found {
    is_eps: bool,
    fine_box: Option<[f64; 4]>,
    whole_box: Option<[f64; 4]>,
    media: Option<(f64, f64)>,
    paper: Option<(f64, f64)>,
    is_landscape: bool,
}

/// How `program` wants to be shown, before it says so itself by running.
#[must_use]
pub fn read(program: &[u8]) -> Setup {
    let mut found = Found::default();
    let head = program.get(..LOOKED_AT).unwrap_or(program);
    let mut lines = head.split(|b| matches!(b, b'\n' | b'\r')).filter(|l| !l.is_empty());
    found.is_eps = lines.next().is_some_and(|first| first.windows(4).any(|w| w == b"EPSF"));
    // The header ends where it says so, or where the program begins.
    let ends = |l: &[u8]| l.starts_with(b"%%EndComments") || l.starts_with(b"%%Trailer");
    for line in lines.take_while(|l| l.starts_with(b"%") && !ends(l)) {
        found.note(line, false);
    }
    // What was put off to the end: behind the last mark of it, for a document may lie within the document.
    let tail = program.get(program.len().saturating_sub(LOOKED_AT)..).unwrap_or(program);
    let trailer = tail.windows(b"%%Trailer".len()).rposition(|w| w == b"%%Trailer");
    if let Some(trailer) = trailer.and_then(|at| tail.get(at..)) {
        for line in trailer.split(|b| matches!(b, b'\n' | b'\r')) {
            found.note(line, true);
        }
    }
    found.setup()
}

impl Found {
    /// Takes up what `line` says. What the header said stays; only the end of a document may say what it put off.
    fn note(&mut self, line: &[u8], at_end: bool) {
        let Some(colon) = line.iter().position(|b| *b == b':') else { return };
        let Some((key, value)) = line.split_at_checked(colon) else { return };
        let value = String::from_utf8_lossy(value.get(1..).unwrap_or_default());
        let words: Vec<&str> = value.split_whitespace().collect();
        match key {
            b"%%HiResBoundingBox" | b"%%ExactBoundingBox" => {
                self.fine_box = self.fine_box.or_else(|| a_box(&words));
            }
            b"%%BoundingBox" => self.whole_box = self.whole_box.or_else(|| a_box(&words)),
            // Its name, width and height.
            b"%%DocumentMedia" => {
                if let [_, width, height, ..] = *words.as_slice() {
                    self.media = self.media.or_else(|| Some((side(width)?, side(height)?)));
                }
            }
            b"%%DocumentPaperSizes" | b"%%PaperSize" => {
                let name = words.first().copied().unwrap_or_default();
                let known = PAPERS.iter().find(|(known, ..)| known.eq_ignore_ascii_case(name));
                self.paper = self.paper.or(known.map(|(_, w, h)| (*w, *h)));
            }
            b"%%Orientation" if !at_end || !self.is_landscape => {
                self.is_landscape =
                    words.first().is_some_and(|w| w.eq_ignore_ascii_case("landscape"));
            }
            _ => {}
        }
    }

    fn setup(&self) -> Setup {
        if self.is_eps {
            // The finer box is only believed if it says the same as the other.
            let same =
                |a: &[f64; 4], b: &[f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 2.0);
            let fine = self.fine_box.filter(|f| self.whole_box.is_none_or(|w| same(f, &w)));
            if let Some(area) = fine.or(self.whole_box) {
                return Setup { sheet: Sheet { area, turn: Turn::None }, is_fixed: true };
            }
        }
        // The box of a document that is no EPS file is mostly that of what is drawn on its page, and not the page's.
        let of_a_page = self.whole_box.map(|[_, _, right, top]| (right, top)).filter(is_page);
        let [_, _, right, top] = Setup::default().sheet.area;
        let (width, height) = self.media.or(self.paper).or(of_a_page).unwrap_or((right, top));
        // A page that lies already is not turned.
        let turn = if self.is_landscape && width < height { Turn::Quarter } else { Turn::None };
        Setup { sheet: Sheet { area: [0.0, 0.0, width, height], turn }, is_fixed: false }
    }
}

/// Whether a page of this size is one of the papers, either way up.
fn is_page((width, height): &(f64, f64)) -> bool {
    /// Boxes are rounded to whole points, or are of the size in millimetres.
    const NEAR: f64 = 3.0;
    let near = |a: f64, b: f64| (a - b).abs() <= NEAR;
    PAPERS.iter().any(|(_, w, h)| {
        (near(*width, *w) && near(*height, *h)) || (near(*width, *h) && near(*height, *w))
    })
}

fn number(word: &str) -> Option<f64> {
    word.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() <= FARTHEST)
}

fn side(word: &str) -> Option<f64> {
    number(word).filter(|v| (1.0..=LONGEST).contains(v))
}

/// Left, bottom, right and top, if they are a box.
fn a_box(words: &[&str]) -> Option<[f64; 4]> {
    let [left, bottom, right, top, ..] = *words else { return None };
    let area @ [left, bottom, right, top] =
        [number(left)?, number(bottom)?, number(right)?, number(top)?];
    let is_side = |length: f64| (1.0..=LONGEST).contains(&length);
    (is_side(right - left) && is_side(top - bottom)).then_some(area)
}
