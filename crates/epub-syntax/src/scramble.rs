//! Fonts whose first bytes were changed, so that nobody takes them out of the book by accident: by EPUB's own way (3.3 §4.4)
//! and by Adobe's. The key stands in the book; it is no lock.

/// How a font was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scramble {
    /// The first 1040 bytes, with a SHA-1 of the book's identifier.
    Idpf,
    /// The first 1024 bytes, with the 16 bytes of its UUID.
    Adobe,
}

impl Scramble {
    /// The way that an algorithm's name stands for; any other is a lock.
    pub(crate) fn of(algorithm: &str) -> Option<Self> {
        match algorithm {
            "http://www.idpf.org/2008/embedding" => Some(Self::Idpf),
            "http://ns.adobe.com/pdf/enc#RC" => Some(Self::Adobe),
            _ => None,
        }
    }

    /// Undoes it. `None` if the book's identifier is not one that the way can use.
    pub(crate) fn undo(self, identifier: &str, data: &mut [u8]) -> Option<()> {
        match self {
            Self::Idpf => {
                let kept =
                    identifier.bytes().filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
                mix(data, &sha1(kept), 1040);
            }
            Self::Adobe => mix(data, &uuid(identifier)?, 1024),
        }
        Some(())
    }
}

/// Mixes the first `count` bytes with the key, over and over.
fn mix(data: &mut [u8], key: &[u8], count: usize) {
    for (byte, key) in data.iter_mut().take(count).zip(key.iter().cycle()) {
        *byte ^= key;
    }
}

/// The 16 bytes of a UUID, whatever stands before it (`urn:uuid:`) and between its digits.
fn uuid(identifier: &str) -> Option<[u8; 16]> {
    let digits = identifier.rsplit(':').next()?.chars().filter(|c| !matches!(c, '-' | ' '));
    let mut out = [0u8; 16];
    let mut count = 0usize;
    for digit in digits {
        let digit = u8::try_from(digit.to_digit(16)?).ok()?;
        let place = out.get_mut(count / 2)?;
        *place = place.wrapping_shl(4) | digit;
        count = count.saturating_add(1);
    }
    (count == 32).then_some(out)
}

/// SHA-1 (FIPS 180-4). Broken for signatures, and here only a way to make 20 bytes of a name.
fn sha1(data: impl Iterator<Item = u8>) -> [u8; 20] {
    // The initial value, FIPS 180-4 §5.3.1.
    let mut state = [0x6745_2301u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let (mut block, mut filled, mut bits) = ([0u8; 64], 0usize, 0u64);
    let mut add = |byte: u8| {
        if let Some(place) = block.get_mut(filled) {
            *place = byte;
        }
        filled = filled.wrapping_add(1) % 64;
        if filled == 0 {
            compress(&mut state, &block);
        }
        filled
    };
    let mut at = 0;
    for byte in data {
        at = add(byte);
        bits = bits.wrapping_add(8);
    }
    // One bit, zeros up to 56 bytes of a block, and the length.
    let mut padding = 0x80;
    loop {
        at = if at == 56 && padding == 0 { break } else { add(padding) };
        padding = 0;
    }
    bits.to_be_bytes().into_iter().for_each(|byte| {
        add(byte);
    });
    let mut out = [0u8; 20];
    for (to, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *to = word.to_be_bytes();
    }
    out
}

fn compress(state: &mut [u32; 5], block: &[u8; 64]) {
    // The 80 words are made one after the other, of which only the last 16 are needed.
    let mut last = [0u32; 16];
    for (word, bytes) in last.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    let mut now = *state;
    for round in 0u8..80 {
        let [first, _, third, .., word_13, _, _] = last;
        let word = first;
        let next = (first ^ third ^ last[8] ^ word_13).rotate_left(1);
        last.rotate_left(1);
        last[15] = next;
        let [one, two, three, four, five] = now;
        // The functions and constants of FIPS 180-4 §4.1.1 and §4.2.1, for twenty rounds each.
        let (mixed, constant) = match round {
            0..20 => ((two & three) | (!two & four), 0x5A82_7999),
            20..40 => (two ^ three ^ four, 0x6ED9_EBA1),
            40..60 => ((two & three) | (two & four) | (three & four), 0x8F1B_BCDC),
            _ => (two ^ three ^ four, 0xCA62_C1D6),
        };
        let sum =
            [mixed, five, constant, word].into_iter().fold(one.rotate_left(5), u32::wrapping_add);
        now = [sum, one, two.rotate_left(30), three, four];
    }
    for (sum, part) in state.iter_mut().zip(now) {
        *sum = sum.wrapping_add(part);
    }
}
