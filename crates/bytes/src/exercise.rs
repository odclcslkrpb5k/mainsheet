//! A driver for fuzzing and its seed replay: reads operations from the input and applies them to a
//! [`Reader`] over the same input, checking the reader's invariants after each. Returns the first
//! broken invariant instead of panicking, so the no-panic block holds here too; the fuzz target
//! panics on it.

use crate::{Reader, rfind};

/// Runs the operations encoded in `data` over `data`.
///
/// # Errors
/// A description of the first invariant that did not hold.
pub fn exercise(data: &[u8]) -> Result<(), String> {
    let mut ops = Reader::new(data);
    let mut r = Reader::new(data);
    while let Ok(op) = ops.u8() {
        let arg = usize::from(ops.u8().unwrap_or(0));
        let before = r.position();
        match op % 8 {
            0 => drop(r.u8()),
            1 => drop(r.u16_be()),
            2 => drop(r.u32_le()),
            3 => {
                if let Ok(bytes) = r.take(arg) {
                    let expected = before.checked_add(arg).and_then(|end| data.get(before..end));
                    if Some(bytes) != expected {
                        return Err(format!("take({arg}) at {before} returned other bytes"));
                    }
                }
            }
            4 => drop(r.seek(arg)),
            5 => drop(r.take_while(|b| b != 0)),
            6 => drop(r.take_reader(arg).map(|mut s| s.take_while(|_| true))),
            _ => drop(rfind(r.rest(), b"%%EOF")),
        }
        if r.position() > data.len() {
            return Err(format!("position {} past the end {}", r.position(), data.len()));
        }
        if r.position().checked_add(r.remaining()) != Some(data.len()) {
            return Err(format!(
                "position {} + remaining {} != length",
                r.position(),
                r.remaining()
            ));
        }
    }
    Ok(())
}
