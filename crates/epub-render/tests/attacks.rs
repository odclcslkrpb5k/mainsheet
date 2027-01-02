//! Attacks on readers of books that were published, made anew here, through the real helper (docs/plan-epub.md §9). The study's own books
//! (Franken, Van Goethem and Joosen, 2021; github.com/DistriNet/evil-epubs) were run besides: see there.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../epub-syntax/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;

use common::{CONTAINER, PACKAGE, Parts, book, container, item, package, root, zips};
use mainsheet_viewer::{Deadlines, Link, Spec, check, links, select};

fn spec() -> Spec {
    Spec {
        format: "EPUB",
        program: PathBuf::from(env!("CARGO_BIN_EXE_mainsheet-epub-render")),
        runner: None,
        arena_mib: 2048,
        deadlines: Deadlines::default(),
    }
}

fn lines(bytes: &[u8]) -> Vec<String> {
    check(spec(), bytes, 96).unwrap()
}

/// A book of one chapter with this in its head and its body, and these parts besides.
fn parts(head: &str, body: &str, more: Parts) -> Parts {
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head>{head}</head><body>{body}</body></html>"
    );
    let all = package("", &item("c", "c.xhtml", ""), "<spine><itemref idref='c'/></spine>");
    let mut parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        (PACKAGE.into(), all.into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
    ];
    parts.extend(more);
    parts
}

/// What can be selected on the first page, from its first corner to its last.
fn said(bytes: &[u8]) -> String {
    select(spec(), bytes, 0, (0.0, 0.0), (432.0, 648.0)).unwrap().unwrap().1
}

/// CVE-2025-71382: `MuPDF` went up through all elements around one for each value that it inherits, one call in another, and ran out of stack.
#[test]
fn elements_in_elements_that_inherit_everything() {
    let open = "<span style='font: inherit; color: inherit; margin: inherit; border: inherit'>";
    let of = |deep: usize| {
        let body = format!("<p>before {}deep{}</p>", open.repeat(deep), "</span>".repeat(deep));
        book(&parts("", &body, vec![]))
    };
    assert_eq!(said(&of(200)), "before deep");
    // Deeper than any book the chapter ends before its one paragraph, and the title says that text is missing.
    let found = lines(&of(100_000));
    assert!(!found.iter().any(|line| line.contains("poisoned") && !line.contains("0 poisoned")));
    assert!(found.last().unwrap().ends_with("0 respawns"), "{found:?}");
}

/// CVE-2026-25636: calibre joined the address of what is encrypted to a folder, and wrote there. Here nothing is ever written; what is
/// encrypted and no font of the book locks it, and a name that leads out of the book names nothing.
#[test]
fn a_list_of_encrypted_parts_leads_nowhere() {
    let list = |algorithm: &str, uri: &str| {
        let text = format!(
            "<encryption xmlns='urn:oasis:names:tc:opendocument:xmlns:container' xmlns:e='http://www.w3.org/2001/04/xmlenc#'><e:EncryptedData><e:EncryptionMethod Algorithm='{algorithm}'/><e:CipherData><e:CipherReference URI='{uri}'/></e:CipherData></e:EncryptedData></encryption>"
        );
        book(&parts("", "<p>a</p>", vec![("META-INF/encryption.xml".into(), text.into())]))
    };
    let locked = "open: refused: the document is encrypted in a way this viewer does not know";
    for uri in ["/etc/passwd", "../../../etc/passwd", "file:///etc/passwd"] {
        assert_eq!(
            lines(&list("http://www.idpf.org/2008/embedding", uri)).first().unwrap(),
            "open: 1 pages"
        );
        assert_eq!(lines(&list("http://www.w3.org/2001/04/xmlenc#aes256-cbc", uri)), [locked]);
    }
}

