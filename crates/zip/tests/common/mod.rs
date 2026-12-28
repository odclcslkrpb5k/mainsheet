//! Writes zip files, right ones and ones that break a rule.

use miniz_oxide::deflate::compress_to_vec;

/// One entry, and what its two headers say.
#[derive(Clone)]
pub(crate) struct File {
    pub(crate) name: Vec<u8>,
    pub(crate) packed: Vec<u8>,
    pub(crate) method: u16,
    pub(crate) flags: u16,
    pub(crate) crc: u32,
    pub(crate) size: u32,
    /// Extra fields of the header beside the data, and of the directory's.
    pub(crate) extra: [Vec<u8>; 2],
    /// What follows the data.
    pub(crate) after: Vec<u8>,
    /// Bytes before the entry.
    pub(crate) before: Vec<u8>,
    /// The header beside the data, after it was made: place and byte.
    pub(crate) first: Vec<(usize, u8)>,
    /// The directory's entry, likewise.
    pub(crate) second: Vec<(usize, u8)>,
    pub(crate) comment: Vec<u8>,
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |c, &b| {
        (0..8)
            .fold(c ^ u32::from(b), |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 })
    })
}

pub(crate) fn file(name: &str, data: &[u8]) -> File {
    File {
        name: name.into(),
        packed: compress_to_vec(data, 6),
        method: 8,
        flags: 0,
        crc: crc32(data),
        size: data.len().try_into().unwrap(),
        extra: [vec![], vec![]],
        after: vec![],
        before: vec![],
        first: vec![],
        second: vec![],
        comment: vec![],
    }
}

pub(crate) fn stored(name: &str, data: &[u8]) -> File {
    File { packed: data.to_vec(), method: 0, ..file(name, data) }
}

fn len(bytes: &[u8]) -> [u8; 4] {
    u32::try_from(bytes.len()).unwrap().to_le_bytes()
}

/// The fields both headers have, from the version needed to the size, then the name's and the extra's length.
fn shared(f: &File, extra: &[u8]) -> Vec<u8> {
    let mut out = vec![20, 0];
    out.extend(f.flags.to_le_bytes());
    out.extend(f.method.to_le_bytes());
    out.extend([0; 4]);
    out.extend(f.crc.to_le_bytes());
    out.extend(len(&f.packed));
    out.extend(f.size.to_le_bytes());
    out.extend(&len(&f.name)[..2]);
    out.extend(&len(extra)[..2]);
    out
}

/// What a file is made of: the entries, the directory, how many entries it has.
pub(crate) fn parts(files: &[File]) -> (Vec<u8>, Vec<u8>, u16) {
    let (mut out, mut directory) = (vec![], vec![]);
    for f in files {
        out.extend(&f.before);
        let at = len(&out);
        let mut first = b"PK\x03\x04".to_vec();
        first.extend(shared(f, &f.extra[0]));
        f.first.iter().for_each(|&(i, b)| first[i] = b);
        out.extend(first);
        out.extend(&f.name);
        out.extend(&f.extra[0]);
        out.extend(&f.packed);
        out.extend(&f.after);
        let mut second = b"PK\x01\x02\x14\x00".to_vec();
        second.extend(shared(f, &f.extra[1]));
        second.extend(&len(&f.comment)[..2]);
        second.extend([0; 8]);
        second.extend(at);
        f.second.iter().for_each(|&(i, b)| second[i] = b);
        directory.extend(second);
        directory.extend(&f.name);
        directory.extend(&f.extra[1]);
        directory.extend(&f.comment);
    }
    (out, directory, files.len().try_into().unwrap())
}

/// The end record.
pub(crate) fn end(count: u16, size: u32, start: u32) -> Vec<u8> {
    let mut out = b"PK\x05\x06\0\0\0\0".to_vec();
    out.extend([count.to_le_bytes(), count.to_le_bytes()].concat());
    out.extend([size.to_le_bytes(), start.to_le_bytes()].concat());
    out.extend([0, 0]);
    out
}

pub(crate) fn zip(files: &[File]) -> Vec<u8> {
    let (mut out, directory, count) = parts(files);
    let ending = end(count, directory.len().try_into().unwrap(), out.len().try_into().unwrap());
    out.extend(directory);
    out.extend(ending);
    out
}

/// The 64-bit end record and the one that points to it, for a directory at `start` that ends at `at`.
pub(crate) fn end64(count: u64, start: u64, at: u64) -> Vec<u8> {
    let mut out = b"PK\x06\x06".to_vec();
    out.extend(44u64.to_le_bytes());
    out.extend([45, 0, 45, 0]);
    out.extend([0; 8]);
    out.extend([count, count, at - start, start].iter().flat_map(|v| v.to_le_bytes()));
    out.extend(b"PK\x06\x07\0\0\0\0");
    out.extend(at.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out
}
