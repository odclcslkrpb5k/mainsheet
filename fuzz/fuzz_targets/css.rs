//! Style sheets: the input is a sheet, and behind zero bytes what a `style` attribute says, a list of media, and a tree, a byte
//! for each element. All of it is read, and each element gets its style. Never a panic, and never more work than allowed.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_css::{
    Base, Element, Em, FontFace, Meter, Place, Pseudo, Px, Rules, Sheet, Style, Styler, Walk,
    is_for_page,
};

/// The work allowed for all of it.
const ALLOWED: u64 = 1 << 25;
/// A page in CSS pixels.
const PAGE: (f64, f64) = (432.0, 720.0);

/// An element made of a byte: two bits for its name, three for its classes, one for an address; its place is by its number.
struct Made(u8, u32);

impl Element for Made {
    fn tag(&self) -> &str {
        ["p", "a", "q", "table"][usize::from(self.0 & 3)]
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        match name {
            "class" => {
                Some(["", "x", "y", "x y", "x x", " z", "a", "b"][usize::from(self.0 >> 2 & 7)])
            }
            "href" | "epub:type" => (self.0 & 32 != 0).then_some("note x"),
            "id" => (self.1 == 3).then_some("i"),
            _ => None,
        }
    }
    fn place(&self) -> Place {
        let at = self.1 % 7 + 1;
        Place { at, of: 7, at_of_name: at.div_ceil(2), of_name: 4 }
    }
    fn is_empty(&self) -> bool {
        self.1 % 5 == 0
    }
    fn language(&self) -> &str {
        "en-GB"
    }
}

thread_local! {
    /// They are the same each time.
    static OWN: Rules = Rules::new(&mut Meter::new(ALLOWED)).unwrap();
}

fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(4, |byte| *byte == 0);
    let mut next = || parts.next().unwrap_or_default();
    let (sheet, own) = (String::from_utf8_lossy(next()), String::from_utf8_lossy(next()));
    let (media, tree) = (String::from_utf8_lossy(next()), next());
    is_for_page(&media, PAGE);
    let mut meter = Meter::new(ALLOWED);
    let mut rules = OWN.with(Clone::clone);
    let Ok(sheet) = Sheet::read(&sheet, PAGE, &mut meter) else { return };
    for font in &sheet.fonts {
        if let Some(font) = FontFace::read(font, 1).unwrap() {
            assert!(!font.files.is_empty() && !font.family.is_empty(), "a font without a file");
        }
    }
    if rules.add(sheet, 1).is_err() {
        return;
    }
    let Ok(own) = Sheet::attribute(&own, 2, &mut meter) else { return };
    let mut styler =
        Styler::new(Base { letters: Px::new(16.0), page: (Px::new(PAGE.0), Px::new(PAGE.1)) });
    let mut walk = Walk::new(&rules).unwrap();
    let mut open: Vec<Style> = vec![styler.first().clone()];
    for (at, byte) in [0].iter().chain(tree).enumerate() {
        // The two highest bits say how many are left first; the root never is.
        for _ in 0..usize::from(byte >> 6).min(open.len().saturating_sub(2)) {
            walk.leave();
            open.pop();
        }
        let Ok(mut found) = walk.enter(&Made(*byte, at as u32), &mut meter) else { return };
        rules.sort(&mut found);
        let sets = rules.sets(&found, None, &[], &own);
        let Ok(style) = styler.style(open.last().unwrap(), sets, &mut meter) else { return };
        let most = Px::MOST.pixels();
        for size in [
            style.font_size.pixels(),
            style.border_top_width.pixels(),
            style.letter_spacing.pixels(),
        ] {
            assert!(size.abs() <= most, "a length without end");
        }
        assert!(style.font_size >= Em::default() && style.border_left_width >= Px::default());
        for pseudo in [Pseudo::Before, Pseudo::After, Pseudo::FirstLine, Pseudo::FirstLetter] {
            let sets = rules.sets(&found, Some(pseudo), &[], &[]);
            if styler.style(&style, sets, &mut meter).is_err() {
                return;
            }
        }
        if at == 0 {
            styler.set_root(&style);
        }
        open.push(style);
    }
});
