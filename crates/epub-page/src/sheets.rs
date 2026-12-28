//! The style sheets of a chapter, in the order in which they count.

use crate::{Error, push};
use mainsheet_css::{FontFace, Meter, Px, Rules, Sheet, is_for_page};
use mainsheet_epub_syntax::{Book, Kind, Node, PartId, Tree};
use std::collections::BTreeMap;

/// How often a sheet may be named, by the chapter and by sheets. The most seen is 4.
const MAX_SHEETS: usize = 64;
/// The most bytes of all together. The most seen is 76 KB.
const MAX_BYTES: usize = 4 << 20;

/// Where the addresses in a sheet begin: a sheet's number is its place here.
pub(crate) struct Sheets {
    pub(crate) rules: Rules,
    pub(crate) fonts: Vec<FontFace>,
    pub(crate) parts: Vec<PartId>,
}

/// One that was found: a part, or the text in an element `style`.
enum Found {
    Part(PartId),
    Text(Sheet),
}

struct Search<'b, 'a> {
    book: &'b Book<'a>,
    chapter: PartId,
    page: (f64, f64),
    /// Each part once, whoever names it.
    read: BTreeMap<PartId, Sheet>,
    /// In the order in which they count; one that is named twice stands here twice.
    order: Vec<Found>,
    named: usize,
    bytes: usize,
}

/// All sheets of a chapter, behind the rules that count without any.
pub(crate) fn sheets(
    book: &Book<'_>,
    chapter: PartId,
    tree: &Tree,
    (own, page): (&Rules, (Px, Px)),
    meter: &mut Meter,
) -> Result<Sheets, Error> {
    let page = (page.0.pixels(), page.1.pixels());
    let mut search = Search {
        book,
        chapter,
        page,
        read: BTreeMap::new(),
        order: Vec::new(),
        named: 0,
        bytes: 0,
    };
    search.chapter(tree, meter)?;
    let Search { mut read, mut order, .. } = search;
    // A sheet that is named more than once counts where it stands last: so the others of it go, looked for from behind.
    let mut last = Vec::new();
    while let Some(found) = order.pop() {
        match found {
            Found::Text(sheet) => push(&mut last, (chapter, sheet))?,
            Found::Part(part) => {
                if let Some(sheet) = read.remove(&part) {
                    push(&mut last, (part, sheet))?;
                }
            }
        }
    }
    let mut all = Sheets { rules: own.clone(), fonts: Vec::new(), parts: Vec::new() };
    for (part, sheet) in last.into_iter().rev() {
        let number = u32::try_from(all.parts.len()).map_err(|_e| Error::Limit("style sheets"))?;
        push(&mut all.parts, part)?;
        for font in &sheet.fonts {
            if let Some(font) = FontFace::read(font, number)? {
                push(&mut all.fonts, font)?;
            }
        }
        all.rules.add(sheet, number)?;
    }
    Ok(all)
}

impl Search<'_, '_> {
    /// Those that the chapter names or has, in its order.
    fn chapter(&mut self, tree: &Tree, meter: &mut Meter) -> Result<(), Error> {
        for node in tree.nodes() {
            let Some(Node::Element(_, name)) = tree.get(node) else { continue };
            let said = |name: &str| tree.attribute(node, name).unwrap_or_default();
            if !matches!(name, "link" | "style") || !is_for_page(said("media"), self.page) {
                continue;
            }
            if name == "style" {
                let mut text = String::new();
                for child in tree.children(node) {
                    if let Some(Node::Text(part)) = tree.get(child) {
                        text.try_reserve(part.len()).map_err(|_e| Error::OutOfMemory)?;
                        text.push_str(part);
                    }
                }
                self.count(text.len())?;
                let sheet = Sheet::read(&text, self.page, meter)?;
                self.imports(self.chapter, &sheet, &mut Vec::new(), meter)?;
                push(&mut self.order, Found::Text(sheet))?;
                continue;
            }
            let has = |word: &str| {
                said("rel").split_ascii_whitespace().any(|rel| rel.eq_ignore_ascii_case(word))
            };
            if has("stylesheet") && !has("alternate") {
                self.part(self.chapter, said("href"), &mut Vec::new(), meter)?;
            }
        }
        Ok(())
    }

    /// Counts one that is named, and its bytes.
    fn count(&mut self, bytes: usize) -> Result<(), Error> {
        self.named = self.named.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.named > MAX_SHEETS {
            return Err(Error::Limit("the number of style sheets"));
        }
        if self.bytes > MAX_BYTES {
            return Err(Error::Limit("the size of all style sheets"));
        }
        Ok(())
    }

    /// The sheet at an address, behind those that it names; nothing if the book has none there. `open` are those that name
    /// this one: none counts within itself.
    fn part(
        &mut self,
        from: PartId,
        address: &str,
        open: &mut Vec<PartId>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let Some((part, _)) = self.book.follow(from, address).map_err(Error::Part)? else {
            return Ok(());
        };
        // (What a book says that a sheet is, is wrong at times. What is surely another thing is none.)
        let may_be = matches!(self.book.kind(part), Kind::Style | Kind::Other);
        if !may_be || open.contains(&part) {
            return Ok(());
        }
        self.count(0)?;
        // It is out of the way while those that it names are looked for, and then goes back.
        let sheet = if let Some(sheet) = self.read.remove(&part) {
            sheet
        } else {
            let data = self.book.read(part, MAX_BYTES, meter).map_err(Error::Part)?;
            self.bytes = self.bytes.saturating_add(data.len());
            if self.bytes > MAX_BYTES {
                return Err(Error::Limit("the size of all style sheets"));
            }
            Sheet::read(&String::from_utf8_lossy(&data), self.page, meter)?
        };
        push(open, part)?;
        self.imports(part, &sheet, open, meter)?;
        open.pop();
        self.read.insert(part, sheet);
        push(&mut self.order, Found::Part(part))
    }

    fn imports(
        &mut self,
        from: PartId,
        sheet: &Sheet,
        open: &mut Vec<PartId>,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        for import in &sheet.imports {
            self.part(from, &import.address, open, meter)?;
        }
        Ok(())
    }
}
