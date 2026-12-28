//! Packages: which of them are one document, and which are refused for the whole file.

#![expect(clippy::unwrap_used, clippy::panic, reason = "tests: a failure is a panic")]

mod common;

use common::zips::{File, file, zip};
use common::{MS, Parts, page};
use mainsheet_xps_syntax::{Dialect, Error, Kind, Meter, Package, resolve};

/// The namespace of ECMA-388's dialect.
const OPEN: &str = "http://schemas.openxps.org/oxps/v1.0";

fn try_open(parts: &Parts) -> Result<(Dialect, usize), Error> {
    let data = parts.write();
    Package::open(&data, &mut Meter::new(1 << 30))
        .map(|package| (package.dialect(), package.pages().len()))
}

fn rule(parts: &Parts) -> &'static str {
    match try_open(parts) {
        Err(Error::Refused(rule)) => rule,
        other => panic!("not refused: {other:?}"),
    }
}

fn parts() -> Parts {
    Parts::new(MS, &[&page(""), &page("")])
}

fn changed(change: impl Fn(&mut Parts)) -> Parts {
    let mut parts = parts();
    change(&mut parts);
    parts
}

#[test]
fn a_document_of_either_dialect_opens() {
    assert_eq!(try_open(&parts()), Ok((Dialect::Microsoft, 2)));
    assert_eq!(try_open(&Parts::new(OPEN, &[""; 3])), Ok((Dialect::Open, 3)));
    // A document can be used without its last page, but not a page out of nowhere.
    let less = changed(|p| drop(p.others.pop())).write();
    let package = Package::open(&less, &mut Meter::new(1 << 30)).unwrap();
    assert!(package.page(0, &mut Meter::new(1 << 30)).is_ok());
    for number in [1, 2] {
        let error = package.page(number, &mut Meter::new(1 << 30)).unwrap_err();
        assert_eq!(error, Error::Missing("the page"));
    }
}

#[test]
fn other_files_are_no_documents() {
    assert_eq!(
        try_open(&changed(|p| p.relationships = p.relationships.replace("fixedrep", "rep"))),
        Err(Error::NotXps)
    );
    let plain = zip(&[file("mimetype", b"application/epub+zip")]);
    assert_eq!(Package::open(&plain, &mut Meter::new(1 << 30)).unwrap_err(), Error::NotXps);
    let no_start = zip(&[file("[Content_Types].xml", parts().types.as_bytes())]);
    assert_eq!(Package::open(&no_start, &mut Meter::new(1 << 30)).unwrap_err(), Error::NotXps);
    let pdf = Package::open(b"%PDF-1.7", &mut Meter::new(1 << 30)).unwrap_err();
    assert_eq!(pdf, Error::Zip(mainsheet_zip::Error::NotAZip));
}

#[test]
fn a_document_is_not_a_book_too() {
    let container = || file("META-INF/container.xml", b"<container/>");
    let both = try_open(&changed(|p| p.others.push(container())));
    assert_eq!(both, Err(Error::Refused("a package that is a book too")));
    // One that is only a book is none of ours, and that is another thing to say.
    let book = zip(&[file("mimetype", b"application/epub+zip"), container()]);
    assert_eq!(Package::open(&book, &mut Meter::new(1 << 30)).unwrap_err(), Error::NotXps);
}