/// The names of parts that lead out of a folder, and links to other files, as unpackers follow them ("zip slip"; and the study's third way to
/// the files of a reader).
#[test]
fn parts_are_no_places_on_the_disk() {
    /// Where a directory's entry says which system wrote it, and its attributes there begin; Unix, and a symbolic link (APPNOTE 4.4.2, 4.4.15).
    const SYSTEM: usize = 5;
    const KIND: usize = 41;
    const UNIX: u8 = 3;
    const LINK: u8 = 0xA0;
    let refused =
        ["open: refused: the file could be read as another document too, and is not shown"];
    for name in ["../../etc/x.png", "/etc/x.png", "OEBPS/../../x.png", "C:/x.png", "a\\..\\x.png"] {
        let data = book(&parts("", "<p>a</p>", vec![(name.into(), b"x".to_vec())]));
        assert_eq!(lines(&data), refused, "{name}");
    }
    let mut files = vec![zips::stored("mimetype", b"application/epub+zip")];
    let image = "<img src='x.png'/>";
    files.extend(parts("", image, vec![]).iter().map(|(name, data)| zips::file(name, data)));
    let mut link = zips::stored("OEBPS/x.png", b"/etc/passwd");
    link.second = vec![(SYSTEM, UNIX), (KIND, LINK)];
    files.push(link);
    assert_eq!(lines(&zips::zip(&files)), refused);
}

/// The study's first and second way: addresses of files and servers, wherever a book may have one.
#[test]
fn addresses_reach_nothing_but_the_book() {
    for to in [
        "file:///etc/",
        "http://localhost/",
        "//localhost/",
        "/etc/",
        "../../../../etc/",
        "jar:file:///etc/x!/",
    ] {
        let head = format!(
            "<base href='{to}'/><link rel='stylesheet' href='{to}a.css'/><meta http-equiv='refresh' content='0; url={to}'/>
            <style>@import url({to}b.css); @font-face {{ font-family: f; src: url({to}f.ttf) }}
            body {{ font-family: f; background: url({to}a.png); list-style-image: url({to}l.png) }}</style>"
        );
        let body = format!(
            "<p>Words</p><img src='{to}a.png'/><iframe src='{to}a.html'>no</iframe><object data='{to}a.html'/><embed src='{to}a'/>
            <audio src='{to}a.mp3'/><video src='{to}a.mp4' poster='{to}a.png'/>
            <svg xmlns='http://www.w3.org/2000/svg' xmlns:x='http://www.w3.org/1999/xlink' width='9' height='9'>
            <rect width='5' height='5'/><image x:href='{to}a.svg' width='9' height='9'/><use x:href='{to}a.svg#a'/></svg>"
        );
        let found = lines(&book(&parts(&head, &body, vec![])));
        assert_eq!(found.first().unwrap(), "open: 1 pages", "{to}");
        assert_eq!(found.get(1).unwrap(), "page 1: ok 576x864 [image-missing]", "{to}");
        assert!(said(&book(&parts(&head, &body, vec![]))).starts_with("Words"), "{to}");
    }
}

/// What starts something by itself elsewhere starts nothing, and a link to a program or a file leads nowhere when it is clicked.
#[test]
fn nothing_runs_and_links_start_nothing() {
    let body = |to: &str| {
        format!(
            "<script>document.write('ran')</script><noscript><p>no script</p></noscript>
            <a href='{to}' onclick='x()' style='display: block; height: 400px'>here</a><img src='x' onerror='y()'/>"
        )
    };
    for to in [
        "javascript:x()",
        "file:///etc/passwd",
        "data:text/html,x",
        "calculator:",
        "ms-settings:",
        "ssh://x",
        "smb://x/y",
    ] {
        let data = book(&parts("<script>1</script>", &body(to), vec![]));
        assert!(!said(&data).contains("ran"), "{to}");
        let found = links(spec(), &data, 0, &[(200.0, 200.0)]).unwrap();
        assert!(matches!(found.as_slice(), [None | Some(Link::Elsewhere)]), "{to}: {found:?}");
    }
}
