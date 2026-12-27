//! PostScript: any bytes as a program, and, from the first byte, words put together from real operators with operands that
//! fit, which get further than bytes do. A program ends, or is ended by its allowance; it is never a panic, and it comes
//! to the same end in slices of any size.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_ps_lang::{End, Machine, Progress, names};

/// Units for a program: a millisecond or two.
const ALLOWANCE: u64 = 1 << 20;

fn run(program: &[u8], slice: u64) -> Option<(End, usize)> {
    let mut machine = Machine::small(program, ALLOWANCE).ok()?;
    loop {
        if let Progress::End(end) = machine.run(slice) {
            return Some((end, machine.operands().len()));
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
    if !matches!(whole, Some((End::DocumentWork, _))) {
        assert_eq!(whole, slices);
    }
});
