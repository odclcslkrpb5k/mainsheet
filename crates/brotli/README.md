# mainsheet-brotli

Brotli (RFC 7932), decoded for untrusted input and held to the Paranoid standard: no dependencies, no `unsafe`
code, no panics. Mainsheet uses it for PDF's `/BrotliDecode`. It was written in Mainsheet (2026-12-26) to be offered
to `paranoid-codecs`, and has the interface of `paranoid-inflate`.

```rust
let out = mainsheet_brotli::decode(&input, limit);       // out.data, out.problem
let mut work = 0;
let out = mainsheet_brotli::decode_metered(&input, limit, allowance, &mut work);
```

## Decisions

- **Output is capped by the caller's `limit`,** and a broken stream keeps what it decoded: `Decoded::problem` says
  why it ended. *Why:* a few bytes of Brotli can stand for gigabytes, and readers of damaged files show what there is.
- **Memory follows what is written, not what a header says.** The window (up to 16 MiB) and a meta-block's length (up
  to 16 MiB) are believed only as bounds. The output is the window: distances reach back into it, so there is no
  second buffer. It doubles as it fills, and is reserved fallibly.
- **Whatever input and output bytes do not account for is charged before it is done.** *Why:* a prefix code of one
  symbol takes no bits, so 1.5 KB can ask for 768 tables, and a command can take no input at all. Charged are the
  tables (128 units for a code of up to four symbols, 2048 for one whose lengths are listed), context maps (8 for an
  entry), commands and changes of blocks (24), dictionary words (64) and meta-blocks (16). A unit is about a
  nanosecond: `tests/meter.rs` measures eight kinds of streams, from 0.15 to 1.4 ns a unit in a release build
  (0.06 for stored bytes), and fails where one costs 16 times the cheapest.
- **Strict where the reference is.** Lengths not in their shortest form, set reserved bits, padding that is not zero,
  codes that do not add up and references past the dictionary are errors, as in `google/brotli`. What follows the end
  of the stream is not looked at: in a PDF that is often an end of line.
- **Large windows are refused.** They are an extension of `google/brotli`'s, not of the RFC; the pattern that announces
  them is the one that the RFC calls invalid.
- **The static dictionary is data that nobody reads before a stream names a word** (`src/dictionary.bin`, 122,784
  bytes, `include_bytes!`).
- **Dictionary, transformations and context tables are generated from the RFC's text** by `tools/gen-brotli-tables`,
  which checks each against the length and the CRC-32 that the RFC states. The dictionary was also compared with the
  one in `google/brotli` 1.2.0: equal.
- **Two-level tables, eight bits first,** as the reference has them: a code of up to 15 bits takes two looks at the
  most. All tables of a meta-block lie in one list, whose room the next one uses again.
- **Speed in safe Rust:** 120 to 180 MB/s on binaries and 640 on prose (static musl, 2026-12-26), against 260 to 330
  and 950 for `google/brotli` 1.2.0 on the same machine. Copies of up to 64 bytes go 16 at a time, the last block
  running over into room that later output overwrites; that alone gave a third.
  *Tried and dropped:* a loop of its own for blocks whose contexts share one code, which was no faster.

## How it was tested

- **Against the reference** (`google/brotli` 1.2.0's libraries, 2026-12-26; not part of the tests, since it is not a
  Rust crate): 347 streams of ten kinds of data at up to nine qualities and four windows, equal byte for byte; and 1.1
  million short streams, three quarters of them damaged, for which the verdict, the bytes of the good ones, and the
  common beginning of what the bad ones gave are the same without exception.
- **In `tests/brotli.rs`:** five streams of the reference's encoder, cut in a hundred places each and at the limits that
  matter; streams written bit by bit from the RFC for its rules and each error; 4,133 dictionary words of all lengths
  and shapes against the reference's; damaged streams and noise.
- **Fuzzed** (`fuzz/fuzz_targets/brotli.rs`): no panic, never past the limit or the allowance, and a smaller limit
  gives the beginning of what a larger one does. The last found a word cut by the limit before it got its capitals,
  on the first run.
- **Mutation testing** (2026-12-26): 285 of 320 changes to the code are caught. Two of the others showed gaps, which
  have tests now; the rest change nothing that can be seen: bits that never overlap joined by `^`, tables larger than
  they need be, and the fast copy, without which the slow one does the same.
