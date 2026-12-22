//! The test suite's files (tests/data/PROVENANCE), and how PDF embeds them.
#![cfg(test)]

use std::path::PathBuf;

use mainsheet_jbig2::{Error, Image, Limits, decode_metered};

/// The size of the suite's picture.
pub(crate) const SIDES: (u32, u32) = (399, 400);
/// Limits far above what any file of the suite needs.
pub(crate) const LIMITS: Limits =
    Limits { max_pixels: 1 << 26, max_bytes: 1 << 27, max_work: 1 << 32 };

/// Every file of the suite, by name: its segments as PDF embeds them.
pub(crate) fn suite() -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<String> = std::fs::read_dir(data())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "jbig2"))
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    names.into_iter().map(|name| (name.clone(), embedded(&read(&name)))).collect()
}

fn data() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

#[expect(clippy::disallowed_methods, reason = "a test reads its committed data")]
pub(crate) fn read(name: &str) -> Vec<u8> {
    std::fs::read(data().join(name)).unwrap()
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

/// A segment header's length, and the length of its data (T.88 §7.2).
pub(crate) fn header(data: &[u8], at: usize) -> (usize, usize) {
    let number = be32(data, at);
    let flags = data[at + 4];
    let (count, mut end) = match data[at + 5] >> 5 {
        7 => {
            let count = usize::try_from(be32(data, at + 5) & 0x1FFF_FFFF).unwrap();
            (count, at + 9 + count / 8 + 1)
        }
        short => (usize::from(short), at + 6),
    };
    let size = if number <= 256 {
        1
    } else if number <= 65_536 {
        2
    } else {
        4
    };
    end += count * size + if flags & 0x40 == 0 { 1 } else { 4 };
    (end + 4 - at, usize::try_from(be32(data, end)).unwrap())
}

/// A file's segments as PDF embeds them: without the file's header, each header before its data
/// (a random-access file has all the headers first).
pub(crate) fn embedded(file: &[u8]) -> Vec<u8> {
    assert_eq!(&file[..8], b"\x97JB2\r\n\x1a\n");
    let flags = file[8];
    let mut at = if flags & 2 == 0 { 13 } else { 9 };
    if flags & 1 == 1 {
        return file[at..].to_vec();
    }
    let mut headers = Vec::new();
    loop {
        let (length, data) = header(file, at);
        headers.push((at, length, data));
        at += length;
        // The end of the file.
        if file[headers.last().unwrap().0 + 4] & 0x3F == 51 {
            break;
        }
    }
    let mut out = Vec::new();
    for (start, length, data) in headers {
        out.extend_from_slice(&file[start..start + length]);
        out.extend_from_slice(&file[at..at + data]);
        at += data;
    }
    out
}

pub(crate) fn decode(data: &[u8]) -> Result<Image, Error> {
    decode_metered(&[], data, SIDES.0, SIDES.1, LIMITS, &mut 0)
}

/// The picture itself, from the suite's own BMP: rows bottom up, padded to four bytes, its first
/// colour white or black as the palette says.
pub(crate) fn picture() -> Vec<u8> {
    let bmp = read("bitmap.bmp");
    let le32 = |at: usize| {
        usize::try_from(u32::from_le_bytes(bmp[at..at + 4].try_into().unwrap())).unwrap()
    };
    let (pixels, palette) = (le32(10), 14 + le32(14));
    let one_is_black = bmp[palette + 4..palette + 7] == [0, 0, 0];
    let (width, height) = (399usize, 400usize);
    let (stride, padded) = (width.div_ceil(8), width.div_ceil(32) * 4);
    let mut out = Vec::new();
    for y in (0..height).rev() {
        let row = &bmp[pixels + y * padded..][..stride];
        out.extend(row.iter().map(|&b| if one_is_black { b } else { !b }));
        // The last bit of a row's last byte is past its 399 pixels.
        *out.last_mut().unwrap() &= 0xFE;
    }
    out
}
