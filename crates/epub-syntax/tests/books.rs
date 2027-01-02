//! Every rule of docs/plan-epub.md §5 about the container and the package: a book that breaks just that one, and what
//! becomes of it.

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests: a failure is a panic, and the numbers are the tests' own"
)]

mod common;

use common::{PACKAGE, Parts, book, container, item, package, plain, root, with_package};
use mainsheet_epub_syntax::{Book, Contents, Error, Kind, Meter, ZipError, resolve};

fn error(parts: &Parts) -> Error {
    Book::open(&book(parts), &mut Meter::new(1 << 30)).unwrap_err()
}

/// The names of the chapters shown, `-` for one that is not.
fn chapters(parts: &Parts) -> Vec<String> {
    let data = book(parts);
    let open = Book::open(&data, &mut Meter::new(1 << 30)).unwrap();
    let name = |part| open.name(part).to_owned();
    open.chapters().iter().map(|c| c.part.map_or("-".to_owned(), name)).collect()
}

fn spine(ids: &[&str]) -> String {
    let refs: Vec<_> = ids.iter().map(|id| format!("<itemref idref=\"{id}\"/>")).collect();
    let refs = refs.concat();
    format!("<spine>{refs}</spine>")
}

#[test]
fn a_plain_book_opens() {
    let data = book(&plain());
    let mut meter = Meter::new(1 << 30);
    let open = Book::open(&data, &mut meter).unwrap();
    let names: Vec<_> = open.chapters().iter().map(|c| open.name(c.part.unwrap())).collect();
    assert_eq!(names, ["OEBPS/text/one.xhtml", "OEBPS/text/t w\u{f6}.xhtml"]);
    assert_eq!(open.chapters().iter().map(|c| c.is_aside).collect::<Vec<_>>(), [false, true]);
    assert!(!open.has_others() && !open.turns_left() && !open.chapters()[0].is_fixed);
    let nav = open.find("OEBPS/nav.xhtml").unwrap().unwrap();
    assert_eq!((open.contents(), open.kind(nav)), (Some(Contents::Nav(nav)), Kind::Xhtml));

    let one = open.chapters()[0].part.unwrap();
    let to = |address| open.follow(one, address).unwrap().map(|(p, at)| (open.name(p), at));
    assert_eq!(to("../images/a.png"), Some(("OEBPS/images/a.png", "")));
    assert_eq!(to("T%20W%C3%96.xhtml#x"), Some(("OEBPS/text/t w\u{f6}.xhtml", "x")));
    assert_eq!(to("#here"), Some(("OEBPS/text/one.xhtml", "here")));
    assert_eq!(to("none.png"), None);
    let css = open.find("oebps/MAIN.css").unwrap().unwrap();
    assert_eq!(
        (open.kind(css), open.read(css, 99, &mut meter).unwrap()),
        (Kind::Style, b"main.css".to_vec())
    );
    let too_long = Error::Zip(ZipError::Limit("the size of an entry"));
    assert_eq!(open.read(css, 7, &mut meter).unwrap_err(), too_long);
}

#[test]
fn addresses_lead_nowhere_but_into_the_book() {
    let at = |folder: &str, address: &str| resolve(folder, address).unwrap().map(|(name, _)| name);
    for (address, name) in [
        ("a", "x/y/a"),
        ("./a", "x/y/a"),
        ("../a", "x/a"),
        ("../../../../a", "a"),
        ("/a", "a"),
        (" a \n", "x/y/a"),
        ("a?q=1#f", "x/y/a"),
        ("%2e%2e/a", "x/a"),
        ("a%", "x/y/a%"),
        ("%C3%A9", "x/y/\u{e9}"),
        ("a//b", "x/y/a/b"),
        ("", "x/y"),
        ("b:c/d", ""),
    ] {
        let wanted = (!name.is_empty()).then(|| name.to_owned());
        assert_eq!(at("x/y", address), wanted, "{address}");
    }
    // Of the network and the disk, and what is no name: control characters, other separators, no text.
    for address in [
        "http://a/b",
        "file:///etc/passwd",
        "//a/b",
        "data:,x",
        "javascript:x",
        "mailto:a",
        "a%2Fb",
        "a%5Cb",
        "a\\b",
        "a%00",
        "%E9",
    ] {
        assert_eq!(at("x", address), None, "{address}");
    }
    assert_eq!(at("", &"a".repeat(5000)), None);
}

