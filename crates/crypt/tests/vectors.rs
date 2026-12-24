//! The ciphers and digests against published vectors, and against other implementations over every
//! length around the block boundaries.
#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "a failure is a test failure")]

use mainsheet_crypt::{Aes, Rc4, md5, sha256, sha384, sha512};
use proptest::prelude::*;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        // Writing to a String cannot fail.
        let _ignored = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> =
        text.chars().map(|c| u8::try_from(c.to_digit(16).unwrap()).unwrap()).collect();
    digits.as_chunks::<2>().0.iter().map(|[h, l]| h << 4 | l).collect()
}

/// 300 bytes with no pattern a block would show: seven times each one's place, and three.
fn message() -> Vec<u8> {
    (0..300usize).map(|i| u8::try_from((i * 7 + 3) % 256).unwrap()).collect()
}

/// The digest of the digests of the message's first n bytes, for every n from none to all: one
/// wrong at any length changes it.
fn at_every_length<const N: usize>(digest: fn(&[&[u8]]) -> [u8; N]) -> String {
    let message = message();
    let digests: Vec<u8> = (0..=message.len()).flat_map(|n| digest(&[&message[..n]])).collect();
    hex(&digest(&[&digests]))
}

#[test]
fn the_digests_match_their_standards_examples() {
    // RFC 1321, A.5; FIPS 180-4's examples (NIST's "abc").
    assert_eq!(hex(&md5(&[b""])), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(&md5(&[b"message digest"])), "f96b697d7cb7938d525a2f31aaf161d0");
    assert_eq!(
        hex(&sha256(&[b"abc"])),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&sha384(&[b"abc"])),
        concat!(
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed",
            "8086072ba1e7cc2358baeca134c825a7",
        )
    );
    assert_eq!(
        hex(&sha512(&[b"abc"])),
        concat!(
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a",
            "2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        )
    );
}

#[test]
fn the_digests_match_another_implementation_at_every_length() {
    // Made with Python's hashlib (OpenSSL).
    assert_eq!(at_every_length(md5), "bbc8219ce2f09cb1b1235ce3b7ef018c");
    assert_eq!(
        at_every_length(sha256),
        "7d917fbd2cf49ddff9ad0a8706bba32d204e92e71d2e369c5a03d6af29278c9f"
    );
    assert_eq!(
        at_every_length(sha384),
        concat!(
            "efec719c84acba157f057b3a8be4ab46d8d39b7f85dca15c051420621873dcdb",
            "f6b165d5061f55337fce615e1957e330",
        )
    );
    assert_eq!(
        at_every_length(sha512),
        concat!(
            "404431b1c0eac12729b20176c61b0e1c561b6b20d2ecbb7ee1126c361943d724",
            "d7c0814a8daf5c3a2a7d3e431a0aaf58c12f96d8c3370582b777fd375c3c972f",
        )
    );
}

#[test]
fn rc4_matches_rfc_6229() {
    // Its first vectors: the streams of the 40-bit and the 128-bit key.
    for (key, stream) in [
        ("0102030405", "b2396305f03dc027ccc3524a0a1118a8"),
        ("0102030405060708090a0b0c0d0e0f10", "9ac7cc9a609d1ef7b2932899cde41b97"),
    ] {
        let mut data = [0; 16];
        Rc4::new(&unhex(key)).apply(&mut data);
        assert_eq!(hex(&data), stream);
    }
}

#[test]
fn aes_matches_fips_197() {
    // Appendix C.1 and C.3: one block, which from a start of zeros is the bare cipher.
    let plain = unhex("00112233445566778899aabbccddeeff");
    for (size, coded) in
        [(16u8, "69c4e0d86a7b0430d8cdb78070b4c55a"), (32, "8ea2b7ca516745bfeafc49904b496089")]
    {
        let key: Vec<u8> = (0..size).collect();
        let aes = Aes::new(&key).unwrap();
        let mut data = plain.clone();
        aes.encrypt(&[0; 16], &mut data);
        assert_eq!(hex(&data), coded);
        aes.decrypt(&[0; 16], &mut data);
        assert_eq!(data, plain);
    }
    for size in [0, 5, 15, 17, 24, 33] {
        assert!(Aes::new(&vec![0; size]).is_none(), "{size}");
    }
}

#[test]
fn aes_chains_blocks_as_openssl_does() {
    let key: Vec<u8> = (0..32usize).map(|i| u8::try_from((i * 29 + 11) % 256).unwrap()).collect();
    let start: [u8; 16] = std::array::from_fn(|i| u8::try_from(i).unwrap());
    // `openssl enc -aes-N-cbc -nopad` of 288 bytes, digested.
    for (key, coded) in [
        (&key[..16], "ac259fcd90fff3d2c01eb2543b6c15d77be111d339e54e232b1954595be89a79"),
        (&key[..], "c1690101e5ae34e8bafd24d64b31001dd1b997216b75a90564c1707d35394940"),
    ] {
        let aes = Aes::new(key).unwrap();
        // Ten bytes more, too few for a block: left as they are.
        let mut data = message()[..298].to_vec();
        aes.encrypt(&start, &mut data);
        assert_eq!(hex(&sha256(&[&data[..288]])), coded);
        assert_eq!(data[288..], message()[288..298]);
        aes.decrypt(&start, &mut data);
        assert_eq!(data, message()[..298]);
    }
}

proptest! {
    #[test]
    fn a_message_digests_alike_however_it_is_cut(cuts in proptest::collection::vec(0usize..=300, 0..6)) {
        let message = message();
        let mut cuts = cuts;
        cuts.extend([0, 300]);
        cuts.sort_unstable();
        let parts: Vec<&[u8]> = cuts.windows(2).map(|w| &message[w[0]..w[1]]).collect();
        prop_assert_eq!(md5(&parts), md5(&[&message]));
        prop_assert_eq!(sha256(&parts), sha256(&[&message]));
        prop_assert_eq!(sha384(&parts), sha384(&[&message]));
        prop_assert_eq!(sha512(&parts), sha512(&[&message]));
    }

    #[test]
    fn rc4_undoes_itself(key in proptest::collection::vec(any::<u8>(), 0..300), data in proptest::collection::vec(any::<u8>(), 0..99)) {
        let mut coded = data.clone();
        Rc4::new(&key).apply(&mut coded);
        Rc4::new(&key).apply(&mut coded);
        prop_assert_eq!(coded, data);
    }
}

#[test]
fn a_key_is_not_shown_by_what_shows_a_cipher() {
    assert_eq!(format!("{:?}", Aes::new(&[7; 16]).unwrap()), "Aes");
    assert_eq!(format!("{:?}", Rc4::new(&[7; 16])), "Rc4");
}
