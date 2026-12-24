//! SHA-256, SHA-384 and SHA-512 (FIPS 180-4).

use crate::tables::{SHA_ROUNDS, SHA_STARTS};

/// The words SHA-2 works in: what differs between SHA-256 (32 bits) and SHA-512 (64).
trait Word: Copy + Default {
    /// 6.1.2 and 6.3.1's functions: Σ0, Σ1, σ0 and σ1 (4.1.2, 4.1.3).
    fn big0(self) -> Self;
    fn big1(self) -> Self;
    fn small0(self) -> Self;
    fn small1(self) -> Self;
    fn plus(self, other: Self) -> Self;
    fn choose(self, one: Self, other: Self) -> Self;
    fn majority(self, b: Self, c: Self) -> Self;
}

macro_rules! word {
    ($word:ty, [$($big0:literal),*], [$($big1:literal),*], [$a0:literal, $b0:literal, $c0:literal],
     [$a1:literal, $b1:literal, $c1:literal]) => {
        impl Word for $word {
            fn big0(self) -> Self {
                0 $(^ self.rotate_right($big0))*
            }
            fn big1(self) -> Self {
                0 $(^ self.rotate_right($big1))*
            }
            fn small0(self) -> Self {
                self.rotate_right($a0) ^ self.rotate_right($b0) ^ (self >> $c0)
            }
            fn small1(self) -> Self {
                self.rotate_right($a1) ^ self.rotate_right($b1) ^ (self >> $c1)
            }
            fn plus(self, other: Self) -> Self {
                self.wrapping_add(other)
            }
            fn choose(self, one: Self, other: Self) -> Self {
                (self & one) ^ (!self & other)
            }
            fn majority(self, b: Self, c: Self) -> Self {
                (self & b) ^ (self & c) ^ (b & c)
            }
        }
    };
}
word!(u32, [2, 13, 22], [6, 11, 25], [7, 18, 3], [17, 19, 10]);
word!(u64, [28, 34, 39], [14, 18, 41], [1, 8, 7], [19, 61, 6]);

/// One block (6.2.2, 6.4.2): the schedule is kept as its last sixteen words.
#[expect(clippy::many_single_char_names, reason = "the standard's own names")]
fn compress<W: Word>(state: &mut [W; 8], mut w: [W; 16], rounds: impl Iterator<Item = W>) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for k in rounds {
        let [now, second, .., tenth, _, _, _, _, fifteenth, _] = w;
        let t1 = h.plus(e.big1()).plus(e.choose(f, g)).plus(k).plus(now);
        let t2 = a.big0().plus(a.majority(b, c));
        (h, g, f, e, d, c, b, a) = (g, f, e, d.plus(t1), c, b, a, t1.plus(t2));
        w.rotate_left(1);
        if let Some(last) = w.last_mut() {
            *last = fifteenth.small1().plus(tenth).plus(second.small0()).plus(now);
        }
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *s = s.plus(v);
    }
}

/// The upper half of `word`.
fn upper(word: u64) -> u32 {
    u32::try_from(word >> 32).unwrap_or(0)
}

/// The SHA-256 digest of `parts`, one after another.
#[must_use]
pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut state = [0u32; 8];
    for (s, start) in state.iter_mut().zip(SHA_STARTS) {
        *s = upper(start);
    }
    crate::blocks::<64, 8>(parts, u64::to_be_bytes, |block| {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        compress(&mut state, words, SHA_ROUNDS.iter().take(64).map(|k| upper(*k)));
    });
    let mut out = [0; 32];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    out
}

/// SHA-512 from the state that begins at `start` in [`SHA_STARTS`], cut to `N` bytes.
fn sha512_from<const N: usize>(start: usize, parts: &[&[u8]]) -> [u8; N] {
    let mut state = [0u64; 8];
    for (s, start) in state.iter_mut().zip(SHA_STARTS.iter().skip(start)) {
        *s = *start;
    }
    let length = |bits: u64| u128::from(bits).to_be_bytes();
    crate::blocks::<128, 16>(parts, length, |block| {
        let mut words = [0u64; 16];
        for (word, bytes) in words.iter_mut().zip(block.as_chunks::<8>().0) {
            *word = u64::from_be_bytes(*bytes);
        }
        compress(&mut state, words, SHA_ROUNDS.iter().copied());
    });
    let mut out = [0; N];
    for (bytes, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    out
}

/// The SHA-384 digest of `parts`, one after another.
#[must_use]
pub fn sha384(parts: &[&[u8]]) -> [u8; 48] {
    sha512_from(8, parts)
}

/// The SHA-512 digest of `parts`, one after another.
#[must_use]
pub fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    sha512_from(0, parts)
}
