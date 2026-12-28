//! Writes XPS files.

#[expect(
    dead_code,
    clippy::indexing_slicing,
    reason = "shared with the tests of the zip reader, which use all of it"
)]
#[path = "../../../zip/tests/common/mod.rs"]
pub(crate) mod zips;

use zips::{File, file, zip};

/// The namespace of Microsoft's dialect.
pub(crate) const MS: &str = "http://schemas.microsoft.com/xps/2005/06";

/// The parts of a document, which a test may change before it is written.
pub(crate) struct Parts {
    pub(crate) types: String,
    pub(crate) relationships: String,
    pub(crate) sequence: String,
    pub(crate) document: String,
    pub(crate) others: Vec<File>,
}

/// What the content types of XPS's own parts begin with.
const TYPE: &str = "application/vnd.ms-package.xps-";

impl Parts {
    /// One document with `pages`, in the dialect of this namespace.
    pub(crate) fn new(namespace: &str, pages: &[&str]) -> Self {
        let kinds = [
            ("rels", "application/vnd.openxmlformats-package.relationships+xml".to_owned()),
            ("fdseq", format!("{TYPE}fixeddocumentsequence+xml")),
            ("fdoc", format!("{TYPE}fixeddocument+xml")),
            ("fpage", format!("{TYPE}fixedpage+xml")),
            ("dict", format!("{TYPE}resourcedictionary+xml")),
            ("png", "image/png".to_owned()),
            ("jpg", "image/jpeg".to_owned()),
            ("tif", "image/tiff".to_owned()),
            ("wdp", "image/vnd.ms-photo".to_owned()),
            ("icc", "application/vnd.ms-color.iccprofile".to_owned()),
            ("ttf", "application/vnd.ms-opentype".to_owned()),
            ("odttf", "application/vnd.ms-package.obfuscated-opentype".to_owned()),
        ];
        let kinds: Vec<_> = kinds
            .iter()
            .map(|(end, kind)| format!("<Default Extension='{end}' ContentType='{kind}'/>"))
            .collect();
        let kinds = kinds.concat();
        let listed: Vec<_> =
            (1..=pages.len()).map(|i| format!("<PageContent Source='p/{i}.fpage'/>")).collect();
        let listed = listed.concat();
        Self {
            types: format!(
                "<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'>{kinds}</Types>"
            ),
            relationships: format!(
                "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>\
                 <Relationship Id='r1' Type='{namespace}/fixedrepresentation' Target='/s.fdseq'/></Relationships>"
            ),
            sequence: format!(
                "<FixedDocumentSequence xmlns='{namespace}'><DocumentReference Source='/d/1.fdoc'/></FixedDocumentSequence>"
            ),
            document: format!("<FixedDocument xmlns='{namespace}'>{listed}</FixedDocument>"),
            others: pages
                .iter()
                .zip(1..)
                .map(|(page, i)| file(&format!("d/p/{i}.fpage"), page.as_bytes()))
                .collect(),
        }
    }

    pub(crate) fn write(&self) -> Vec<u8> {
        let mut files = vec![
            file("[Content_Types].xml", self.types.as_bytes()),
            file("_rels/.rels", self.relationships.as_bytes()),
            file("s.fdseq", self.sequence.as_bytes()),
            file("d/1.fdoc", self.document.as_bytes()),
        ];
        files.extend(self.others.iter().cloned());
        zip(&files)
    }
}

/// A page with `content`.
pub(crate) fn page(content: &str) -> String {
    format!(
        "<FixedPage xmlns='{MS}' xmlns:x='{MS}/resourcedictionary-key' xml:lang='und' Width='100' Height='200' \
         xmlns:mc='http://schemas.openxmlformats.org/markup-compatibility/2006' xmlns:v='urn:other'>{content}</FixedPage>"
    )
}