#[test]
fn the_first_package_counts() {
    let mut parts = plain();
    parts[0].1 = container(&(root(PACKAGE) + &root("other.opf"))).into();
    let data = book(&parts);
    let open = Book::open(&data, &mut Meter::new(1 << 30)).unwrap();
    assert!(open.has_others());
    // Of another kind, it is none.
    let pdf = "<rootfile full-path=\"a.pdf\" media-type=\"application/pdf\"/>";
    parts[0].1 = container(&(pdf.to_owned() + &root(PACKAGE))).into();
    assert_eq!(chapters(&parts).len(), 2);
    // Written as an address.
    parts[0].1 = container(&root("./OEBPS/content%2Eopf")).into();
    assert_eq!(chapters(&parts).len(), 2);

    for (roots, wanted) in [
        ("", Error::Missing("a package in the container")),
        (&*root("none.opf"), Error::Missing("the package")),
        (pdf, Error::Missing("a package in the container")),
        (
            "<rootfile media-type=\"application/oebps-package+xml\"/>",
            Error::Refused("a container without a path"),
        ),
    ] {
        parts[0].1 = container(roots).into();
        assert_eq!(error(&parts), wanted, "{roots}");
    }
    parts.remove(0);
    assert_eq!(error(&parts), Error::NotEpub);
}

#[test]
fn a_file_is_one_thing() {
    let mut parts = plain();
    parts.push(("_rels/.rels".into(), vec![]));
    assert_eq!(error(&parts), Error::Refused("a book that is a package of another kind too"));
    // Names that are one but for capitals and accents, of which readers take the one or the other.
    for (a, b) in [
        ("\u{e9}.png", "e\u{301}.png"),
        ("\u{c9}", "\u{e9}"),
        ("stra\u{df}e", "STRASSE"),
        ("\u{3c3}", "\u{3c2}"),
        ("a\u{323}\u{307}", "a\u{307}\u{323}"),
        ("\u{1e69}", "s\u{307}\u{323}"),
        ("\u{ac01}", "\u{1100}\u{1161}\u{11a8}"),
    ] {
        let mut parts = plain();
        parts.extend([a, b].map(|name| (name.into(), vec![])));
        assert_eq!(error(&parts), Error::Refused("two parts of one name"), "{a} {b}");
    }
    let mut parts = plain();
    parts.extend(["\u{e9}", "E\u{301}/a"].map(|name| (name.into(), vec![])));
    assert_eq!(error(&parts), Error::Refused("a name that is a file's and a folder's"));
    // These are not one.
    let mut parts = plain();
    parts.extend(
        ["\u{e9}", "e", "\u{e8}", "\u{e9}.a", "\u{e9} a/b"].map(|name| (name.into(), vec![])),
    );
    assert_eq!(chapters(&parts).len(), 2);
}

#[test]
fn what_is_not_shown_is_replaced_or_missing() {
    let manifest = [
        item("pdf", "a.pdf", "fallback=\"gone\""),
        item("gone", "gone.xhtml", "fallback=\"png\""),
        item("png", "images/a.png", ""),
        item("ring", "a.mov", "fallback=\"ring2\""),
        item("ring2", "b.mov", "fallback=\"ring\""),
        item("self", "c.mov", "fallback=\"self\""),
        item("far", "http://a/b.xhtml", ""),
        item("one", "text/one.xhtml", ""),
    ]
    .concat();
    let order = spine(&["pdf", "gone", "ring", "self", "far", "none", "one", "one"]);
    let shown = chapters(&with_package(&package("", &manifest, &order)));
    let (png, one) = ("OEBPS/images/a.png", "OEBPS/text/one.xhtml");
    // The same chapter twice stands there twice.
    assert_eq!(shown, [png, png, "-", "-", "-", "-", one, one]);
}

#[test]
fn the_package_says_one_thing() {
    let one = item("one", "text/one.xhtml", "");
    let twice = package("", &[&*one, &item("one", "nav.xhtml", "")].concat(), &spine(&["one"]));
    assert_eq!(
        error(&with_package(&twice)),
        Error::Refused("two parts with one mark in the package")
    );
    for (manifest, order) in [(&*one, "<spine/>"), ("", "")] {
        let empty = package("", manifest, order);
        assert_eq!(error(&with_package(&empty)), Error::Missing("a chapter"));
    }
    // A document type may name another document, but bring no rules.
    let good = package("", &one, &spine(&["one"]));
    let named = "<!DOCTYPE package PUBLIC \"+//ISBN//DTD x//EN\" 'http://a/[b>.dtd' >";
    assert_eq!(chapters(&with_package(&(named.to_owned() + &good))).len(), 1);
    for own in ["<!DOCTYPE package [<!ENTITY a 'b'>]>", "<!DOCTYPE package SYSTEM 'a' []>"] {
        let own = error(&with_package(&(own.to_owned() + &good)));
        assert_eq!(own, Error::Refused("a list with a document type of its own"));
    }
    assert!(matches!(error(&with_package(good.strip_suffix('>').unwrap())), Error::Xml(_)));
}

