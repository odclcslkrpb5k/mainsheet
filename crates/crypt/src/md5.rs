//! MD5 (RFC 1321).

use crate::tables::MD5_SINES;

/// The state MD5 starts from (3.3): the bytes 01 23 45 67 89 AB CD EF and back again.
const START: [u32; 4] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];

/// How far each step of the four rounds turns its sum, four steps in turn (3.4).
const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];

/// The MD5 digest of `parts`, one after another.
#[must_use]
pub fn md5(parts: &[&[u8]]) -> [u8; 16] {
    let mut state = START;
    crate::blocks::<64, 8>(parts, u64::to_le_bytes, |block| {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for (i, sine) in (0u32..).zip(MD5_SINES) {
            // Each round mixes in its own way, and takes the words in its own order.
            let (mixed, word) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((b & d) | (c & !d), i.wrapping_mul(5).wrapping_add(1)),
                2 => (b ^ c ^ d, i.wrapping_mul(3).wrapping_add(5)),
                _ => (c ^ (b | !d), i.wrapping_mul(7)),
            };
            let word = pick(&words, word % 16);
            let turn = pick(&pick(&TURNS, i / 16), i % 4);
            let sum = a.wrapping_add(mixed).wrapping_add(word).wrapping_add(sine);
            (a, b, c, d) = (d, b.wrapping_add(sum.rotate_left(turn)), b, c);
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    });
    let mut out = [0; 16];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_le_bytes();
    }
    out
}

/// Entry `i` of `from`, which has it.
fn pick<T: Copy + Default, const N: usize>(from: &[T; N], i: u32) -> T {
    usize::try_from(i).ok().and_then(|i| from.get(i)).copied().unwrap_or_default()
}
