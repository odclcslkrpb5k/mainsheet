//! The standard security handler (ISO 32000-2 §7.6): from the encryption dictionary and a password
//! to the key, and from the key to each string and stream. Reading only, in every version there has
//! been: RC4 of 40 to 128 bits (revisions 2 to 4), AES of 128 bits (4) and of 256 (5, 6).
//!
//! What a document forbids its readers (`/P`: printing, copying) is no part of its secrecy, and is
//! not looked at beyond its place in the key.

use std::collections::BTreeMap;

use mainsheet_crypt::{Aes, BLOCK, Rc4, md5, sha256, sha384, sha512};

use crate::object::{Dict, Object, Ref, Stream};
use crate::{Document, Error};

/// What a short password is filled up with (§7.6.4.3.2, algorithm 2, step a), as the standard
/// lists it.
const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

/// The most of a password that counts, in revisions 5 and 6 (algorithm 2.A, step a).
const MAX_PASSWORD: usize = 127;

/// Where revisions 5 and 6 keep things in `/O` and `/U` (§7.6.4.4.7 and 8): a digest of 32 bytes,
/// then two salts of 8, one for checking the password and one for the key.
const DIGEST: usize = 32;
const SALTS: usize = 40;
const ENTRY: usize = 48;

/// How a string or a stream is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    /// It is not (`Identity`).
    Plain,
    Rc4,
    /// AES, 128 bits, a key for each object.
    Aes128,
    /// AES, 256 bits, the document's key.
    Aes256,
}

/// The encryption dictionary, read; not yet a key.
#[derive(Debug)]
struct Scheme {
    revision: i64,
    /// The key's length in bytes, up to revision 4.
    length: usize,
    owner: Vec<u8>,
    user: Vec<u8>,
    owner_key: Vec<u8>,
    user_key: Vec<u8>,
    permissions: [u8; 4],
    metadata: bool,
    id: Vec<u8>,
}

/// What an encrypted document is read with.
#[derive(Debug)]
pub(crate) struct Security {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    /// The crypt filters by name, for a stream that names its own.
    filters: BTreeMap<Vec<u8>, Method>,
    /// Whether the document's metadata is encrypted with the rest.
    metadata: bool,
    /// The encryption dictionary, when it is an object: its strings are as they are.
    dictionary: Option<u32>,
}

/// The first `n` bytes of `bytes`, if it has them.
fn head(bytes: &[u8], n: usize) -> Option<&[u8]> {
    bytes.get(..n)
}