#[test]
fn there_is_one_start_and_it_is_here() {
    let relationship = |id: &str, namespace: &str, more: &str| {
        format!(
            "<Relationship Id='{id}' Type='{namespace}/fixedrepresentation' Target='/s.fdseq' {more}/>"
        )
    };
    let with = |list: &str| {
        changed(|p| {
            p.relationships = format!(
                "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>{list}</Relationships>"
            );
        })
    };
    let first = relationship("a", MS, "");
    let two = "two documents in one file";
    assert_eq!(rule(&with(&format!("{first}{}", relationship("b", OPEN, "")))), two);
    assert_eq!(rule(&with(&format!("{first}{}", relationship("b", MS, "")))), two);
    let other = "<Relationship Id='a' Type='urn:b' Target='b'/>";
    assert_eq!(rule(&with(&format!("{first}{other}"))), "two relationships of one name");
    let missing = Err(Error::Missing("the start of the document"));
    assert_eq!(try_open(&with(&relationship("a", MS, "TargetMode='External'"))), missing);
    assert_eq!(try_open(&with(&first.replace("/s.", "/t."))), missing);
    assert_eq!(try_open(&with(&first.replace("/s.", "http://a/s."))), missing);
    assert!(try_open(&with(&relationship("a", MS, "TargetMode='Internal'"))).is_ok());
    assert!(try_open(&with(&first.replace("/s.", "s."))).is_ok());
    let lacks = "a list of the package that lacks something";
    assert_eq!(rule(&with(&first.replace("Id='a'", ""))), lacks);
    assert_eq!(rule(&with(&first.replace("Target='/s.fdseq'", ""))), lacks);
    let unknown = "something unknown in a list of the package";
    assert_eq!(rule(&with("<Other/>")), unknown);
    assert_eq!(rule(&with("text")), unknown);
    assert_eq!(rule(&with(&relationship("a", MS, "Other='1'"))), unknown);
    assert_eq!(
        rule(&with(&format!(
            "{first}<Relationship Id='b' Type='c' Target='d' TargetMode='Else'/>"
        ))),
        unknown
    );
    assert!(try_open(&with(&format!("\n {first}\t\r\n"))).is_ok());
    // These lists have one level, whatever is in the others.
    let nested = first.replace("/>", "><a/></Relationship>");
    assert!(matches!(try_open(&with(&nested)), Err(Error::Xml(_))));
    assert_eq!(rule(&with("<b:Relationship xmlns:b='urn:b'/>")), unknown);
    assert_eq!(rule(&with(&relationship("a", MS, "b:c='1' xmlns:b='urn:b'"))), unknown);
    assert_eq!(rule(&with(&relationship("a", MS, "b:c='1'"))), unknown);
}

#[test]
fn types_say_what_a_part_is() {
    let add =
        |more: &str| changed(|p| p.types = p.types.replace("</Types>", &format!("{more}</Types>")));
    let twice = "two types for one part, or one extension";
    assert_eq!(rule(&add("<Default Extension='FPAGE' ContentType='a/b'/>")), twice);
    let name = |name: &str| format!("<Override PartName='{name}' ContentType='image/PNG'/>");
    assert_eq!(rule(&add(&format!("{}{}", name("/d/p/2.fpage"), name("/D/p/2.fpage")))), twice);
    assert_eq!(rule(&add(&format!("{}{}", name("/x%41"), name("/xa")))), twice);
    assert_eq!(rule(&add(&name("/a/../../b"))), "a type for what is no part");
    let unknown = "something unknown in a list of the package";
    assert_eq!(rule(&add("<Other Extension='a' ContentType='a/b'/>")), unknown);
    assert_eq!(rule(&add("<Default Extension='a' ContentType='a/b' Other='c'/>")), unknown);
    // The type of a part by its own name goes before that of its extension.
    let data = add(&name("/d/p/2.fpage")).write();
    let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
    let kind = |name: &str| package.kind(package.find(name).unwrap());
    assert_eq!((kind("d/p/1.fpage"), kind("D/P/2.FPAGE")), (Kind::Page, Kind::Png));
    let error = package.page(1, &mut Meter::new(1 << 30)).unwrap_err();
    assert_eq!(error, Error::Refused("a part that is not of the type it has to be"));
    assert_eq!(rule(&add(&name("/d/1.fdoc"))), "a part that is not of the type it has to be");
    assert_eq!(rule(&add(&name("/s.fdseq"))), "a part that is not of the type it has to be");
}