#[test]
fn pages_may_be_fixed_and_turn_the_other_way() {
    let manifest = [item("one", "text/one.xhtml", ""), item("two", "nav.xhtml", "")].concat();
    let order = "<spine page-progression-direction=\"rtl\"><itemref idref=\"one\"/><itemref idref=\"two\" properties=\"x rendition:layout-reflowable\"/></spine>";
    let fixed = |metadata: &str| {
        let data = book(&with_package(&package(metadata, &manifest, order)));
        let open = Book::open(&data, &mut Meter::new(1 << 30)).unwrap();
        assert!(open.turns_left());
        [0, 1].map(|at| open.chapters()[at].is_fixed)
    };
    let layout = |refines: &str, text: &str| {
        format!("<meta property=\"rendition:layout\" {refines}>{text}</meta>")
    };
    assert_eq!(fixed(&layout("", " pre-paginated ")), [true, false]);
    assert_eq!(fixed(&layout("", "reflowable")), [false, false]);
    assert_eq!(fixed(&layout("refines=\"#one\"", "pre-paginated")), [false, false]);
    assert_eq!(fixed("<meta name=\"fixed-layout\" content=\"true\"/>"), [true, false]);
}

#[test]
fn the_older_contents_count_if_there_are_no_others() {
    let manifest = [item("one", "text/one.xhtml", ""), item("n", "toc.ncx", "")].concat();
    let found = |toc: &str| {
        let order = format!("<spine {toc}><itemref idref=\"one\"/></spine>");
        let data = book(&with_package(&package("", &manifest, &order)));
        let open = Book::open(&data, &mut Meter::new(1 << 30)).unwrap();
        open.contents().map(|c| match c {
            Contents::Nav(part) | Contents::Ncx(part) => open.name(part).to_owned(),
        })
    };
    assert_eq!(found("toc=\"n\"").as_deref(), Some("OEBPS/toc.ncx"));
    assert_eq!((found(""), found("toc=\"gone\"")), (None, None));
}

/// The two ways that fonts are scrambled, by the names they have in the list: of the standard, and of Adobe.
const IDPF: &str = "http://www.idpf.org/2008/embedding";
const ADOBE: &str = "http://ns.adobe.com/pdf/enc#RC";

fn locked(algorithm: &str, uri: &str) -> Parts {
    let text = format!(
        "<encryption xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" xmlns:e=\"http://www.w3.org/2001/04/xmlenc#\"><e:EncryptedData><e:EncryptionMethod Algorithm=\"{algorithm}\"/><e:CipherData><e:CipherReference URI=\"{uri}\"/></e:CipherData></e:EncryptedData></encryption>"
    );
    let mut parts = plain();
    parts.push(("META-INF/encryption.xml".into(), text.into()));
    parts
}

#[test]
fn a_scrambled_font_is_put_right() {
    // SHA-1 of the identifier, by `printf %s 'urn:uuid:12345678-9abc-def0-1122-334455667788' | sha1sum`, and its UUID.
    let sha1 = [
        0xc7, 0x96, 0x18, 0xc1, 0xb7, 0xad, 0x32, 0x56, 0xc1, 0x8c, 0x88, 0x17, 0x26, 0xaf, 0x1e,
        0xf8, 0x4a, 0x4c, 0x8b, 0xd5,
    ];
    let uuid = [
        0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
        0x88,
    ];
    for (way, key, count) in [(IDPF, &sha1[..], 1040), (ADOBE, &uuid, 1024)] {
        let mut parts = locked(way, "OEBPS/a.otf");
        let font: Vec<u8> = (0..3000u32).map(|i| i.to_le_bytes()[0]).collect();
        let mix = |(i, b): (usize, &u8)| if i < count { b ^ key[i % key.len()] } else { *b };
        parts.iter_mut().find(|p| p.0 == "OEBPS/a.otf").unwrap().1 =
            font.iter().enumerate().map(mix).collect();
        let data = book(&parts);
        let mut meter = Meter::new(1 << 30);
        let open = Book::open(&data, &mut meter).unwrap();
        let part = open.find("OEBPS/a.otf").unwrap().unwrap();
        assert!(open.read(part, 1 << 20, &mut meter).unwrap() == font, "{way}");
    }
}

