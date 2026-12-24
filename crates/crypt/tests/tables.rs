//! Every entry of the ciphers' tables worked out again from its definition.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::indexing_slicing,
    reason = "arithmetic on small whole numbers"
)]

#[path = "../src/tables.rs"]
mod tables;

use tables::{DECRYPT, ENCRYPT, MD5_SINES, S_BOX, S_BOX_INVERSE, SHA_ROUNDS, SHA_STARTS};

#[test]
fn md5s_sines() {
    // An f64 holds 2^32 |sin i| to a millionth, and none of the 64 is that near a whole number.
    for (i, got) in (1u32..).zip(MD5_SINES) {
        assert_eq!(got, (f64::from(i).sin().abs() * 4_294_967_296.0) as u32, "sine of {i}");
    }
}

fn primes() -> impl Iterator<Item = u64> {
    (2u64..).filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0))
}

/// The product of `factors` as four limbs of 64 bits, the least first.
fn product(factors: &[u128]) -> [u64; 4] {
    let mut limbs = [1u64, 0, 0, 0];
    for factor in factors {
        let mut out = [0u128; 5];
        for (i, limb) in limbs.iter().enumerate() {
            for (j, part) in [factor & u128::from(u64::MAX), factor >> 64].into_iter().enumerate() {
                let wide = u128::from(*limb) * part;
                if i + j < 4 {
                    out[i + j] += wide & u128::from(u64::MAX);
                    out[i + j + 1] += wide >> 64;
                } else {
                    assert_eq!(wide, 0, "the product fits 256 bits");
                }
            }
        }
        let mut carry = 0;
        for (limb, sum) in limbs.iter_mut().zip(out) {
            let sum = sum + carry;
            *limb = sum as u64;
            carry = sum >> 64;
        }
    }
    limbs
}

/// Whether `bits` are the 64 bits after the point of `prime`'s root: the root's whole part w and
/// those bits make r, the greatest number with r^power <= prime · 2^(64 · power).
fn is_root(prime: u64, power: usize, bits: u64) -> bool {
    let whole =
        (1u128..=u128::from(prime)).take_while(|w| w.pow(power as u32) <= u128::from(prime)).last();
    let root = whole.unwrap_or(0) << 64 | u128::from(bits);
    // prime · 2^(64 · power) is the prime in limb number `power`, and nothing below.
    let below = |r: u128| {
        let limbs = product(&vec![r; power]);
        limbs[power] < prime && limbs[power + 1..].iter().all(|l| *l == 0)
    };
    below(root) && !below(root + 1)
}

#[test]
fn sha2s_roots() {
    for (prime, k) in primes().zip(SHA_ROUNDS) {
        assert!(is_root(prime, 3, k), "the cube root of {prime}");
    }
    for (prime, h) in primes().zip(SHA_STARTS) {
        assert!(is_root(prime, 2, h), "the square root of {prime}");
    }
}

/// The product in GF(2^8), modulo x^8 + x^4 + x^3 + x + 1 (FIPS 197, 4.2).
fn times(a: u8, b: u8) -> u8 {
    let mut product = 0;
    let mut a = u16::from(a);
    for bit in 0..8 {
        if b >> bit & 1 == 1 {
            product ^= a;
        }
        a = a << 1 ^ if a & 0x80 == 0 { 0 } else { 0x11B };
    }
    product as u8
}

#[test]
fn aess_boxes_and_joined_tables() {
    for a in 0..=u8::MAX {
        let inverse = (0..=u8::MAX).find(|b| times(a, *b) == 1).unwrap_or(0);
        let s = (1..5).fold(inverse, |s, n| s ^ inverse.rotate_left(n)) ^ 0x63;
        assert_eq!(S_BOX[usize::from(a)], s);
        assert_eq!(S_BOX_INVERSE[usize::from(s)], a);
        let column = |v: u8, by: [u8; 4]| u32::from_be_bytes(by.map(|m| times(v, m)));
        assert_eq!(ENCRYPT[usize::from(a)], column(s, [2, 1, 1, 3]));
        assert_eq!(DECRYPT[usize::from(s)], column(a, [14, 9, 13, 11]));
    }
}