#[test]
fn pages_and_documents_are_listed_once() {
    let twice = "a page or a document that is listed twice";
    let again = changed(|p| p.document = p.document.replace("p/2.fpage", "P/1.fpage"));
    assert_eq!(rule(&again), twice);
    let reference = "<DocumentReference Source='/d/1.fdoc'/>";
    let documents = changed(|p| p.sequence = p.sequence.replace(reference, &reference.repeat(2)));
    assert_eq!(rule(&documents), twice);
    // Also if nothing of it can be shown.
    let mut empty = Parts::new(MS, &[]);
    empty.document =
        format!("<FixedDocument xmlns='{MS}'><PageContent Source='x'/></FixedDocument>");
    empty.sequence = empty.sequence.replace(reference, &reference.repeat(2));
    assert_eq!(rule(&empty), twice);
    let gone = changed(|p| p.sequence = p.sequence.replace("1.fdoc", "2.fdoc"));
    assert_eq!(try_open(&gone), Err(Error::Missing("a document of the sequence")));
    let empty = changed(|p| p.document = format!("<FixedDocument xmlns='{MS}'/>"));
    assert_eq!(rule(&empty), "an element that lacks something");
    let targets =
        "<PageContent.LinkTargets><LinkTarget Name='a'/></PageContent.LinkTargets></PageContent>";
    let linked = changed(|p| p.document = p.document.replacen("/>", &format!(">{targets}"), 1));
    assert_eq!(try_open(&linked), Ok((Dialect::Microsoft, 2)));
}

#[test]
fn a_part_may_come_in_pieces() {
    let whole = page("<Path Name='a'/>");
    let (first, rest) = whole.split_at(40);
    let (second, third) = rest.split_at(50);
    let pieces = |names: &[(&str, &str)]| {
        let mut parts = Parts::new(MS, &[""]);
        parts.others = names
            .iter()
            .map(|(name, text)| file(&format!("d/p/1.fpage/{name}"), text.as_bytes()))
            .collect();
        parts
    };
    let good = pieces(&[("[2].last.piece", third), ("[0].piece", first), ("[1].PIECE", second)]);
    let data = good.write();
    let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
    assert!(package.page(0, &mut Meter::new(1 << 30)).is_ok());
    let part = package.find("d/p/1.fpage").unwrap();
    assert_eq!(
        package.read(part, whole.len(), &mut Meter::new(1 << 30)).unwrap(),
        whole.as_bytes()
    );
    let limit = Err(Error::Zip(mainsheet_zip::Error::Limit("the size of an entry")));
    assert_eq!(package.read(part, whole.len() - 1, &mut Meter::new(1 << 30)), limit);
    // More than ten: in the order of their numbers, and not of their names.
    let many: Vec<(String, &str)> = whole
        .char_indices()
        .map(|(i, _)| {
            (
                format!("[{i}]{}.piece", if i + 1 == whole.len() { ".last" } else { "" }),
                whole.get(i..=i).unwrap(),
            )
        })
        .collect();
    let many: Vec<_> = many.iter().map(|(name, text)| (name.as_str(), *text)).collect();
    let data = pieces(&many).write();
    let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
    assert!(package.page(0, &mut Meter::new(1 << 30)).is_ok());
    let all = "a part whose pieces are not all there, each once";
    for names in [
        &["[0].piece"][..],
        &["[1].last.piece"],
        &["[0].piece", "[2].last.piece"],
        &["[0].piece", "[1].piece"],
        &["[0].last.piece", "[1].last.piece"],
        &["[0].last.piece", "[1].piece"],
        &["[0].piece", "[0].last.piece"],
    ] {
        let names: Vec<_> = names.iter().map(|name| (*name, "")).collect();
        assert_eq!(rule(&pieces(&names)), all, "{names:?}");
    }
    // Their part has one name, letter by letter.
    let mut two = pieces(&[("[0].piece", "")]);
    two.others.push(file("d/p/1.FPAGE/[1].last.piece", b""));
    assert_eq!(rule(&two), all);
    let number = "a piece of a part without its number";
    for name in [
        "[].piece",
        "[00].last.piece",
        "[01].piece",
        "[a].piece",
        "[-1].piece",
        "[0.piece",
        "[0].first.piece",
        "[4294967296].piece",
    ] {
        assert_eq!(rule(&pieces(&[(name, "")])), number, "{name}");
    }
    // A part beside its own pieces, or in them.
    let mut both = pieces(&[("[0].last.piece", "")]);
    both.others.push(File { name: b"D/p/1.fpage/x".to_vec(), ..file("a", b"") });
    let error =
        Err(Error::Zip(mainsheet_zip::Error::Refused("a name that is a file's and a folder's")));
    assert_eq!(try_open(&both), error);
}

