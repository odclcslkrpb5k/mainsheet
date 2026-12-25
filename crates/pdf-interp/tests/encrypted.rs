//! Encrypted documents: every revision of the standard security handler, written by another program
//! (corpus/encrypted/PROVENANCE) or here, draws the page that was encrypted; the wrong password
//! draws nothing and says why.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_crypt::{Aes, Rc4, md5, sha256};
use mainsheet_pdf_interp::{Options, render_page};
use mainsheet_pdf_syntax::{Document, Error, Limits, Object};

static COLOURS: &[u8] = include_bytes!("../../../corpus/raster/colour-special.pdf");
static ANNOTATIONS: &[u8] = include_bytes!("../../../corpus/raster/annotations.pdf");

macro_rules! encrypted {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../../corpus/encrypted/", $name, ".pdf")),
            include_bytes!(concat!("../../../corpus/encrypted/", $name, "-locked.pdf")),
        )
    };
}

/// Each of `MuPDF`'s methods: its name, a file that opens without a password, and one that does not.
static METHODS: [(&str, &[u8], &[u8]); 4] =
    [encrypted!("rc4-40"), encrypted!("rc4-128"), encrypted!("aes-128"), encrypted!("aes-256")];

/// The first page of `bytes`, opened with `password`, as the digest of its pixels.
#[expect(
    clippy::panic_in_result_fn,
    clippy::unwrap_in_result,
    reason = "the error is what is tested"
)]
#[expect(clippy::indexing_slicing, reason = "a page that is missing is a test failure")]
fn drawn(bytes: &[u8], password: &[u8]) -> Result<String, Error> {
    let doc = Document::open_with(bytes, Limits::default(), password)?;
    let page = render_page(&doc, &doc.pages()?[0], &Options::default()).unwrap();
    assert!(page.features.is_empty(), "{}", page.features);
    Ok(hex(&sha256(&[&page.pixmap.to_ppm()])))
}

#[test]
fn a_page_encrypted_without_a_password_is_the_page() {
    let plain = drawn(COLOURS, b"").unwrap();
    for (name, open, _) in METHODS {
        assert_eq!(drawn(open, b""), Ok(plain.clone()), "{name}");
        // The owner's password opens it too; any other does not.
        assert_eq!(drawn(open, b"keeper"), Ok(plain.clone()), "{name}, by its owner");
        assert_eq!(drawn(open, b"other"), Err(Error::Locked), "{name}");
    }
    for bytes in [
        &include_bytes!("../../../corpus/encrypted/rc4-128-object-streams.pdf")[..],
        include_bytes!("../../../corpus/encrypted/aes-256-object-streams.pdf"),
    ] {
        assert_eq!(drawn(bytes, b""), Ok(plain.clone()), "in object streams");
    }
}

#[test]
fn a_locked_page_opens_with_either_password_alone() {
    let plain = drawn(ANNOTATIONS, b"").unwrap();
    for (name, _, locked) in METHODS {
        assert_eq!(drawn(locked, b"reader"), Ok(plain.clone()), "{name}");
        assert_eq!(drawn(locked, b"keeper"), Ok(plain.clone()), "{name}, by its owner");
        for wrong in [&b""[..], b"Reader", b"reader ", b"keepe"] {
            assert_eq!(drawn(locked, wrong), Err(Error::Locked), "{name}");
        }
    }
}

#[test]
fn a_damaged_table_is_rebuilt_behind_the_encryption() {
    // Without the pointer to its table the file is scanned, and what lies in its encrypted object
    // streams found again.
    let plain = drawn(COLOURS, b"").unwrap();
    for bytes in [
        &include_bytes!("../../../corpus/encrypted/rc4-128-object-streams.pdf")[..],
        include_bytes!("../../../corpus/encrypted/aes-256-object-streams.pdf"),
        include_bytes!("../../../corpus/encrypted/rc4-128.pdf"),
        include_bytes!("../../../corpus/encrypted/aes-256.pdf"),
    ] {
        let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
        let mut bytes = bytes.to_vec();
        bytes.truncate(at);
        bytes.extend_from_slice(b"startxref\n1\n%%EOF");
        assert_eq!(drawn(&bytes, b""), Ok(plain.clone()));
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        // Writing to a String cannot fail.
        let _ignored = write!(out, "{b:02x}");
        out
    })
}