impl Security {
    /// What `document` is read with, given `password`; `None` for one that is not encrypted, which
    /// includes one whose encryption dictionary is not there (so both oracles take it).
    ///
    /// # Errors
    /// [`Error::Locked`] for the wrong password, [`Error::UnknownEncryption`] for a handler or a
    /// version this is not.
    pub(crate) fn read(document: &Document<'_>, password: &[u8]) -> Result<Option<Self>, Error> {
        let trailer = document.trailer();
        let Some(entry) = trailer.get(b"Encrypt") else { return Ok(None) };
        let Ok(Object::Dict(dict)) = document.resolve(entry) else { return Ok(None) };
        let dictionary = if let Object::Ref(r) = entry { Some(r.num) } else { None };
        let get = |dict: &Dict, key: &[u8]| {
            dict.get(key).and_then(|v| document.resolve(v).ok()).unwrap_or(Object::Null)
        };
        if get(&dict, b"Filter").as_name() != Some(b"Standard") {
            return Err(Error::UnknownEncryption);
        }
        let int = |dict: &Dict, key: &[u8]| get(dict, key).as_int();
        let string = |key: &[u8]| get(&dict, key).as_string().unwrap_or_default().to_vec();
        let metadata = get(&dict, b"EncryptMetadata") != Object::Bool(false);
        let version = int(&dict, b"V").unwrap_or(0);
        let mut filters = BTreeMap::from([(b"Identity".to_vec(), Method::Plain)]);
        let (strings, streams) = match version {
            1 | 2 => (Method::Rc4, Method::Rc4),
            4 | 5 => {
                if let Object::Dict(named) = get(&dict, b"CF") {
                    for (name, _) in &named.0 {
                        let method = get(&named, name.as_bytes());
                        let method = method.as_dict().map(|f| get(f, b"CFM"));
                        let method = match method.as_ref().and_then(Object::as_name) {
                            Some(b"V2") => Method::Rc4,
                            Some(b"AESV2") => Method::Aes128,
                            Some(b"AESV3") => Method::Aes256,
                            Some(b"None") | None => Method::Plain,
                            Some(_) => continue,
                        };
                        filters.insert(name.as_bytes().to_vec(), method);
                    }
                }
                let named = |key: &[u8]| {
                    let name = get(&dict, key);
                    let name = name.as_name().unwrap_or(b"Identity");
                    filters.get(name).copied().ok_or(Error::UnknownEncryption)
                };
                (named(b"StrF")?, named(b"StmF")?)
            }
            _ => return Err(Error::UnknownEncryption),
        };
        // A key's length is in bits, by eights from 40; version 1 has only the least, version 4 only
        // the most.
        let length = match version {
            1 => 5,
            2 => int(&dict, b"Length").and_then(|n| usize::try_from(n / 8).ok()).unwrap_or(5),
            _ => 16,
        };
        let id = trailer.get(b"ID").and_then(|id| document.resolve(id).ok());
        let id = id.as_ref().and_then(Object::as_array).and_then(|a| a.first());
        let id = id.and_then(|id| document.resolve(id).ok());
        let permissions = int(&dict, b"P").unwrap_or(0).to_le_bytes();
        let [p0, p1, p2, p3, ..] = permissions;
        let scheme = Scheme {
            revision: int(&dict, b"R").unwrap_or(0),
            length: length.clamp(5, 16),
            owner: string(b"O"),
            user: string(b"U"),
            owner_key: string(b"OE"),
            user_key: string(b"UE"),
            // Written as a signed number or not, its low 32 bits count.
            permissions: [p0, p1, p2, p3],
            metadata,
            id: id.as_ref().and_then(Object::as_string).map_or_default(<[u8]>::to_vec),
        };
        if !(2..=6).contains(&scheme.revision) || (version == 5) != (scheme.revision > 4) {
            return Err(Error::UnknownEncryption);
        }
        let key = match scheme.key(password) {
            Some(key) => key,
            // Only what is attached is encrypted, and that is never opened.
            None if (strings, streams) == (Method::Plain, Method::Plain) => Vec::new(),
            None => return Err(Error::Locked),
        };
        Ok(Some(Self { key, strings, streams, filters, metadata, dictionary }))
    }

    /// Whether the strings of object `number` are encrypted.
    pub(crate) fn covers(&self, number: u32) -> bool {
        self.strings != Method::Plain && self.dictionary != Some(number)
    }

    /// Decrypts every string in `object`, which is object `id`. `spend` is asked for the work of
    /// each, and stops it all by saying no.
    pub(crate) fn open_strings(
        &self,
        object: &mut Object,
        id: Ref,
        spend: &impl Fn(usize) -> bool,
    ) -> Result<(), Error> {
        match object {
            Object::String(bytes) if !bytes.is_empty() => {
                if !spend(bytes.len().saturating_mul(BYTE_WORK).saturating_add(KEY_WORK)) {
                    return Err(Error::TooLarge);
                }
                self.open(self.strings, id, bytes);
            }
            Object::Array(items) => {
                for item in items {
                    self.open_strings(item, id, spend)?;
                }
            }
            Object::Dict(dict) | Object::Stream(Stream { dict, .. }) => {
                for (_, value) in &mut dict.0 {
                    self.open_strings(value, id, spend)?;
                }
            }
            Object::Null
            | Object::Bool(_)
            | Object::Int(_)
            | Object::Real(_)
            | Object::String(_)
            | Object::Name(_)
            | Object::Ref(_) => {}
        }
        Ok(())
    }

    /// Decrypts `data`, the bytes of the stream with `dict`, object `id`, in place. `false` if the
    /// stream is not encrypted, or not in a way this knows.
    pub(crate) fn open_stream(&self, dict: &Dict, id: Ref, data: &mut Vec<u8>) -> bool {
        let method = match dict.name(b"Type") {
            // The cross-reference table cannot be behind the key it leads to (§7.5.8.2).
            Some(b"XRef") => Method::Plain,
            Some(b"Metadata") if !self.metadata => Method::Plain,
            _ => match crypt_filter(dict) {
                Some(name) => self.filters.get(name).copied().unwrap_or(Method::Plain),
                None => self.streams,
            },
        };
        self.open(method, id, data);
        method != Method::Plain
    }

