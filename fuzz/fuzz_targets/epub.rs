//! EPUB books: the input is a chapter, and behind zero bytes a package, its contents and what is encrypted, in a book that is
//! right otherwise; or, if it begins as a zip file does, a whole book. All of it is read. Never a panic, and never more work
//! than allowed.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_epub_syntax::{Book, Contents, MAX_CHAPTER, Meter, Node, Tree, resolve};

/// The work allowed for opening a book, for its contents and for a chapter.
const ALLOWED: u64 = 1 << 24;

/// Where the package is, and a package for a book that brings none.
const CONTAINER: &str = "<container xmlns='urn:oasis:names:tc:opendocument:xmlns:container'><rootfiles>\
    <rootfile full-path='a/p' media-type='application/oebps-package+xml'/></rootfiles></container>";
const PACKAGE: &str = "<package xmlns='http://www.idpf.org/2007/opf'><manifest>\
    <item id='c' href='c' media-type='application/xhtml+xml'/><item id='n' href='n' properties='nav' media-type='application/xhtml+xml'/>\
    </manifest><spine><itemref idref='c'/></spine></package>";

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |c, &b| {
        (0..8)
            .fold(c ^ u32::from(b), |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 })
    })
}

/// A zip file with nothing packed.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut directory) = (vec![], vec![]);
    for (name, data) in files {
        let at = (out.len() as u32).to_le_bytes();
        let len = (data.len() as u32).to_le_bytes();
        let mut fields = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fields.extend(crc32(data).to_le_bytes());
        fields.extend([len, len].concat());
        fields.extend([name.len() as u8, 0, 0, 0]);
        out.extend([b"PK\x03\x04", &fields[..], name.as_bytes(), data].concat());
        directory
            .extend([b"PK\x01\x02\x14\0", &fields[..], &[0; 10], &at, name.as_bytes()].concat());
    }
    let start = (out.len() as u32).to_le_bytes();
    let count = [files.len() as u8, 0];
    let size = (directory.len() as u32).to_le_bytes();
    out.extend(directory);
    out.extend([b"PK\x05\x06\0\0\0\0", &count[..], &count, &size, &start, &[0, 0]].concat());
    out
}

fn chapter(data: &[u8]) {
    let mut meter = Meter::new(ALLOWED);
    let Ok(tree) = Tree::read(data, &mut meter) else { return };
    let root = tree.root().unwrap();
    // Each is met once, below the one it says it is in.
    let (mut met, mut next) = (vec![false; tree.count()], vec![root]);
    while let Some(node) = next.pop() {
        assert!(!std::mem::replace(&mut met[node.index()], true), "a node in two places");
        for child in tree.children(node) {
            assert_eq!(tree.parent(child), Some(node));
            next.push(child);
        }
        if let Some(Node::Element(_, name)) = tree.get(node) {
            assert!(!matches!(name, "script"));
            assert!(tree.attributes(node).all(|(name, _)| !name.starts_with("on")));
        }
    }
    if let Some(cut) = tree.cut() {
        assert_eq!(cut.open.first(), Some(&root));
        let is_chain = cut.open.windows(2).all(|two| tree.children(two[0]).last() == Some(two[1]));
        assert!(is_chain, "what was open is not the end of what is there");
        assert!(tree.children(*cut.open.last().unwrap()).next().is_some());
    }
}

fn read(data: &[u8]) {
    let mut meter = Meter::new(ALLOWED);
    let Ok(book) = Book::open(data, &mut meter) else { return };
    assert!(!book.chapters().is_empty());
    if let Some(Contents::Nav(part) | Contents::Ncx(part)) = book.contents() {
        assert!(!book.name(part).is_empty());
    }
    if let Ok(headings) = book.headings(&mut Meter::new(ALLOWED)) {
        for heading in headings {
            assert!(heading.level < 32 && (1..=200).contains(&heading.text.chars().count()));
            assert!(heading.to.is_none_or(|(part, _)| !book.name(part).is_empty()));
        }
    }
    for part in book.chapters().iter().filter_map(|chapter| chapter.part).take(4) {
        if let Ok(data) = book.read(part, MAX_CHAPTER, &mut meter) {
            chapter(&data);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if data.starts_with(b"PK") {
        return read(data);
    }
    let mut parts = data.splitn(4, |&b| b == 0);
    let mut next = || parts.next().filter(|part| !part.is_empty());
    let (text, package, contents, locks) = (next().unwrap_or_default(), next(), next(), next());
    chapter(text);
    if let Ok(address) = std::str::from_utf8(text)
        && let Ok(Some((name, _))) = resolve("a/b", address)
    {
        assert!(!name.split('/').any(|part| part == ".."), "{name}");
    }
    let mut files = vec![
        ("mimetype", &b"application/epub+zip"[..]),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("a/p", package.unwrap_or(PACKAGE.as_bytes())),
        ("a/c", text),
        ("a/n", contents.unwrap_or(text)),
        ("a/f", b"font"),
    ];
    files.extend(locks.map(|locks| ("META-INF/encryption.xml", locks)));
    read(&zip(&files));
});