/// `data` as AES in a PDF: a start, the blocks, the last filled up.
fn aes(key: &[u8], data: &[u8]) -> Vec<u8> {
    let start = *b"sixteen letters.";
    let filled = 16 - data.len() % 16;
    let mut blocks = data.to_vec();
    blocks.extend(std::iter::repeat_n(u8::try_from(filled).unwrap(), filled));
    Aes::new(key).unwrap().encrypt(&start, &mut blocks);
    [&start[..], &blocks].concat()
}

/// A page whose content, `content` as it is, is a stream with `entries`; `encrypt` is the
/// encryption dictionary's, as object 5.
fn written(encrypt: &str, entries: &str, content: &[u8]) -> Vec<u8> {
    let bytes = support::document_from(
        "/MediaBox [0 0 60 60] /Contents 4 0 R",
        &[support::stream(entries, content), format!("<< {encrypt} >>").into_bytes()],
    );
    // The trailer comes last, after everything whose place matters.
    let at = bytes.windows(9).rposition(|w| w == b"trailer\n<").unwrap() + 10;
    let (before, after) = bytes.split_at(at);
    [before, b" /Encrypt 5 0 R ", after].concat()
}

/// Content that makes the whole of a 60-point page red.
const FILL: &[u8] = b"1 0 0 rg 0 0 60 60 re f";

/// Revision 5's encryption dictionary for `key`, with the user's password `password` and `filters`
/// (`/CF`, `/StmF` and `/StrF`).
fn revision_5(key: &[u8; 32], password: &[u8], filters: &str) -> String {
    let (check, salt) = (b"checking", b"thekeyis");
    let user = [&sha256(&[password, check])[..], check, salt].concat();
    let mut kept = *key;
    Aes::new(&sha256(&[password, salt])).unwrap().encrypt(&[0; 16], &mut kept);
    format!(
        "/Filter /Standard /V 5 /R 5 /P -4 /U <{}> /UE <{}> /O <{}> /OE <{}> {filters}",
        hex(&user),
        hex(&kept),
        "00".repeat(48),
        "00".repeat(32),
    )
}

/// Revision 5's crypt filter, for every string and stream.
const AES_256: &str = "/CF << /Std << /CFM /AESV3 >> >> /StmF /Std /StrF /Std";

#[test]
fn revision_5_which_adobe_wrote_for_a_while_is_read() {
    let key = *b"thirty-two bytes are 256 bits...";
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    let locked = written(&revision_5(&key, b"word", AES_256), "", &aes(&key, FILL));
    assert_eq!(drawn(&locked, b""), Err(Error::Locked));
    assert_eq!(drawn(&locked, b"word"), Ok(red));
}

trait ReplaceEncrypt {
    fn replace_encrypt(self) -> Vec<u8>;
}

impl ReplaceEncrypt for Vec<u8> {
    /// The file with no `/Encrypt` in its trailer, everything else in its place.
    fn replace_encrypt(self) -> Vec<u8> {
        String::from_utf8(self).unwrap().replace("/Encrypt 5 0 R", "/Plainly 5 0 R").into_bytes()
    }
}

#[test]
fn a_stream_may_say_how_it_is_encrypted_itself() {
    let key = *b"thirty-two bytes are 256 bits...";
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    let with = revision_5(&key, b"", AES_256);
    for (entries, content) in [
        ("", aes(&key, FILL)),
        ("/Filter /Crypt /DecodeParms << /Name /Std >>", aes(&key, FILL)),
        ("/Filter [/Crypt] /DecodeParms [<< /Name /Identity >>]", FILL.to_vec()),
        ("/Filter [/Crypt]", FILL.to_vec()),
        ("/Type /Metadata", aes(&key, FILL)),
    ] {
        assert_eq!(drawn(&written(&with, entries, &content), b""), Ok(red.clone()), "{entries}");
    }
    // Metadata may be left as it is, for whoever has no password.
    let with = format!("{with} /EncryptMetadata false");
    assert_eq!(drawn(&written(&with, "/Type /Metadata", FILL), b""), Ok(red));
}