    /// Decrypts `data`, a string or a stream's bytes in object `id`.
    fn open(&self, method: Method, id: Ref, data: &mut Vec<u8>) {
        match method {
            Method::Plain => {}
            Method::Rc4 => Rc4::new(&self.object_key(id, b"")).apply(data),
            Method::Aes128 => open_aes(&self.object_key(id, b"sAlT"), data),
            Method::Aes256 => open_aes(&self.key, data),
        }
    }

    /// The key of object `id` (§7.6.3.1, algorithm 1): the document's with the object's number and
    /// generation, and for AES four letters, digested.
    fn object_key(&self, id: Ref, salt: &[u8]) -> Vec<u8> {
        let [n0, n1, n2, _] = id.num.to_le_bytes();
        let digest = md5(&[&self.key, &[n0, n1, n2], &id.generation.to_le_bytes(), salt]);
        let length = self.key.len().saturating_add(5).min(digest.len());
        head(&digest, length).unwrap_or(&digest).to_vec()
    }
}

/// What making an object's key and a cipher from it costs, in the document's units of work (about a
/// nanosecond): a digest and RC4's 256 swaps, or AES's schedule. Measured ("encrypted forms",
/// crates/pdf-interp/tests/scaling.rs).
pub(crate) const KEY_WORK: usize = 1024;

/// What decrypting a byte costs, in the same units, beside reading and copying it (about 4 ns).
pub(crate) const BYTE_WORK: usize = 4;

/// The crypt filter a stream asks for by itself (§7.4.10): the name its `Crypt` filter gives, and
/// `Identity` for a `Crypt` filter that gives none; `None` without such a filter.
fn crypt_filter(dict: &Dict) -> Option<&[u8]> {
    let is = |f: &Object| f.as_name() == Some(b"Crypt");
    let filter = dict.get(b"Filter")?;
    let at = match filter.as_array() {
        Some(filters) => filters.iter().position(is)?,
        None => is(filter).then_some(0)?,
    };
    let params = dict.get(b"DecodeParms");
    let params = params.and_then(Object::as_array).map_or(params, |all| all.get(at));
    Some(params.and_then(Object::as_dict).and_then(|p| p.name(b"Name")).unwrap_or(b"Identity"))
}

/// Decrypts AES data in place (§7.6.3.1): sixteen bytes to start the chain from, then the blocks,
/// the last filled up with as many bytes as each of them says.
fn open_aes(key: &[u8], data: &mut Vec<u8>) {
    let Some(aes) = Aes::new(key) else { return data.clear() };
    let Some((start, blocks)) = data.split_first_chunk_mut::<BLOCK>() else {
        return data.clear();
    };
    aes.decrypt(start, blocks);
    data.drain(..BLOCK);
    // What is no whole block cannot be read, and what does not end as it should is kept whole.
    data.truncate(data.len().saturating_sub(data.len() % BLOCK));
    if let Some(filled) = data.last().map(|n| usize::from(*n)).filter(|n| (1..=BLOCK).contains(n)) {
        data.truncate(data.len().saturating_sub(filled));
    }
}

impl Scheme {
    /// The document's key, if `password` is its user's or its owner's.
    fn key(&self, password: &[u8]) -> Option<Vec<u8>> {
        if self.revision > 4 {
            return self.key_256(password);
        }
        let as_user = |password: &[u8]| {
            let key = self.user_key(password);
            self.is_user(&key).then_some(key)
        };
        let try_both =
            |password: &[u8]| as_user(password).or_else(|| as_user(&self.user_password(password)?));
        // These revisions have passwords in PDFDocEncoding (§7.6.4.3.2), which is Latin-1 for every
        // letter of it; a keyboard gives UTF-8. Some writers used that as it was, so both are tried.
        try_both(password).or_else(|| try_both(&latin_1(password)?))
    }

    /// Whether `key` is the document's (§7.6.4.4.2 and 3, algorithms 4 to 6): what it makes is `/U`,
    /// all of it in revision 2, and its first 16 bytes after.
    fn is_user(&self, key: &[u8]) -> bool {
        if self.revision == 2 {
            let mut made = PADDING;
            Rc4::new(key).apply(&mut made);
            return head(&self.user, made.len()) == Some(&made);
        }
        let mut made = md5(&[&PADDING, &self.id]);
        turns(key, &mut made, 0..=19);
        head(&self.user, made.len()) == Some(&made)
    }