#[test]
fn whatever_else_is_encrypted_locks_the_book() {
    // AES, as shops have it; a chapter that is said to be scrambled as fonts are; no word of how; a key to be had.
    assert_eq!(
        error(&locked("http://www.w3.org/2001/04/xmlenc#aes128-cbc", "OEBPS/a.otf")),
        Error::Locked
    );
    assert_eq!(error(&locked(IDPF, "OEBPS/text/one.xhtml")), Error::Locked);
    for (from, to) in
        [("<e:EncryptionMethod", "<e:Other"), ("<e:CipherData>", "<e:EncryptedKey/><e:CipherData>")]
    {
        let mut parts = locked(IDPF, "OEBPS/a.otf");
        let list = &mut parts.last_mut().unwrap().1;
        *list = String::from_utf8(list.clone()).unwrap().replace(from, to).into();
        assert_eq!(error(&parts), Error::Locked, "{to}");
    }
    // A font that is not in the book is no lock.
    assert_eq!(chapters(&locked(IDPF, "OEBPS/none.otf")).len(), 2);
}

#[test]
fn limits_hold_and_all_work_is_paid_for() {
    let one = item("one", "text/one.xhtml", "");
    let many = |n: usize| with_package(&package("", &one, &spine(&vec!["one"; n])));
    assert_eq!(chapters(&many(10_000)).len(), 10_000);
    assert_eq!(error(&many(10_001)), Error::Limit("the number of chapters"));

    let data = book(&plain());
    let mut meter = Meter::new(1 << 30);
    Book::open(&data, &mut meter).unwrap();
    let used = meter.used();
    Book::open(&data, &mut Meter::new(used)).unwrap();
    for part in 0..16 {
        let less = Book::open(&data, &mut Meter::new(used * part / 16)).unwrap_err();
        assert_eq!(less, Error::WorkLimit, "{part}/16");
    }
}

/// The headings of a book whose contents are this, each as `level text > part#place`.
fn headings(name: &str, text: &str) -> Vec<String> {
    let mut parts = plain();
    if name == "toc.ncx" {
        // Without the newer ones.
        parts[1].1 =
            String::from_utf8(parts[1].1.clone()).unwrap().replace("scripted nav", "").into();
    }
    let full = format!("OEBPS/{name}");
    parts.iter_mut().find(|part| part.0 == full).unwrap().1 = text.into();
    let data = book(&parts);
    let mut meter = Meter::new(1 << 30);
    let open = Book::open(&data, &mut meter).unwrap();
    let to = |to: &Option<_>| match to {
        Some((part, place)) => format!("{}#{place}", open.name(*part)),
        None => "-".to_owned(),
    };
    let found = open.headings(&mut meter).unwrap();
    found.iter().map(|h| format!("{} {} > {}", h.level, h.text, to(&h.to))).collect()
}

#[test]
fn the_contents_are_read_line_by_line() {
    let nav = |lists: &str| {
        format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{lists}</body></html>"
        )
    };
    let list = "<nav epub:type=\"page-list\"><ol><li><a href=\"x\">1</a></li></ol></nav><nav epub:type=\"x toc\"><h1>Contents</h1><ol>
        <li><a href=\"text/one.xhtml#a\">One <i>and</i>\n  more</a><ol><li><a href=\"text/t%20w%C3%B6.xhtml\">Two</a></li><li><span>Only words</span></li></ol> not this</li>
        <li><p><a href=\"http://a/b\">Out</a> <a href=\"nav.xhtml\">second</a></p></li><li><a href=\"text/one.xhtml\"> </a></li></ol></nav>";
    assert_eq!(
        headings("nav.xhtml", &nav(list)),
        [
            "0 One and more > OEBPS/text/one.xhtml#a",
            "1 Two > OEBPS/text/t w\u{f6}.xhtml#",
            "1 Only words > -",
            "0 Out second > OEBPS/nav.xhtml#",
        ]
    );
    let unnamed = "<nav><ol><li>a</li></ol></nav><nav><ol><li>b</li></ol></nav>";
    assert_eq!(headings("nav.xhtml", &nav(unnamed)), ["0 a > -"]);
    assert_eq!(headings("nav.xhtml", &nav("<p>a</p>")).len(), 0);

    let ncx = "<!DOCTYPE ncx PUBLIC \"-//NISO//DTD ncx 2005-1//EN\" \"http://www.daisy.org/z3986/2005/ncx-2005-1.dtd\"><ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\"><docTitle><text>The book</text></docTitle><navMap>
        <navPoint><navLabel><text>One\n more</text></navLabel><content src=\"text/one.xhtml#a\"/><navPoint><navLabel><text>Two</text></navLabel><content src=\"gone\"/></navPoint></navPoint>
        <navPoint><navLabel><text>Three</text></navLabel><content src=\"nav.xhtml\"/></navPoint></navMap><pageList><pageTarget><navLabel><text>1</text></navLabel><content src=\"x\"/></pageTarget></pageList></ncx>";
    assert_eq!(
        headings("toc.ncx", ncx),
        ["0 One more > OEBPS/text/one.xhtml#a", "1 Two > -", "0 Three > OEBPS/nav.xhtml#"]
    );
}

