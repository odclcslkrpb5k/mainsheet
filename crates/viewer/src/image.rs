//! Image files from rendered pixels: PNG (RGB, 8 bits) and binary PPM. Only the trusted viewer
//! writes these, from pixels it read out of the framebuffer; the helper never touches a file.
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

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = u32::MAX;
    for part in parts {
        for &byte in *part {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ CRC_POLYNOMIAL } else { crc >> 1 };
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = a.wrapping_add(u32::from(byte)) % ADLER_MODULUS;
        b = b.wrapping_add(a) % ADLER_MODULUS;
    }
    b.wrapping_shl(16) | a
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) -> Option<()> {
    out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[&kind, data]).to_be_bytes());
    Some(())
}

/// `rgb` (`width × height` pixels, 3 bytes each, rows top to bottom) as a PNG file; `None` if
/// the sizes do not agree or do not fit the format.
#[must_use]
pub(crate) fn png(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
    let row = usize::try_from(width).ok()?.checked_mul(3)?;
    if rgb.len() != row.checked_mul(usize::try_from(height).ok()?)? || width == 0 || height == 0 {
        return None;
    }
    // Each row starts with filter type 0 (none).
    let mut raw = Vec::with_capacity(rgb.len().checked_add(usize::try_from(height).ok()?)?);
    for line in rgb.chunks(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut zlib = ZLIB_HEADER.to_vec();
    let mut blocks = raw.chunks(STORED_BLOCK).peekable();
    while let Some(block) = blocks.next() {
        let len = u16::try_from(block.len()).ok()?;
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // 8 bits per sample, colour type 2 (RGB), deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = PNG_SIGNATURE.to_vec();
    chunk(&mut out, *b"IHDR", &header)?;
    chunk(&mut out, *b"IDAT", &zlib)?;
    chunk(&mut out, *b"IEND", &[])?;
    Some(out)
}

/// `rgb` as a binary PPM (P6); `None` if the sizes do not agree.
#[must_use]
pub(crate) fn ppm(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
    let expected =
        usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?.checked_mul(3)?;
    if rgb.len() != expected {
        return None;
    }
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.extend_from_slice(rgb);
    Some(out)
}

/// Framebuffer pixels (BGRX, `width × 4` bytes a row) as RGB.
#[must_use]
pub(crate) fn bgrx_to_rgb(bgrx: &[u8]) -> Vec<u8> {
    bgrx.as_chunks::<4>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b]).collect()
}
