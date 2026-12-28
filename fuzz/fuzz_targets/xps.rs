//! XPS packages: the input is the markup of a page and of a dictionary it may use, in a package that is right; or,
//! if it begins as a zip file does, a whole package. Its pages are read and drawn, small. Never a panic, and never more
//! work than allowed.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_xps_page::{Document, Viewport};
use mainsheet_xps_syntax::{Meter, NodeId, Package, Tree, values};

/// The work allowed for opening and for a page.
const ALLOWED: u64 = 1 << 24;

/// The parts around the page, as small as may be: what each is,
const TYPES: &str = "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'>\
    <Default Extension='a' ContentType='application/vnd.ms-package.xps-fixeddocumentsequence+xml'/>\
    <Default Extension='b' ContentType='application/vnd.ms-package.xps-fixeddocument+xml'/>\
    <Default Extension='c' ContentType='application/vnd.ms-package.xps-fixedpage+xml'/>\
    <Default Extension='d' ContentType='application/vnd.ms-package.xps-resourcedictionary+xml'/>\
    <Default Extension='f' ContentType='application/vnd.ms-opentype'/></Types>";
/// A font for its letters: `a.f`.
const FONT: &[u8] = include_bytes!("../../fonts/liberation/LiberationSans-Regular.ttf");
/// where the document starts,
const RELATIONSHIPS: &str = "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>\
    <Relationship Id='a' Type='http://schemas.microsoft.com/xps/2005/06/fixedrepresentation' Target='/a.a'/></Relationships>";
/// the one document,
const SEQUENCE: &str = "<FixedDocumentSequence xmlns='http://schemas.microsoft.com/xps/2005/06'>\
    <DocumentReference Source='a.b'/></FixedDocumentSequence>";
/// and its one page.
const DOCUMENT: &str = "<FixedDocument xmlns='http://schemas.microsoft.com/xps/2005/06'>\
    <PageContent Source='a.c'/></FixedDocument>";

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

fn count(tree: &Tree, id: NodeId) -> usize {
    tree.children(id).map(|(id, _)| 1 + count(tree, id)).sum()
}

fn read(data: &[u8]) {
    let mut meter = Meter::new(ALLOWED);
    let Ok(package) = Package::open(data, &mut meter) else { return };
    for page in 0..package.pages().len().min(4) {
        let mut meter = Meter::new(ALLOWED);
        let Ok(page) = package.page(page, &mut meter) else { continue };
        assert!(count(&page.tree, page.root) < 1_000_000);
    }
    let Ok(document) = Document::open(data) else { return };
    for (page, dpi) in (0..document.pages().min(4)).zip([24.0, 96.0, 10.0, 200.0]) {
        let viewport = Viewport { x: 3, y: 5, width: 40, height: 30 };
        if let Ok(drawn) = document.render_within(page, dpi, viewport, ALLOWED) {
            assert_eq!((drawn.pixmap.width(), drawn.pixmap.height()), (40, 30));
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if data.starts_with(b"PK") {
        return read(data);
    }
    // A page, and behind a zero byte a dictionary.
    let at = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let (page, dictionary) = data.split_at(at);
    let dictionary = dictionary.get(1..).unwrap_or_default();
    if let Ok(text) = std::str::from_utf8(page) {
        let _ = values::figures(text, |_| {});
        let _ = values::indices(text, |_| {});
        let _ = values::color(text);
        let _ = mainsheet_xps_syntax::resolve("a/b.c", text);
    }
    let parts: [(&str, &[u8]); 7] = [
        ("[Content_Types].xml", TYPES.as_bytes()),
        ("_rels/.rels", RELATIONSHIPS.as_bytes()),
        ("a.a", SEQUENCE.as_bytes()),
        ("a.b", DOCUMENT.as_bytes()),
        ("a.c", page),
        ("a.d", dictionary),
        ("a.f", FONT),
    ];
    let whole = zip(&parts);
    assert!(Package::open(&whole, &mut Meter::new(ALLOWED)).is_ok(), "a right package was refused");
    read(&whole);
});