#[test]
fn references_come_to_one_form() {
    let to = |base: &str, reference: &str| resolve(base, reference).unwrap();
    for (base, reference, wanted) in [
        ("d/p/1.fpage", "a.png", "d/p/a.png"),
        ("d/p/1.fpage", "/a.png", "a.png"),
        ("d/p/1.fpage", "../../a.png", "a.png"),
        ("d/p/1.fpage", "./x/../a.png", "d/p/a.png"),
        ("d/p/1.fpage", "a%20b.png#3", "d/p/a b.png"),
        ("1.fpage", "é/%C3%a9", "%c3%a9/%c3%a9"),
        ("1.fpage", "%41:b", "A:b"),
        ("1.fpage", "a/b:c", "a/b:c"),
        ("1.fpage", "1a:b", "1a:b"),
        ("1.fpage", "a_b:c", "a_b:c"),
    ] {
        assert_eq!(to(base, reference).as_deref(), Some(wanted), "{reference}");
    }
    for reference in [
        "",
        "#a",
        "/",
        "a/",
        "a//b",
        "//host/a",
        "http://a/b",
        "file:a",
        "a+b-c.d:e",
        "..",
        "../..",
        "../../a",
        "a/..",
        "a/.",
        "a%2Fb",
        "a%5Cb",
        "a\\b",
        "a%25",
        "a%",
        "a%4",
        "a%zz",
        "a%00",
        "a?b",
        "a\nb",
        "a%7F",
    ] {
        assert_eq!(to("d/1.fpage", reference), None, "{reference:?}");
    }
}

#[test]
fn whatever_is_allowed_no_more_is_used() {
    let data = parts().write();
    let mut whole = Meter::new(1 << 30);
    let package = Package::open(&data, &mut whole).unwrap();
    let opened = whole.used();
    package.page(0, &mut whole).unwrap();
    for work in (0..opened).step_by(37) {
        let mut meter = Meter::new(work);
        assert_eq!(Package::open(&data, &mut meter).unwrap_err(), Error::WorkLimit, "{work}");
        assert_eq!(meter.used(), work);
    }
    for work in (0..whole.used() - opened).step_by(37) {
        assert_eq!(package.page(0, &mut Meter::new(work)).unwrap_err(), Error::WorkLimit, "{work}");
    }
}

#[test]
fn every_type_that_is_read_is_known() {
    for (name, wanted) in [
        ("application/vnd.ms-package.xps-resourcedictionary+xml", Kind::Dictionary),
        ("application/vnd.ms-opentype", Kind::Font),
        ("application/vnd.ms-package.obfuscated-opentype", Kind::ScrambledFont),
        ("image/jpeg", Kind::Jpeg),
        ("Image/PNG", Kind::Png),
        ("image/tiff", Kind::Tiff),
        ("image/vnd.ms-photo", Kind::JpegXr),
        ("application/vnd.ms-color.iccprofile", Kind::Profile),
        ("image/gif", Kind::Other),
        (&"x".repeat(101), Kind::Other),
        ("", Kind::Other),
    ] {
        let mut parts = parts();
        parts.types = parts.types.replace("image/png", name);
        parts.others.push(file("a.PNG", b""));
        parts.others.push(file("b", b""));
        let data = parts.write();
        let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
        assert_eq!(package.kind(package.find("a.png").unwrap()), wanted, "{name}");
        assert_eq!(package.kind(package.find("b").unwrap()), Kind::Other);
    }
}

#[test]
fn a_page_may_have_a_space_in_its_name() {
    // Written either way in the package, and in the reference.
    for name in ["d/p/a b.fpage", "d/p/a%20b.fpage"] {
        for source in ["p/a b.fpage", "p/a%20b.fpage"] {
            let mut parts = Parts::new(MS, &[]);
            parts.document = format!(
                "<FixedDocument xmlns='{MS}'><PageContent Source='{source}'/></FixedDocument>"
            );
            parts.others.push(file(name, page("").as_bytes()));
            let data = parts.write();
            let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
            assert!(package.page(0, &mut Meter::new(1 << 30)).is_ok(), "{name} {source}");
        }
    }
}
