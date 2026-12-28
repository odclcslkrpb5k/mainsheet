//! Books made for the tests: the parts they have, and what their lists say.

#[expect(dead_code, reason = "made for the tests of the zip reader, which need more")]
#[path = "../../../zip/tests/common/mod.rs"]
pub(crate) mod zips;

use zips::{file, stored, zip};

/// A book of these parts, by name.
pub(crate) type Parts = Vec<(String, Vec<u8>)>;

/// Where the standard has the container's list (EPUB 3.3 §4.2.6.3.1), and where these books have their package.
pub(crate) const CONTAINER: &str = "META-INF/container.xml";
pub(crate) const PACKAGE: &str = "OEBPS/content.opf";

pub(crate) fn container(roots: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles>{roots}</rootfiles></container>"
    )
}

pub(crate) fn root(path: &str) -> String {
    format!("<rootfile full-path=\"{path}\" media-type=\"application/oebps-package+xml\"/>")
}

/// A package with this in its metadata, its manifest and its spine.
pub(crate) fn package(metadata: &str, manifest: &str, spine: &str) -> String {
    format!(
        "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"other\">no</dc:identifier><dc:identifier id=\"uid\">urn:uuid:12345678-9abc-def0-1122-334455667788</dc:identifier>{metadata}</metadata><manifest>{manifest}</manifest>{spine}</package>"
    )
}

/// An item of the manifest, its media type by its name.
pub(crate) fn item(id: &str, href: &str, more: &str) -> String {
    let kind = match href.rsplit_once('.').map_or("", |(_, end)| end) {
        "xhtml" => "application/xhtml+xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "css" => "text/css",
        "otf" => "font/otf",
        "ncx" => "application/x-dtbncx+xml",
        _ => "application/x-other",
    };
    format!("<item id=\"{id}\" href=\"{href}\" media-type=\"{kind}\" {more}/>")
}

/// Two chapters, a style, a font, a picture, and contents of both kinds.
pub(crate) fn plain() -> Parts {
    let manifest = [
        item("one", "text/one.xhtml", ""),
        item("two", "text/t%20w%C3%B6.xhtml", ""),
        item("nav", "nav.xhtml", "properties=\"scripted nav\""),
        item("css", "main.css", ""),
        item("font", "a.otf", ""),
        item("png", "images/a.png", ""),
        item("ncx", "toc.ncx", ""),
    ]
    .concat();
    let spine =
        "<spine toc=\"ncx\"><itemref idref=\"one\"/><itemref idref=\"two\" linear=\"no\"/></spine>";
    let mut parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        (PACKAGE.into(), package("", &manifest, spine).into()),
    ];
    for name in [
        "text/one.xhtml",
        "text/t w\u{f6}.xhtml",
        "nav.xhtml",
        "main.css",
        "a.otf",
        "images/a.png",
        "toc.ncx",
    ] {
        parts.push((format!("OEBPS/{name}"), name.into()));
    }
    parts
}

/// The same with another package.
pub(crate) fn with_package(text: &str) -> Parts {
    let mut parts = plain();
    parts[1].1 = text.into();
    parts
}

pub(crate) fn book(parts: &Parts) -> Vec<u8> {
    let first = stored("mimetype", b"application/epub+zip");
    let rest = parts.iter().map(|(name, data)| file(name, data));
    zip(&[first].into_iter().chain(rest).collect::<Vec<_>>())
}
