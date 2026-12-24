#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
//! What an encrypted PDF is read with (ISO 32000-2 §7.6): RC4 and AES in CBC mode, and the digests
//! keys are made from, MD5 and SHA-2.
//!
//! Only for reading what somebody else encrypted. RC4 and MD5 are broken and are here because old
//! documents use them; nothing here should protect anything new. The look-ups in tables take time
//! that depends on the key, which matters where an attacker can time many uses of a secret: here
//! the document is the attacker's own, or its key is known to whoever typed the password, and the
//! process has no clock and no network to tell anyone.
//!
//! The AES encryption is for one digest, the one revision 6 of the standard security handler
//! hardens passwords with ([`Aes::encrypt`]).

mod aes;
mod md5;
mod rc4;
mod sha2;
mod tables;

pub use aes::{Aes, BLOCK};
pub use md5::md5;
pub use rc4::Rc4;
pub use sha2::{sha256, sha384, sha512};

/// The message of `parts`, one after another, padded as MD5 and SHA-2 are (RFC 1321, 3.1 and 3.2;
/// FIPS 180-4, 5.1): a 1 bit, zeros, and the length in bits as `length` writes it, to whole blocks of
/// `N` bytes. Gives each block to `each`.
fn blocks<const N: usize, const L: usize>(
    parts: &[&[u8]],
    length: impl FnOnce(u64) -> [u8; L],
    mut each: impl FnMut(&[u8; N]),
) {
    let mut block = [0u8; N];
    let mut filled = 0usize;
    let mut bytes = 0u64;
    let mut put = |byte: u8, each: &mut dyn FnMut(&[u8; N])| {
        if let Some(slot) = block.get_mut(filled) {
            *slot = byte;
        }
        filled = filled.saturating_add(1);
        if filled >= N {
            each(&block);
            filled = 0;
        }
        filled
    };
    let mut at = 0;
    for part in parts {
        bytes = bytes.saturating_add(u64::try_from(part.len()).unwrap_or(u64::MAX));
        let mut rest = *part;
        // Whole blocks are read where they lie.
        while at == 0
            && let Some((whole, after)) = rest.split_first_chunk::<N>()
        {
            each(whole);
            rest = after;
        }
        for &byte in rest {
            at = put(byte, &mut each);
        }
    }
    at = put(0x80, &mut each);
    while at != N.saturating_sub(L) {
        at = put(0, &mut each);
    }
    for byte in length(bytes.saturating_mul(8)) {
        put(byte, &mut each);
    }
}
