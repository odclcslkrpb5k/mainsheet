//! RC4 (never published by RSA; as RFC 6229 tests it).

/// An RC4 key stream.
#[derive(Clone)]
pub struct Rc4 {
    state: [u8; 256],
    i: u8,
    j: u8,
}

impl std::fmt::Debug for Rc4 {
    /// Without the state, which is the key's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rc4")
    }
}

impl Rc4 {
    /// The key stream of `key` (the first 256 bytes of it); an empty key's is that of a zero byte.
    #[must_use]
    pub fn new(key: &[u8]) -> Self {
        let mut rc4 =
            Self { state: std::array::from_fn(|i| u8::try_from(i).unwrap_or(0)), i: 0, j: 0 };
        let key = if key.is_empty() { &[0] } else { key };
        let mut j = 0u8;
        for (i, k) in (0..=u8::MAX).zip(key.iter().cycle()) {
            j = j.wrapping_add(rc4.at(i)).wrapping_add(*k);
            rc4.state.swap(usize::from(i), usize::from(j));
        }
        rc4
    }

    fn at(&self, i: u8) -> u8 {
        self.state.get(usize::from(i)).copied().unwrap_or(0)
    }

    /// Encrypts or decrypts `data` in place with the next of the stream.
    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            self.i = self.i.wrapping_add(1);
            self.j = self.j.wrapping_add(self.at(self.i));
            self.state.swap(usize::from(self.i), usize::from(self.j));
            *byte ^= self.at(self.at(self.i).wrapping_add(self.at(self.j)));
        }
    }
}
