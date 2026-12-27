//! What a PostScript file may be wrapped in (docs/plan-postscript.md §6): nothing, a Ctrl-D, the header of a printer job,
//! or the binary header that DOS programs gave an EPS file with a preview. `mainsheet-viewer` judges the beginning of a
//! file by the same grammar; `tests/run.rs` holds the two together.

/// How far into a file the program may begin: as much as the dispatcher reads.
const HEAD: usize = 1024;

/// What a printer job begins and ends with: "universal exit language".
const JOB: &[u8] = b"\x1b%-12345X";

/// The end of a transmission, which serial lines had before and behind a job.
const CTRL_D: u8 = 4;

/// The program in `file`, if there is one.
#[must_use]
pub fn program(file: &[u8]) -> Option<&[u8]> {
    if let Some(rest) = file.strip_prefix(b"\xc5\xd0\xd3\xc6") {
        // Where the program is, and how long; then the same of two previews.
        let (start, rest) = rest.split_first_chunk::<4>()?;
        let (length, _) = rest.split_first_chunk::<4>()?;
        let start = usize::try_from(u32::from_le_bytes(*start)).ok()?;
        let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
        // Some say more than there is, and what there is may do.
        let end = start.checked_add(length)?.min(file.len());
        let inner = file.get(start..end)?;
        return inner.starts_with(b"%!").then(|| ended(inner));
    }
    let mut rest = file.strip_prefix(&[CTRL_D]).unwrap_or(file);
    while let Some(job) = rest.strip_prefix(JOB) {
        rest = job;
        while rest.starts_with(b"@PJL") {
            let line = rest.iter().position(|b| *b == b'\n')?;
            rest = rest.get(line.checked_add(1)?..)?;
        }
    }
    let begins = file.len().checked_sub(rest.len())?;
    let is_near = begins.checked_add(2)? <= HEAD;
    (is_near && rest.starts_with(b"%!")).then(|| ended(rest))
}

/// `program` without what a job or a transmission ends with: read on, that would be a word nobody has defined.
fn ended(program: &[u8]) -> &[u8] {
    let mut rest = program;
    loop {
        let shorter = rest.trim_ascii_end();
        let shorter = shorter.strip_suffix(&[CTRL_D]).unwrap_or(shorter);
        let shorter = shorter.strip_suffix(JOB).unwrap_or(shorter);
        if shorter.len() == rest.len() {
            return rest;
        }
        rest = shorter;
    }
}
