//! A small PDF writer for tests: objects as text, classic tables, cross-reference streams, object
//! streams, incremental updates. Test code, so the test-only lint allowances apply.
#![cfg(test)]

use std::fmt::Write as _;

use mainsheet_pdf_syntax::{Dict, Object};
use miniz_oxide::deflate::compress_to_vec_zlib;

/// Writes an object as PDF text.
pub(crate) fn write(object: &Object) -> String {
    match object {
        Object::Null | Object::Stream(_) => "null".into(),
        Object::Bool(b) => b.to_string(),
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{r:?}"),
        Object::String(s) => {
            let mut out = String::from("<");
            for b in s {
                write!(out, "{b:02x}").unwrap();
            }
            out.push('>');
            out
        }
        Object::Name(n) => {
            let mut out = String::from("/");
            for &b in n.as_bytes() {
                if b.is_ascii_alphanumeric() {
                    out.push(char::from(b));
                } else {
                    write!(out, "#{b:02x}").unwrap();
                }
            }
            out
        }
        Object::Array(a) => format!("[{}]", a.iter().map(write).collect::<Vec<_>>().join(" ")),
        Object::Dict(d) => write_dict(d),
        Object::Ref(r) => format!("{} {} R", r.num, r.generation),
    }
}

pub(crate) fn write_dict(d: &Dict) -> String {
    let body: Vec<String> =
        d.0.iter()
            .map(|(k, v)| format!("{} {}", write(&Object::Name(k.clone())), write(v)))
            .collect();
    format!("<<{}>>", body.join(" "))
}

/// A file being written: bytes so far, and where each object starts.
pub(crate) struct Pdf {
    pub(crate) bytes: Vec<u8>,
    pub(crate) offsets: Vec<(u32, usize)>,
}

impl Pdf {
    pub(crate) fn new() -> Self {
        Self { bytes: b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec(), offsets: Vec::new() }
    }

    /// `n 0 obj <body> endobj`.
    pub(crate) fn object(&mut self, num: u32, body: &str) -> &mut Self {
        self.offsets.push((num, self.bytes.len()));
        self.bytes.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
        self
    }

    /// `n 0 obj <<dict /Length len>> stream ... endstream endobj`.
    pub(crate) fn stream(&mut self, num: u32, dict: &str, data: &[u8]) -> &mut Self {
        self.offsets.push((num, self.bytes.len()));
        self.bytes.extend_from_slice(
            format!("{num} 0 obj\n<<{dict} /Length {}>>\nstream\n", data.len()).as_bytes(),
        );
        self.bytes.extend_from_slice(data);
        self.bytes.extend_from_slice(b"\nendstream\nendobj\n");
        self
    }

    /// A classic table of every object written since `from`, then the trailer and startxref.
    /// Returns the table's offset.
    pub(crate) fn classic_xref(&mut self, trailer: &str, from: usize) -> usize {
        let at = self.bytes.len();
        let mut entries: Vec<(u32, usize)> = self.offsets[from..].to_vec();
        entries.sort_unstable();
        let mut text = String::from("xref\n0 1\n0000000000 65535 f \n");
        for (num, offset) in &entries {
            write!(text, "{num} 1\n{offset:010} 00000 n \n").unwrap();
        }
        write!(text, "trailer\n{trailer}\nstartxref\n{at}\n%%EOF\n").unwrap();
        self.bytes.extend_from_slice(text.as_bytes());
        at
    }

    /// A cross-reference stream (object `num`) listing every object so far plus `compressed`
    /// entries (object, stream, index); flate with PNG Up predictor, W [1 4 2].
    pub(crate) fn xref_stream(
        &mut self,
        num: u32,
        trailer_keys: &str,
        compressed: &[(u32, u32, u32)],
    ) -> usize {
        self.xref_stream_inner(num, trailer_keys, compressed, &[])
    }

    /// A cross-reference stream that also frees `freed` (type 0 entries).
    pub(crate) fn xref_stream_freeing(
        &mut self,
        num: u32,
        trailer_keys: &str,
        freed: &[u32],
    ) -> usize {
        self.xref_stream_inner(num, trailer_keys, &[], freed)
    }

