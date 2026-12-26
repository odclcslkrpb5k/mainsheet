//! Setting the text of a form field: how large, in which lines, and where each stands. The rules are
//! `PDFium`'s (its `CPVT_VariableText`), so that a value lies where other programs put it.

/// The sizes that a text of no stated size is tried in, in points, from the smallest up.
const SIZES: [f64; 25] = [
    4.0, 6.0, 8.0, 9.0, 10.0, 12.0, 14.0, 18.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 55.0,
    60.0, 70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 130.0, 144.0,
];
/// How many of them a text of several lines is tried in: a quarter, since it is to be read, not to fill.
const SIZES_OF_LINES: usize = 6;
/// How much wider or higher than its room a text may be and still fit in it: what is lost in rounding.
const ROUNDING: f64 = 0.0001;

/// Where a line stands between the sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Middle,
    Right,
}

/// How a text is to be set.
#[derive(Debug, Clone, Copy)]
pub(super) struct Way {
    /// The room it has.
    pub(super) width: f64,
    pub(super) height: f64,
    /// Its size in points; `None` for what fits.
    pub(super) size: Option<f64>,
    pub(super) side: Side,
    /// It goes on in another line where one is full.
    pub(super) lines: bool,
    /// So many cells of the same width with a letter in each.
    pub(super) cells: Option<u32>,
}

/// A letter to set: which, and how wide it is in parts of its size.
#[derive(Debug, Clone, Copy)]
pub(super) struct Piece {
    pub(super) letter: char,
    pub(super) width: f64,
}

/// A run of letters set: which, and where its line begins, from the room's upper left, up being negative.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub(super) letters: std::ops::Range<usize>,
    pub(super) x: f64,
    pub(super) y: f64,
}

/// A text as set.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Set {
    pub(super) size: f64,
    pub(super) runs: Vec<Run>,
    /// How much it takes up.
    pub(super) width: f64,
    pub(super) height: f64,
}

/// Sets `pieces`, whose letters reach from `low` (below the line, so negative) to `high`, in parts of their
/// size.
pub(super) fn set(pieces: &[Piece], (low, high): (f64, f64), way: &Way) -> Set {
    let line = high - low;
    let lines_at = |size: f64| broken(pieces, size, way);
    let size = way.size.unwrap_or_else(|| {
        let tried = SIZES.get(..if way.lines { SIZES_OF_LINES } else { SIZES.len() });
        let fits = |size: &f64| {
            let lines = lines_at(*size);
            let widest = lines.iter().map(|l| l.1).fold(0.0, f64::max);
            widest <= way.width + ROUNDING && in_all(&lines) * line * size <= way.height + ROUNDING
        };
        let tried = tried.unwrap_or_default();
        tried.iter().copied().take_while(fits).last().unwrap_or(SIZES[0])
    });
    if let Some(cells) = way.cells {
        return in_cells(pieces, (low, high), way, cells, size);
    }
    let lines = lines_at(size);
    let mut y = 0.0;
    let mut runs = Vec::with_capacity(lines.len());
    for (letters, width) in &lines {
        let x = match way.side {
            Side::Left => 0.0,
            Side::Middle => (way.width - width) / 2.0,
            Side::Right => way.width - width,
        };
        runs.push(Run { letters: letters.clone(), x, y: y - high * size });
        y -= line * size;
    }
    let width = lines.iter().map(|l| l.1).fold(0.0, f64::max);
    Set { size, runs, width, height: -y }
}

/// How many `lines` there are.
fn in_all<T>(lines: &[T]) -> f64 {
    f64::from(u32::try_from(lines.len()).unwrap_or(u32::MAX))
}

/// Each letter in the middle of its cell.
fn in_cells(pieces: &[Piece], (low, high): (f64, f64), way: &Way, cells: u32, size: f64) -> Set {
    let cell = way.width / f64::from(cells.max(1));
    let letters = u32::try_from(pieces.len()).unwrap_or(u32::MAX);
    let first = match way.side {
        Side::Left => 0,
        Side::Middle => cells.saturating_sub(letters) / 2,
        Side::Right => cells.saturating_sub(letters),
    };
    let runs = (first..cells)
        .zip(pieces.iter().enumerate())
        .map(|(at, (i, piece))| Run {
            letters: i..i.saturating_add(1),
            x: cell * (f64::from(at) + 0.5) - piece.width * size / 2.0,
            y: -high * size,
        })
        .collect();
    Set { size, runs, width: way.width, height: (high - low) * size }
}

/// The lines of `pieces` at `size`, each with its width. Those the text itself ends are ended, and where they
/// may go on, a line that is full ends at the last place it may, or else where it is full.
fn broken(pieces: &[Piece], size: f64, way: &Way) -> Vec<(std::ops::Range<usize>, f64)> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut width = 0.0;
    // The last place that the line may end at, and its width up to there.
    let mut place: Option<(usize, f64)> = None;
    let mut before: Option<char> = None;
    for (at, piece) in pieces.iter().enumerate() {
        if way.lines && piece.letter == '\n' {
            lines.push((start..at, width));
            (start, width, place, before) = (at.saturating_add(1), 0.0, None, None);
            continue;
        }
        if at > start && before.is_some_and(|b| may_end_between(b, piece.letter)) {
            place = Some((at, width));
        }
        let more = piece.width * size;
        if way.lines && at > start && width + more > way.width {
            let (end, to_there) = place.take().unwrap_or((at, width));
            lines.push((start..end, to_there));
            // What came after that place goes on in the next line.
            (start, width) = (end, width - to_there);
        }
        width += more;
        before = Some(piece.letter);
    }
    lines.push((start..pieces.len(), width));
    lines
}

/// Whether a line may end between two letters.
fn may_end_between(one: char, next: char) -> bool {
    let space = |c: char| matches!(c, ' ' | '\u{3000}');
    let joins = |c: char| matches!(c, '-' | '\'');
    let money = |c: char| matches!(c, '$' | '£' | '¥' | '¢' | '€' | '₩' | '№');
    let ideograph = crate::reading::is_ideograph;
    let mark = |c: char| c.is_ascii_punctuation() && !money(c);
    let word = |c: char| c.is_alphanumeric() && !ideograph(c);
    if (word(one) && word(next)) || space(next) || mark(next) || joins(one) || joins(next) {
        return false;
    }
    if space(one) || mark(one) {
        return true;
    }
    !money(one) && (money(next) || ideograph(next) || ideograph(one))
}