#[test]
fn what_only_its_attachments_hide_opens_without_the_password() {
    let key = *b"thirty-two bytes are 256 bits...";
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    let with = "/CF << /Std << /CFM /AESV3 >> >> /EFF /Std";
    let bytes = written(&revision_5(&key, b"word", with), "", FILL);
    assert_eq!(drawn(&bytes, b""), Ok(red));
}

#[test]
fn encryption_nobody_told_us_of_is_refused_by_name() {
    for encrypt in [
        "/Filter /Adobe.PubSec /V 4",
        "/Filter /Standard /V 3 /R 3",
        "/Filter /Standard /V 9 /R 6",
        "/Filter /Standard /V 5 /R 3",
        "/Filter /Standard /V 2 /R 7",
        "/Filter /Standard /V 4 /R 4 /CF << /A << /CFM /Own >> >> /StmF /A",
        "",
    ] {
        let found = drawn(&written(encrypt, "", FILL), b"");
        assert_eq!(found, Err(Error::UnknownEncryption), "{encrypt}");
    }
    // Known, and with nothing in it: no password can be right.
    for encrypt in [
        "/V 1 /R 2",
        "/V 2 /R 3 /Length 128",
        "/V 4 /R 4 /CF 9 /StmF /Identity /StrF /B /CF << /B << /CFM /V2 >> >>",
        "/V 5 /R 6 /CF << /B << /CFM /AESV3 >> >> /StmF /B",
    ] {
        let found = drawn(&written(&format!("/Filter /Standard {encrypt}"), "", FILL), b"");
        assert_eq!(found, Err(Error::Locked), "{encrypt}");
    }
}

/// What fills up a short password (algorithm 2, step a).
const PADDING: [u8; 32] = *b"\x28\xBF\x4E\x5E\x4E\x75\x8A\x41\x64\x00\x4E\x56\xFF\xFA\x01\x08\x2E\x2E\x00\xB6\xD0\x68\x3E\x80\x2F\x0C\xA9\xFE\x64\x53\x69\x7A";

/// A key of `length` bytes for the empty password, and its encryption dictionary, worked out as
/// algorithms 2 and 5 say, with `also` digested last and `entries` (`/V`, `/R` and what goes with them).
fn older(length: usize, also: &[u8], entries: &str) -> (Vec<u8>, String) {
    let owner = [7u8; 32];
    let first = md5(&[&PADDING, &owner, &(-4i32).to_le_bytes(), also]);
    let cut = |digest: &[u8; 16]| digest.iter().copied().take(length).collect::<Vec<u8>>();
    let key = cut(&(0..50).fold(first, |digest, _| md5(&[&cut(&digest)])));
    let mut user = md5(&[&PADDING]);
    for round in 0..=19u8 {
        let key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
        Rc4::new(&key).apply(&mut user);
    }
    let zeros = "00".repeat(16);
    let encrypt = format!(
        "/Filter /Standard /P -4 /O <{}> /U <{}{zeros}> {entries}",
        hex(&owner),
        hex(&user)
    );
    (key, encrypt)
}

/// `data` in RC4, as object 4's under `key`.
fn object_4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    let size = (key.len() + 5).min(16);
    let own: Vec<u8> = md5(&[key, &[4, 0, 0, 0, 0]]).into_iter().take(size).collect();
    Rc4::new(&own).apply(&mut data);
    data
}