#[test]
fn contents_have_an_end() {
    let list = |items: &str| {
        format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><nav><ol>{items}</ol></nav></body></html>"
        )
    };
    let long = headings("nav.xhtml", &list(&format!("<li>{}</li>", "\u{e9}".repeat(300))));
    assert_eq!(long, [format!("0 {} > -", "\u{e9}".repeat(200))]);
    // Forty lists in each other are shown as 32.
    let deep = "<li>a<ol>".repeat(40) + "<li>b</li>" + &"</ol></li>".repeat(40);
    let deep = headings("nav.xhtml", &list(&deep));
    assert_eq!((deep.len(), deep.last().unwrap().as_str()), (41, "31 b > -"));

    let mut parts = plain();
    let many = list(&"<li>a</li>".repeat(16_385));
    parts.iter_mut().find(|part| part.0 == "OEBPS/nav.xhtml").unwrap().1 = many.into();
    let data = book(&parts);
    let mut meter = Meter::new(1 << 30);
    let open = Book::open(&data, &mut meter).unwrap();
    let error = open.headings(&mut meter).unwrap_err();
    assert_eq!(error, Error::Limit("the number of headings"));
}

/// Only what stands in the one order of reading is in it.
#[test]
fn the_order_of_reading_is_where_it_belongs() {
    let items = item("one", "text/one.xhtml", "") + &item("png", "images/a.png", "");
    let plain = "<spine><itemref idref='one'/></spine>";
    let of = |metadata: &str, more: &str, spine: &str| {
        chapters(&with_package(&package(metadata, &(items.clone() + more), spine)))
    };
    let wanted = of("", "", plain);
    assert_eq!(wanted.len(), 1);
    assert_eq!(of("<meta property='x'><itemref idref='png'/></meta>", "", plain), wanted);
    let foreign = "<x:y xmlns:x='urn:x'><itemref idref='png'/></x:y><spine><x:y xmlns:x='urn:x'><itemref idref='png'/></x:y><itemref idref='one'/></spine>";
    assert_eq!(of("", "", foreign), wanted);
    let two = package("", &items, &(plain.to_owned() + plain));
    assert!(matches!(error(&with_package(&two)), Error::Refused(_)));
    // One part may be listed twice, but not as two things.
    assert_eq!(of("", &item("again", "text/one.xhtml", ""), plain), wanted);
    let both = item("again", "text/one.xhtml", "").replace("application/xhtml+xml", "font/otf");
    let both = package("", &(items.clone() + &both), plain);
    assert!(matches!(error(&with_package(&both)), Error::Refused(_)));
    // Older names of chapters; one that has something else for who cannot show it is no chapter by such a name.
    for name in ["text/html", "text/x-oeb1-document", "application/xml"] {
        let old = items.replace("application/xhtml+xml", name);
        assert_eq!(chapters(&with_package(&package("", &old, plain))), wanted, "{name}");
        let other = old.replacen("media-type", "fallback='png' media-type", 1);
        assert_ne!(chapters(&with_package(&package("", &other, plain))), wanted, "{name}");
    }
}

/// Each piece of data says itself how it is encrypted: one that does not say it is not as the one before it.
#[test]
fn nothing_is_encrypted_as_something_else_is() {
    let mut parts = locked(IDPF, "OEBPS/a.otf");
    let list = &mut parts.last_mut().unwrap().1;
    // (Of a file that the package does not name nobody knows that it is no font.)
    let more = "<e:EncryptedData><e:CipherData><e:CipherReference URI=\"OEBPS/other\"/></e:CipherData></e:EncryptedData></encryption>";
    *list = String::from_utf8(list.clone()).unwrap().replace("</encryption>", more).into();
    parts.push(("OEBPS/other".into(), b"x".to_vec()));
    assert_eq!(error(&parts), Error::Locked);
}
