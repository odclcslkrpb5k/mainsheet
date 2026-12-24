//! AES (FIPS 197) with keys of 128 and 256 bits, in CBC mode (NIST SP 800-38A, 6.2).

use crate::tables::{DECRYPT, ENCRYPT, S_BOX, S_BOX_INVERSE};

/// The size of a block, in bytes, whatever the key's.
pub const BLOCK: usize = 16;

/// A block, or a round's key, as four columns, first byte on top.
type Columns = [u32; 4];

/// An AES key, ready to use both ways.
#[derive(Clone)]
pub struct Aes {
    /// The key of each round, in the order encryption takes them; the first and the last apart.
    first: Columns,
    middle: Vec<Columns>,
    last: Columns,
    /// The middle ones in the order decryption takes them, as its rounds want them (5.3.5).
    middle_inverse: Vec<Columns>,
}

impl std::fmt::Debug for Aes {
    /// Without the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Aes")
    }
}

/// `table`'s entry for a byte.
fn look<T: Copy + Default>(table: &[T; 256], byte: u8) -> T {
    table.get(usize::from(byte)).copied().unwrap_or_default()
}

/// A column from `table` (one of the joined ones) for a byte of each of four columns.
fn mix(table: &[u32; 256], [a, b, c, d]: [u8; 4]) -> u32 {
    look(table, a)
        ^ look(table, b).rotate_right(8)
        ^ look(table, c).rotate_right(16)
        ^ look(table, d).rotate_right(24)
}

/// The columns `rows` takes: from each of four columns, the byte of its own row. `s` holds the
/// block's columns as bytes.
fn encrypt_rows([a, b, c, d]: [[u8; 4]; 4]) -> [[u8; 4]; 4] {
    // ShiftRows (5.1.2): row r comes from r columns further on.
    let shifted = |a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4]| [a[0], b[1], c[2], d[3]];
    [shifted(a, b, c, d), shifted(b, c, d, a), shifted(c, d, a, b), shifted(d, a, b, c)]
}

fn decrypt_rows([a, b, c, d]: [[u8; 4]; 4]) -> [[u8; 4]; 4] {
    // InvShiftRows (5.3.1): row r comes from r columns before.
    let shifted = |a: [u8; 4], d: [u8; 4], c: [u8; 4], b: [u8; 4]| [a[0], d[1], c[2], b[3]];
    [shifted(a, d, c, b), shifted(b, a, d, c), shifted(c, b, a, d), shifted(d, c, b, a)]
}

fn add(a: Columns, b: Columns) -> Columns {
    let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a, b);
    [a0 ^ b0, a1 ^ b1, a2 ^ b2, a3 ^ b3]
}

fn columns(block: &[u8; BLOCK]) -> Columns {
    let mut out = [0; 4];
    for (column, bytes) in out.iter_mut().zip(block.as_chunks::<4>().0) {
        *column = u32::from_be_bytes(*bytes);
    }
    out
}

fn bytes(columns: Columns) -> [u8; BLOCK] {
    let mut out = [0; BLOCK];
    for (bytes, column) in out.as_chunks_mut::<4>().0.iter_mut().zip(columns) {
        *bytes = column.to_be_bytes();
    }
    out
}

impl Aes {
    /// The schedule of `key` (5.2); `None` unless it is 16 or 32 bytes long.
    #[must_use]
    pub fn new(key: &[u8]) -> Option<Self> {
        let rounds = match key.len() {
            16 => 10usize,
            32 => 14,
            _ => return None,
        };
        let mut words: Vec<u32> =
            key.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect();
        let size = words.len();
        let substituted = |w: u32| u32::from_be_bytes(w.to_be_bytes().map(|b| look(&S_BOX, b)));
        // The round constant: 1, doubled in GF(2^8) each time.
        let mut constant = 1u8;
        let wanted = rounds.saturating_add(1).saturating_mul(4);
        for i in size..wanted {
            let mut w = words.last().copied()?;
            if i.is_multiple_of(size) {
                w = substituted(w.rotate_left(8)) ^ u32::from(constant) << 24;
                constant = constant << 1 ^ if constant & 0x80 == 0 { 0 } else { 0x1B };
            } else if size > 6 && i.checked_rem(size) == Some(4) {
                w = substituted(w);
            }
            words.push(words.get(i.checked_sub(size)?)? ^ w);
        }
        let (&first, rest) = words.as_chunks::<4>().0.split_first()?;
        let (&last, middle) = rest.split_last()?;
        // DECRYPT holds InvMixColumns of the inverse S-box's bytes: of a byte's S-box, the byte's own.
        let unmixed = |w: u32| mix(&DECRYPT, w.to_be_bytes().map(|b| look(&S_BOX, b)));
        Some(Self {
            first,
            middle: middle.to_vec(),
            last,
            middle_inverse: middle.iter().rev().map(|k| k.map(unmixed)).collect(),
        })
    }

    fn encrypt_block(&self, block: Columns) -> Columns {
        let mut s = add(block, self.first);
        for key in &self.middle {
            s = add(encrypt_rows(s.map(u32::to_be_bytes)).map(|b| mix(&ENCRYPT, b)), *key);
        }
        let last = encrypt_rows(s.map(u32::to_be_bytes)).map(|b| b.map(|b| look(&S_BOX, b)));
        add(last.map(u32::from_be_bytes), self.last)
    }

    fn decrypt_block(&self, block: Columns) -> Columns {
        let mut s = add(block, self.last);
        for key in &self.middle_inverse {
            s = add(decrypt_rows(s.map(u32::to_be_bytes)).map(|b| mix(&DECRYPT, b)), *key);
        }
        let first =
            decrypt_rows(s.map(u32::to_be_bytes)).map(|b| b.map(|b| look(&S_BOX_INVERSE, b)));
        add(first.map(u32::from_be_bytes), self.first)
    }

    /// Decrypts the whole blocks of `data` in place, chained from `start` (an initialization vector);
    /// what is left over at the end, less than a block, stays as it is.
    pub fn decrypt(&self, start: &[u8; BLOCK], data: &mut [u8]) {
        let mut before = columns(start);
        for block in data.as_chunks_mut::<BLOCK>().0 {
            let this = columns(block);
            *block = bytes(add(self.decrypt_block(this), before));
            before = this;
        }
    }

    /// Encrypts the whole blocks of `data` in place, chained from `start`; what is left over at the
    /// end, less than a block, stays as it is.
    pub fn encrypt(&self, start: &[u8; BLOCK], data: &mut [u8]) {
        let mut before = columns(start);
        for block in data.as_chunks_mut::<BLOCK>().0 {
            before = self.encrypt_block(add(columns(block), before));
            *block = bytes(before);
        }
    }
}
