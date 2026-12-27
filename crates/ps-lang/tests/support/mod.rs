//! Pages as our own renderer draws them, and which squares of them are black.

use std::cell::RefCell;
use std::rc::Rc;

use mainsheet_pdf_interp::{Options, render_page};
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_ps_lang::{DOCUMENT_WORK, End, Machine, Progress, Setup};
use mainsheet_ps_page::{Paper, Sheet, Turn};
use mainsheet_raster::{Pixmap, Rgb};

/// Paper that can be looked at while the machine has it.
#[derive(Debug, Clone)]
pub(crate) struct Shared(pub(crate) Rc<RefCell<Vec<u8>>>, pub(crate) usize);

impl Paper for Shared {
    fn put(&mut self, bytes: &[u8]) -> bool {
        let fits = self.0.borrow().len() + bytes.len() <= self.1;
        if fits {
            self.0.borrow_mut().extend_from_slice(bytes);
        }
        fits
    }
    fn room(&self) -> u64 {
        u64::try_from(self.1 - self.0.borrow().len()).unwrap_or(0)
    }
    fn cut(&mut self, length: u64) {
        self.0.borrow_mut().truncate(usize::try_from(length).unwrap_or(0));
    }
}

#[expect(clippy::unwrap_used, reason = "a page that cannot be read fails the test")]
pub(crate) fn draw(bytes: &[u8]) -> Pixmap {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    let options = Options { dpi: 72.0, ..Options::default() };
    let rendered = render_page(&doc, pages.first().unwrap(), &options).unwrap();
    assert!(rendered.features.is_empty(), "{:?}", rendered.features);
    rendered.pixmap
}

/// A page of 100 by 100 points: that many pixels.
pub(crate) fn small() -> Setup {
    Setup { sheet: Sheet { area: [0.0, 0.0, 100.0, 100.0], turn: Turn::None }, is_fixed: false }
}

/// The pages of `program`, and how it ended.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
pub(crate) fn pages_of(program: impl AsRef<[u8]>, setup: Setup, room: usize) -> (Vec<Pixmap>, End) {
    let paper = Shared(Rc::default(), room);
    let seen = paper.clone();
    let mut machine =
        Machine::on_paper(program.as_ref(), DOCUMENT_WORK, setup, Box::new(paper)).unwrap();
    let mut pages = Vec::new();
    loop {
        // Small slices: a page may come at the end of any.
        match machine.run(1 << 12) {
            Progress::NotYet => {}
            Progress::Page(page) => {
                let bytes = seen.0.borrow();
                assert_eq!(u64::try_from(bytes.len()).unwrap(), page.length);
                let pixmap = draw(&bytes);
                let [left, bottom, right, top] = page.sheet.area;
                assert_eq!(f64::from(pixmap.width()), right - left);
                assert_eq!(f64::from(pixmap.height()), top - bottom);
                pages.push(pixmap);
            }
            Progress::End(end) => return (pages, end),
        }
    }
}

/// Room for far more than any page here takes.
pub(crate) const PLENTY: usize = 64 << 20;

/// Which of the squares of 20 points are black, by column and row from the lower left.
pub(crate) fn dark(page: &Pixmap) -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    for x in 0..page.width() / 20 {
        for y in 0..page.height() / 20 {
            if page.pixel(x * 20 + 10, page.height() - 1 - (y * 20 + 10)) == Some(Rgb::BLACK) {
                all.push((x, y));
            }
        }
    }
    all
}

/// `X Y s` paints a square of [`dark`].
pub(crate) const SQUARE: &str = "/s {20 mul exch 20 mul exch 20 20 rectfill} def ";

pub(crate) fn squares(program: &str) -> Vec<Vec<(u32, u32)>> {
    let (pages, end) = pages_of(format!("{SQUARE}{program}"), small(), PLENTY);
    assert_eq!(end, End::Finished, "{program}");
    pages.iter().map(dark).collect()
}