    /// The key `password` makes as the user's, up to revision 4 (algorithm 2).
    fn user_key(&self, password: &[u8]) -> Vec<u8> {
        let owner = head(&self.owner, 32).unwrap_or(&self.owner);
        let unsaid: &[u8] = if self.revision >= 4 && !self.metadata { &[0xFF; 4] } else { &[] };
        let password = padded(password);
        let digest = md5(&[&password, owner, &self.permissions, &self.id, unsaid]);
        self.hardened(digest)
    }

    /// The user's password, from the owner's (algorithm 7), padded as it was: which leaves it as it is.
    fn user_password(&self, owner: &[u8]) -> Option<Vec<u8>> {
        let key = self.hardened(md5(&[&padded(owner)]));
        let mut password = head(&self.owner, 32)?.to_vec();
        if self.revision == 2 {
            Rc4::new(&key).apply(&mut password);
        } else {
            turns(&key, &mut password, (0..=19).rev());
        }
        Some(password)
    }

    /// The key of a digest: from revision 3, digested fifty times more (algorithms 2 and 3).
    fn hardened(&self, mut digest: [u8; 16]) -> Vec<u8> {
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&[head(&digest, self.length).unwrap_or(&digest)]);
            }
        }
        head(&digest, self.length).unwrap_or(&digest).to_vec()
    }

    /// The document's key in revisions 5 and 6 (algorithm 2.A): it is kept twice, encrypted with a
    /// digest of the user's password and of the owner's, which covers `/U` too.
    fn key_256(&self, password: &[u8]) -> Option<Vec<u8>> {
        let password = head(password, MAX_PASSWORD).unwrap_or(password);
        let user = head(&self.user, ENTRY)?;
        let entries = [(user, &self.user_key, &[][..]), (&self.owner, &self.owner_key, user)];
        entries.iter().find_map(|(entry, kept, with)| {
            let digest = |salt: &[u8]| {
                if self.revision == 5 {
                    sha256(&[password, salt, with])
                } else {
                    hardened_256(password, salt, with)
                }
            };
            if digest(entry.get(DIGEST..SALTS)?) != *head(entry, DIGEST)? {
                return None;
            }
            let mut key = head(kept, 32)?.to_vec();
            Aes::new(&digest(entry.get(SALTS..ENTRY)?))?.decrypt(&[0; BLOCK], &mut key);
            Some(key)
        })
    }
}

/// `password`, UTF-8, in Latin-1; `None` if it would be the same, or cannot be written so.
fn latin_1(password: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(password).ok().filter(|t| !t.is_ascii())?;
    text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
}

/// `password` cut or filled up to 32 bytes.
fn padded(password: &[u8]) -> [u8; 32] {
    let mut out = PADDING;
    let mut bytes = password.iter().chain(&PADDING);
    for (slot, byte) in out.iter_mut().zip(&mut bytes) {
        *slot = *byte;
    }
    out
}

/// RC4 over `data` once for each of `rounds`, with every byte of `key` changed by the round's number.
fn turns(key: &[u8], data: &mut [u8], rounds: impl Iterator<Item = u8>) {
    for round in rounds {
        let key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
        Rc4::new(&key).apply(data);
    }
}

/// The digest revision 6 checks passwords with (algorithm 2.B): at least 64 rounds, each a kilobyte or
/// more of AES and then the SHA-2 its first bytes choose. It ends once the last byte is no more than
/// the round's number less 32, so within 287 rounds, whatever the document says.
fn hardened_256(password: &[u8], salt: &[u8], with: &[u8]) -> [u8; 32] {
    let mut digest = sha256(&[password, salt, with]).to_vec();
    let mut round = 0u32;
    loop {
        let once = [password, &digest, with].concat();
        let mut data = once.repeat(64);
        let keys = digest.as_chunks::<BLOCK>().0;
        if let [key, start, ..] = keys
            && let Some(aes) = Aes::new(key)
        {
            aes.encrypt(start, &mut data);
        }
        // The first 16 bytes as a number, modulo 3; 256 leaves 1, so their sum will do.
        let sum: u32 = data.iter().take(BLOCK).map(|b| u32::from(*b)).sum();
        digest = match sum % 3 {
            0 => sha256(&[&data]).to_vec(),
            1 => sha384(&[&data]).to_vec(),
            _ => sha512(&[&data]).to_vec(),
        };
        round = round.saturating_add(1);
        let last = data.last().copied().map_or(0, u32::from);
        if round >= 64 && last <= round.saturating_sub(32) {
            break;
        }
    }
    let mut out = [0; 32];
    for (slot, byte) in out.iter_mut().zip(digest) {
        *slot = byte;
    }
    out
}