#[test]
fn a_key_is_as_long_as_the_document_says() {
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    for length in [5, 8, 11, 16] {
        let (key, encrypt) = older(length, b"", &format!("/V 2 /R 3 /Length {}", length * 8));
        let bytes = written(&encrypt, "", &object_4(&key, FILL));
        assert_eq!(drawn(&bytes, b""), Ok(red.clone()), "{length} bytes");
    }
    // Said nothing: the least there is.
    let (key, encrypt) = older(5, b"", "/V 2 /R 3");
    assert_eq!(drawn(&written(&encrypt, "", &object_4(&key, FILL)), b""), Ok(red));
}

#[test]
fn metadata_left_plain_is_part_of_revision_4s_key() {
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    let entries = "/V 4 /R 4 /CF << /Std << /CFM /V2 >> >> /StmF /Std /StrF /Std";
    let (key, encrypt) = older(16, b"", entries);
    assert_eq!(drawn(&written(&encrypt, "", &object_4(&key, FILL)), b""), Ok(red.clone()));
    let (key, encrypt) = older(16, &[0xFF; 4], &format!("{entries} /EncryptMetadata false"));
    assert_eq!(drawn(&written(&encrypt, "", &object_4(&key, FILL)), b""), Ok(red.clone()));
    assert_eq!(drawn(&written(&encrypt, "/Type /Metadata", FILL), b""), Ok(red.clone()));
    // Revision 3 has no such rule: its key is the same whatever the entry says.
    let (key, encrypt) = older(16, b"", "/V 2 /R 3 /Length 128 /EncryptMetadata false");
    assert_eq!(drawn(&written(&encrypt, "", &object_4(&key, FILL)), b""), Ok(red.clone()));
    // And the table of objects is never encrypted, where a stream is one.
    assert_eq!(drawn(&written(&encrypt, "/Type /XRef", FILL), b""), Ok(red));
}

#[test]
fn strings_are_decrypted_and_the_encryption_dictionarys_are_not() {
    let (key, encrypt) = older(16, b"", "/V 2 /R 3 /Length 128");
    let title = object_4(&key, b"a title");
    let bytes = written(&encrypt, &format!("/Title [<{}> ()]", hex(&title)), b"");
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    let object = |num| doc.get(mainsheet_pdf_syntax::Ref { num, generation: 0 }).unwrap();
    let stream = object(4);
    let titles = stream.as_dict().unwrap().get(b"Title").and_then(Object::as_array).unwrap();
    assert_eq!(titles[0].as_string(), Some(&b"a title"[..]));
    assert_eq!(titles[1].as_string(), Some(&b""[..]));
    assert_eq!(
        object(5).as_dict().unwrap().get(b"O").and_then(Object::as_string),
        Some(&[7; 32][..])
    );
}

#[test]
fn a_password_with_an_accent_is_tried_as_old_files_wrote_it() {
    // Revision 3's passwords are in PDFDocEncoding, where an e with an acute accent is one byte; a
    // keyboard gives two.
    let red = drawn(&written("", "", FILL).replace_encrypt(), b"").unwrap();
    for (as_written, opens) in
        [(&b"caf\xE9"[..], true), ("caf\u{e9}".as_bytes(), true), (b"cafe", false)]
    {
        let filled: Vec<u8> = as_written.iter().chain(&PADDING).copied().take(32).collect();
        let owner = [7u8; 32];
        let first = md5(&[&filled, &owner, &(-4i32).to_le_bytes()]);
        let key = (0..50).fold(first, |digest, _| md5(&[&digest]));
        let mut user = md5(&[&PADDING]);
        for round in 0..=19u8 {
            Rc4::new(&key.map(|b| b ^ round)).apply(&mut user);
        }
        let zeros = "00".repeat(16);
        let encrypt = format!(
            "/Filter /Standard /P -4 /V 2 /R 3 /Length 128 /O <{}> /U <{}{zeros}>",
            hex(&owner),
            hex(&user)
        );
        let bytes = written(&encrypt, "", &object_4(&key, FILL));
        let found = drawn(&bytes, "caf\u{e9}".as_bytes());
        assert_eq!(found, if opens { Ok(red.clone()) } else { Err(Error::Locked) });
    }
}
