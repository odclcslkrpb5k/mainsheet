//! Text strings (ISO 32000-2 §7.9.2.2): UTF-16 or UTF-8 behind its mark, else `PDFDocEncoding`.

/// `PDFDocEncoding` (annex D.3) where it is not Latin-1: 0x18 to 0x1f, then 0x80 to 0xa0.
const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
const HIGH: [char; 33] = [
    '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™',
    'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{fffd}', '€',
];

/// What `string` says. What cannot be read is U+FFFD.
pub(crate) fn text(string: &[u8]) -> String {
    match string {
        [0xfe, 0xff, rest @ ..] => utf_16(rest, u16::from_be_bytes),
        // Not allowed, but written, and read by others.
        [0xff, 0xfe, rest @ ..] => utf_16(rest, u16::from_le_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        plain => plain.iter().map(|&byte| plain_char(byte)).collect(),
    }
}

/// What `string` says on one line: its white space made single spaces, and no more than `most` characters.
pub(crate) fn line(string: &[u8], most: usize) -> String {
    let said = text(string);
    let words = said.split_whitespace().flat_map(|word| [" ", word]).skip(1);
    words.flat_map(str::chars).take(most).collect()
}

fn utf_16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair));
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

fn plain_char(byte: u8) -> char {
    let of = |table: &[char], first: u8| {
        byte.checked_sub(first).and_then(|i| table.get(usize::from(i))).copied()
    };
    of(&LOW, 0x18).or_else(|| of(&HIGH, 0x80)).unwrap_or(char::from(byte))
}
