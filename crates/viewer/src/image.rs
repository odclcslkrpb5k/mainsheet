//! Image files from rendered pixels: PNG (RGB, 8 bits) and binary PPM, written straight from
//! the framebuffer's BGRX bytes into the file's bytes, with no copy in between: an 8192² page
//! costs its pixels and its file, not five buffers. Only the trusted viewer writes these, from
//! pixels it read out of the framebuffer; the helper never touches a file.
//!
//! The PNG's image data is zlib with stored (uncompressed) deflate blocks: every decoder reads
//! it, and the encoder is small enough to have no way to go wrong. Compression is a size
//! question for later, not a correctness one.

/// Largest stored deflate block: its length field is 16 bits.
const STORED_BLOCK: usize = 65_535;

/// The PNG signature (ISO 15948 §5.2).
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// zlib header for deflate with a 32 KiB window and no dictionary: 0x78 0x01 (RFC 1950; the
/// pair is a multiple of 31, as the format requires).
const ZLIB_HEADER: [u8; 2] = [0x78, 0x01];

/// The CRC-32 polynomial of ISO 3309, reflected, as PNG chunks use it.
const CRC_POLYNOMIAL: u32 = 0xedb8_8320;

/// Adler-32's modulus: the largest prime below 2^16 (RFC 1950).
const ADLER_MODULUS: u32 = 65_521;

/// Bytes per framebuffer pixel (BGRX) and per output pixel (RGB).
const BGRX: usize = 4;
const RGB: usize = 3;

/// The CRC of every byte value, one table lookup per byte instead of eight shifts.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    reason = "evaluated at compile time, where `From` is unavailable: n < 256 indexes a 256-entry table"
)]
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0usize;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 { (c >> 1) ^ CRC_POLYNOMIAL } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// A running CRC-32 (its state, not yet inverted).
#[derive(Clone, Copy)]
struct Crc(u32);

impl Crc {
    fn new() -> Self {
        Self(u32::MAX)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let [low, ..] = (self.0 ^ u32::from(byte)).to_le_bytes();
            self.0 = (self.0 >> 8) ^ CRC_TABLE.get(usize::from(low)).copied().unwrap_or(0);
        }
    }

    fn value(self) -> u32 {
        !self.0
    }
}

/// A running Adler-32.
#[derive(Clone, Copy)]
struct Adler {
    a: u32,
    b: u32,
}

impl Adler {
    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.a = self.a.wrapping_add(u32::from(byte)) % ADLER_MODULUS;
            self.b = self.b.wrapping_add(self.a) % ADLER_MODULUS;
        }
    }

    fn value(self) -> u32 {
        self.b.wrapping_shl(16) | self.a
    }
}

/// The zlib stream of stored blocks, written into the IDAT chunk as the filtered rows come.
struct Stored<'a> {
    out: &'a mut Vec<u8>,
    crc: Crc,
    adler: Adler,
    /// Raw bytes still to come in all, and in the current block.
    left: usize,
    in_block: usize,
}

impl Stored<'_> {
    fn emit(&mut self, bytes: &[u8]) {
        self.crc.update(bytes);
        self.out.extend_from_slice(bytes);
    }

    /// One run of raw (filtered) bytes, split across block boundaries.
    fn raw(&mut self, mut bytes: &[u8]) -> Option<()> {
        while !bytes.is_empty() {
            if self.in_block == 0 {
                let block = self.left.min(STORED_BLOCK);
                let len = u16::try_from(block).ok()?;
                let last = u8::from(block == self.left);
                self.emit(&[last]);
                self.emit(&len.to_le_bytes());
                self.emit(&(!len).to_le_bytes());
                self.in_block = block;
            }
            let (now, rest) = bytes.split_at_checked(self.in_block.min(bytes.len()))?;
            self.adler.update(now);
            self.emit(now);
            self.in_block = self.in_block.checked_sub(now.len())?;
            self.left = self.left.checked_sub(now.len())?;
            bytes = rest;
        }
        Some(())
    }
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) -> Option<()> {
    out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(&kind);
    crc.update(data);
    out.extend_from_slice(&crc.value().to_be_bytes());
    Some(())
}

/// The row count and RGB row length of a `width × height` image whose BGRX pixels are `bgrx`;
/// `None` if they do not agree, or the image is empty.
fn checked(width: u32, height: u32, bgrx: &[u8]) -> Option<(usize, usize)> {
    let (w, h) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let pixels = w.checked_mul(h).filter(|&n| n > 0)?;
    (bgrx.len() == pixels.checked_mul(BGRX)?).then_some((h, w.checked_mul(RGB)?))
}

/// BGRX pixels (rows of `width × 4` bytes) as a PNG file.
#[must_use]
pub(crate) fn png(width: u32, height: u32, bgrx: &[u8]) -> Option<Vec<u8>> {
    let (rows, row) = checked(width, height, bgrx)?;
    // Each row is a filter byte (0, none) and its RGB pixels.
    let raw_len = row.checked_add(1)?.checked_mul(rows)?;
    let blocks = raw_len.div_ceil(STORED_BLOCK);
    // zlib header (2), the raw bytes, 5 bytes of header per stored block, the Adler-32 (4).
    let zlib_len = raw_len.checked_add(blocks.checked_mul(5)?)?.checked_add(6)?;
    let mut out = Vec::new();
    out.try_reserve(zlib_len.checked_add(64)?).ok()?;
    out.extend_from_slice(&PNG_SIGNATURE);
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // 8 bits per sample, colour type 2 (RGB), deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, *b"IHDR", &header)?;
    out.extend_from_slice(&u32::try_from(zlib_len).ok()?.to_be_bytes());
    let mut stored = Stored {
        out: &mut out,
        crc: Crc::new(),
        adler: Adler { a: 1, b: 0 },
        left: raw_len,
        in_block: 0,
    };
    stored.emit(b"IDAT");
    stored.emit(&ZLIB_HEADER);
    let source_row = row.checked_div(RGB)?.checked_mul(BGRX)?;
    let mut line = Vec::with_capacity(row.checked_add(1)?);
    for source in bgrx.chunks(source_row) {
        line.clear();
        line.push(0);
        line.extend(source.as_chunks::<BGRX>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b]));
        stored.raw(&line)?;
    }
    let adler = stored.adler.value();
    stored.emit(&adler.to_be_bytes());
    let crc = stored.crc.value();
    out.extend_from_slice(&crc.to_be_bytes());
    chunk(&mut out, *b"IEND", &[])?;
    Some(out)
}

/// BGRX pixels as a binary PPM (P6).
#[must_use]
pub(crate) fn ppm(width: u32, height: u32, bgrx: &[u8]) -> Option<Vec<u8>> {
    let (rows, row) = checked(width, height, bgrx)?;
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.try_reserve(rows.checked_mul(row)?).ok()?;
    out.extend(bgrx.as_chunks::<BGRX>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b]));
    Some(out)
}