    fn xref_stream_inner(
        &mut self,
        num: u32,
        trailer_keys: &str,
        compressed: &[(u32, u32, u32)],
        freed: &[u32],
    ) -> usize {
        let at = self.bytes.len();
        let mut rows: Vec<(u32, [u8; 7])> = Vec::new();
        for &(n, offset) in &self.offsets {
            let o = u32::try_from(offset).unwrap().to_be_bytes();
            rows.push((n, [1, o[0], o[1], o[2], o[3], 0, 0]));
        }
        let o = u32::try_from(at).unwrap().to_be_bytes();
        rows.push((num, [1, o[0], o[1], o[2], o[3], 0, 0]));
        for &(n, stream, index) in compressed {
            let s = stream.to_be_bytes();
            let i = u16::try_from(index).unwrap().to_be_bytes();
            rows.push((n, [2, s[0], s[1], s[2], s[3], i[0], i[1]]));
        }
        for &n in freed {
            rows.push((n, [0, 0, 0, 0, 0, 0, 0]));
        }
        rows.sort_unstable_by_key(|r| r.0);
        let mut index = String::new();
        let mut raw = Vec::new();
        let mut previous = [0u8; 7];
        for (n, row) in &rows {
            write!(index, "{n} 1 ").unwrap();
            raw.push(2); // PNG Up
            for (b, p) in row.iter().zip(previous.iter()) {
                raw.push(b.wrapping_sub(*p));
            }
            previous = *row;
        }
        let packed = compress_to_vec_zlib(&raw, 6);
        let size = rows.iter().map(|r| r.0).max().unwrap() + 1;
        self.offsets.push((num, at));
        self.bytes.extend_from_slice(
            format!(
                "{num} 0 obj\n<</Type /XRef /Size {size} /W [1 4 2] /Index [{index}] /Filter /FlateDecode /DecodeParms <</Predictor 12 /Columns 7>> {trailer_keys} /Length {}>>\nstream\n",
                packed.len()
            )
            .as_bytes(),
        );
        self.bytes.extend_from_slice(&packed);
        self.bytes
            .extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
        at
    }

    /// An object stream (object `num`) holding `objects` (number, text), flate-compressed.
    pub(crate) fn object_stream(&mut self, num: u32, objects: &[(u32, &str)]) -> &mut Self {
        let mut header = String::new();
        let mut body = String::new();
        for (n, text) in objects {
            write!(header, "{n} {} ", body.len()).unwrap();
            body.push_str(text);
            body.push(' ');
        }
        let first = header.len();
        let packed = compress_to_vec_zlib(format!("{header}{body}").as_bytes(), 6);
        self.stream(
            num,
            &format!("/Type /ObjStm /N {} /First {first} /Filter /FlateDecode", objects.len()),
            &packed,
        )
    }
}

/// A minimal document: catalog 1, pages 2, one page 3 with the given extra keys.
pub(crate) fn simple(page_keys: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>")
        .object(3, &format!("<</Type /Page /Parent 2 0 R {page_keys}>>"));
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    pdf.bytes
}

/// LZW with `EarlyChange 0`: code widths grow when the decoder's next code reaches a power of two.
pub(crate) fn lzw_late(data: &[u8]) -> Vec<u8> {
    use std::collections::BTreeMap;
    let mut table: BTreeMap<Vec<u8>, u16> = (0..=255u8).map(|b| (vec![b], u16::from(b))).collect();
    let (mut next, mut width) = (258u16, 9u32);
    let (mut bits, mut nbits, mut out) = (0u64, 0u32, Vec::new());
    let mut emit = |code: u16, width: u32, out: &mut Vec<u8>| {
        bits = (bits << width) | u64::from(code);
        nbits += width;
        while nbits >= 8 {
            nbits -= 8;
            out.push(u8::try_from((bits >> nbits) & 0xff).unwrap());
        }
    };
    emit(256, width, &mut out);
    let mut current: Vec<u8> = Vec::new();
    for &b in data {
        let mut candidate = current.clone();
        candidate.push(b);
        if table.contains_key(&candidate) {
            current = candidate;
            continue;
        }
        emit(table[&current], width, &mut out);
        table.insert(candidate, next);
        next += 1;
        if u32::from(next - 1) >= (1 << width) && width < 12 {
            width += 1;
        }
        current = vec![b];
    }
    emit(table[&current], width, &mut out);
    if u32::from(next) >= (1 << width) && width < 12 {
        width += 1;
    }
    emit(257, width, &mut out);
    emit(0, 7, &mut out);
    out
}

/// The entries of an encryption dictionary (revision 2, RC4 of 40 bits) that opens without a password:
/// `/U` is the standard's padding under the key made of that padding, `/O`, `/P` and no `/ID`.
pub(crate) fn opens_without_a_password() -> String {
    use mainsheet_crypt::{Rc4, md5};
    let padding = *b"\x28\xBF\x4E\x5E\x4E\x75\x8A\x41\x64\x00\x4E\x56\xFF\xFA\x01\x08\x2E\x2E\x00\xB6\xD0\x68\x3E\x80\x2F\x0C\xA9\xFE\x64\x53\x69\x7A";
    let mut user = padding;
    Rc4::new(&md5(&[&padding, &[0; 32], &[0; 4]])[..5]).apply(&mut user);
    let mut hex = String::new();
    for b in user {
        write!(hex, "{b:02x}").unwrap();
    }
    format!("/Filter /Standard /V 1 /R 2 /P 0 /O <{}> /U <{hex}>", "00".repeat(32))
}
