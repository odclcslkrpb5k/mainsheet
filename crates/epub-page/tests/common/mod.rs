//! Books of one chapter, and what is made of it.

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../../epub-syntax/tests/common/mod.rs"]
pub(crate) mod books;

use books::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_css::{Base, Meter, Px, Rules};
use mainsheet_epub_page::{Error, Styled};
use mainsheet_epub_syntax::{Book, MAX_CHAPTER, Tree};

/// Letters of 16 pixels, on a page of four and a half inches by seven and a half.
pub(crate) const BASE: Base =
    Base { letters: Px::from_whole(16), page: (Px::from_whole(432), Px::from_whole(720)) };

/// A book of one chapter, whose head and body these are, with sheets under their names.
pub(crate) fn parts(head: &str, body: &str, sheets: &[(&str, &str)]) -> Parts {
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head>{head}</head><body>{body}</body></html>"
    );
    let mut items = item("c", "c.xhtml", "");
    let mut parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
    ];
    for (i, (name, text)) in sheets.iter().enumerate() {
        items += &item(&format!("s{i}"), name, "");
        parts.push((format!("OEBPS/{name}"), (*text).into()));
    }
    let package = package("", &items, "<spine><itemref idref=\"c\"/></spine>");
    parts.insert(1, (PACKAGE.into(), package.into()));
    parts
}

#[expect(clippy::unwrap_in_result, reason = "a book that is made wrong is a failure")]
pub(crate) fn styled_with(parts: &Parts, meter: &mut Meter) -> Result<(Tree, Styled), Error> {
    let data = book(parts);
    let mut plenty = Meter::new(1 << 40);
    let book = Book::open(&data, &mut plenty).unwrap();
    let chapter = book.chapters()[0].part.unwrap();
    let tree =
        Tree::read(&book.read(chapter, MAX_CHAPTER, &mut plenty).unwrap(), &mut plenty).unwrap();
    let own = Rules::new(&mut plenty).unwrap();
    let styled = Styled::new((&book, chapter), &tree, (&own, BASE), meter)?;
    Ok((tree, styled))
}

pub(crate) fn styled(head: &str, body: &str, sheets: &[(&str, &str)]) -> (Tree, Styled) {
    styled_with(&parts(head, body, sheets), &mut Meter::new(1 << 32)).unwrap()
}
