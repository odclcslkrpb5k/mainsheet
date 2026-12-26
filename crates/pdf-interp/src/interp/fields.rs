//! The looks of free text that brings none, and of form fields that bring none, or whose document asks for new ones (`/NeedAppearances`,
//! ISO 32000-2 §12.7.4.3): box, border, and what the field holds, as `PDFium` draws them. Nothing is filled
//! in here, and nothing a field may do is done.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use mainsheet_pdf_syntax::{Content, Dict, Name, Object};
use mainsheet_raster::Exhausted;

use super::Interp;
use super::annots::{Bounds, rectangle};
use super::looks::{Look, colour, put, square, state};
use super::number_array;
use super::setting::{Piece, Set, Side, Way, set};
use crate::features::Feature;
use crate::fonts::LoadedFont;

// Field flags (§12.7.5, tables 229, 231 and 233).
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;
const COMBO: i64 = 1 << 17;
const SEVERAL_LINES: i64 = 1 << 12;
const PASSWORD: i64 = 1 << 13;
const COMB: i64 = 1 << 24;

/// Letters of a value that are set, at most: some pages full. What a longer one shows is cut off.
const MAX_LETTERS: usize = 20_000;
/// Lines between the cells of a comb that are drawn, at most: more than fit on a page.
const MAX_LINES: u32 = 1000;
/// Items of a list that are looked at, at most, for one that shows.
const MAX_ITEMS: usize = 10_000;
/// The size of a list's text where none is stated, in points.
const LIST_SIZE: f64 = 12.0;
/// The room a combo box keeps free for its button, in points. The button itself is not drawn: there is
/// nothing to press.
const COMBO_BUTTON: f64 = 13.0;
/// What setting one letter costs: reading it, finding its code and width, and trying it in every size.
const LETTER_COST: u64 = 64;
/// What finding one text costs, however short.
const TEXT_COST: u64 = 256;

/// The colours a chosen item of a list has: its bar, and its letters.
const CHOSEN_BAR: &str = "0 0.2 0.443 rg";
const CHOSEN_TEXT: &str = "1 g";

/// Letters that a field's font lacks and that are looked for elsewhere, at most: as many as have a code.
const LETTERS_LACKING: usize = 255;

/// The names of a look's two fonts: the field's own, and Helvetica for what that lacks.
const OWN: &[u8] = b"F";
const USUAL: &[u8] = b"H";

/// How the text of a field looks (`/DA`, §12.7.4.3).
struct Appearance {
    font: Vec<u8>,
    /// `None` for what fits.
    size: Option<f64>,
    colour: String,
}

/// The codes of a font for letters, and how wide each is in parts of its size.
type Codes = BTreeMap<char, (u8, f64)>;

/// A font as text is set in it: the letters it has, and how far they reach below and above the line.
struct Letters {
    codes: Codes,
    reach: (f64, f64),
}

impl Letters {
    /// `described`: the document says how high the font's letters are.
    fn of(font: &LoadedFont, described: bool) -> Self {
        let mut codes = Codes::new();
        let mut reach = (0.0, 0.0);
        if let Some(meaning) = &font.meaning {
            let own = font.stand_in_reach().filter(|_| !described);
            reach = own.unwrap_or(meaning.reach);
            for code in (0..=u8::MAX).filter(|code| font.shows(u32::from(*code))) {
                if let [letter] = font.letters(meaning, u32::from(code))[..] {
                    codes.entry(letter).or_insert((code, font.width(u32::from(code)) / 1000.0));
                }
            }
        }
        Self { codes, reach }
    }
}

/// The two fonts of a look, and what its resources have to say of them.
struct Fonts {
    own: Letters,
    usual: Codes,
    resources: Object,
}

impl Fonts {
    /// Whether neither font has a letter of `text`.
    fn lacks(&self, text: &str) -> bool {
        text.chars().any(|letter| !letter.is_control() && self.find(letter).is_none())
    }

    /// The letters of `text` that one of the fonts has, with their widths.
    fn pieces(&self, text: &str) -> Vec<Piece> {
        let known = |letter: char| {
            let found = self.find(letter);
            // The end of a line is no letter.
            (found.is_some() || letter == '\n')
                .then(|| Piece { letter, width: found.map_or(0.0, |(_, _, width)| width) })
        };
        text.chars().filter_map(known).collect()
    }

    fn find(&self, letter: char) -> Option<(&'static [u8], u8, f64)> {
        [(OWN, &self.own.codes), (USUAL, &self.usual)]
            .into_iter()
            .find_map(|(name, codes)| codes.get(&letter).map(|(code, width)| (name, *code, *width)))
    }

    /// Writes `pieces` as they are `set`, from the upper left corner `(left, top)`.
    fn write(&self, content: &mut String, pieces: &[Piece], set: &Set, (left, top): (f64, f64)) {
        for run in &set.runs {
            let (x, y) = (left + run.x, top + run.y);
            put(content, format_args!("1 0 0 1 {x} {y} Tm "));
            let mut open: Option<&[u8]> = None;
            for piece in pieces.get(run.letters.clone()).unwrap_or_default() {
                let Some((font, code, _)) = self.find(piece.letter) else { continue };
                if open != Some(font) {
                    content.push_str(if open.is_some() { "> Tj " } else { "" });
                    let name = String::from_utf8_lossy(font);
                    put(content, format_args!("/{name} {} Tf <", set.size));
                    open = Some(font);
                }
                let _ignored = write!(content, "{code:02x}");
            }
            content.push_str(if open.is_some() { "> Tj " } else { "" });
        }
    }
}

/// Where text stands between the top and the bottom of its room.
#[derive(Debug, Clone, Copy)]
enum Place {
    Top,
    Middle,
}

/// How a field's border is drawn (§12.5.4).
struct Border {
    style: u8,
    width: f64,
    dash: [f64; 2],
}

impl Interp<'_, '_, '_> {
    /// The look of the form field `dict`; `None` where there is nothing to see.
    pub(super) fn field_look(&mut self, dict: &Dict) -> Result<Option<Look>, Exhausted> {
        let Some(bounds) = rectangle(self.doc, dict) else { return Ok(None) };
        let get = |dict: &Dict, key: &[u8]| self.doc.resolve(dict.get(key)?).ok();
        let marks = get(dict, b"MK");
        let marks = marks.as_ref().and_then(Object::as_dict);
        let paint = |key: &[u8]| number_array(&get(marks?, key)?);
        let (ground, line) = (paint(b"BG"), paint(b"BC"));
        let turn = marks.and_then(|m| get(m, b"R")).and_then(|r| r.as_int()).unwrap_or(0);
        let caption = marks.and_then(|m| get(m, b"CA"));
        let border = self.border(dict);

        let (place, [width, height]) = turned(bounds, turn);
        let whole = [0.0, 0.0, width, height];
        let mut content = String::new();
        if let Some(colour) = ground.and_then(|c| colour(&c, false)) {
            put(&mut content, format_args!("{colour} "));
            square(&mut content, whole);
            content.push_str("f ");
        }
        frame(&mut content, whole, &border, line.as_deref());
        let inset = border.width;
        let room = [inset, inset, width - inset, height - inset];
        let sound = room.iter().all(|v| v.is_finite()) && room[0] < room[2] && room[1] < room[3];

        let flags = self.field_entry(dict, b"Ff").and_then(|f| f.as_int()).unwrap_or(0);
        let kind = self.field_entry(dict, b"FT");
        let is_text = kind.as_ref().and_then(Object::as_name) == Some(b"Tx");
        if let Some(cells) = self.cells(dict, flags).filter(|_| is_text && inset > 0.0) {
            // Lines between the cells of a comb, as its border.
            if let Some(colour) = line.as_deref().and_then(|c| colour(c, true)) {
                put(&mut content, format_args!("q {colour} {inset} w "));
                let [x0, y0, x1, y1] = room;
                for i in 1..cells.min(MAX_LINES) {
                    let x = x0 + (x1 - x0) / f64::from(cells) * f64::from(i);
                    put(&mut content, format_args!("{x} {y0} m {x} {y1} l "));
                }
                content.push_str("S Q ");
            }
        }
        let mut resources = Object::Null;
        if sound {
            let written = match kind.as_ref().and_then(Object::as_name) {
                Some(b"Tx") => self.text_look(dict, flags, room)?,
                Some(b"Ch") if flags & COMBO != 0 => self.combo_look(dict, room)?,
                Some(b"Ch") => self.list_look(dict, room)?,
                Some(b"Btn") => self.button_look(dict, flags, caption.as_ref(), room)?,
                _ => None,
            };
            if let Some((text, fonts)) = written {
                let [x0, y0, x1, y1] = room;
                put(
                    &mut content,
                    format_args!("q {x0} {y0} {} {} re W n {text}Q ", x1 - x0, y1 - y0),
                );
                resources = fonts;
            }
        }
        let look = Look { content: format!("{place} {content}"), bounds, resources };
        Ok((!content.is_empty()).then_some(look))
    }

    /// The look of the free text `dict`: a box in its colour, with a line around, and in it what it says, in
    /// as many lines as that takes.
    pub(super) fn free_text_look(&mut self, dict: &Dict) -> Result<Option<Look>, Exhausted> {
        let Some(bounds) = rectangle(self.doc, dict) else { return Ok(None) };
        let get = |key: &[u8]| self.doc.resolve(dict.get(key)?).ok();
        let ground = get(b"C").as_ref().and_then(number_array).and_then(|c| colour(&c, false));
        let text = self.said(dict.get(b"Contents"))?;
        let mut border = self.border(dict);
        if let Some(Object::Array(old)) = get(b"Border").filter(|_| dict.get(b"BS").is_none()) {
            let width =
                old.get(2).and_then(|w| self.doc.resolve(w).ok()).and_then(|w| w.as_number());
            border.width = width.unwrap_or(border.width);
        }
        let line = self.text_appearance(dict)?.colour;
        let [x0, y0, x1, y1] = bounds;
        let inset = border.width / 2.0;
        let mut content = "/GS gs ".to_owned();
        if let Some(ground) = ground {
            put(&mut content, format_args!("{ground} "));
            square(&mut content, [x0 + inset, y0 + inset, x1 - inset, y1 - inset]);
            content.push_str("f ");
        }
        if border.width > 0.0 {
            put(&mut content, format_args!("{line} "));
            square(&mut content, bounds);
            let inset = border.width;
            square(&mut content, [x0 + inset, y0 + inset, x1 - inset, y1 - inset]);
            content.push_str("f* ");
        }
        let inset = border.width;
        let room = [x0 + inset, y0 + inset, x1 - inset, y1 - inset];
        let mut resources = Dict(vec![state(self.doc, dict, b"Normal")]);
        if room[0] < room[2] && room[1] < room[3] {
            let way = Way { side: self.side(dict), lines: true, ..plain(room) };
            if let Some((text, Object::Dict(fonts))) =
                self.one_text(dict, &text, room, way, Place::Top)?
            {
                let [x0, y0, x1, y1] = room;
                put(&mut content, format_args!("{x0} {y0} {} {} re W n {text}", x1 - x0, y1 - y0));
                resources.0.extend(fonts.0);
            }
        }
        Ok(Some(Look { content, bounds, resources: Object::Dict(resources) }))
    }

    /// The side that text keeps to (`/Q`).
    fn side(&self, dict: &Dict) -> Side {
        match self.field_entry(dict, b"Q").and_then(|q| q.as_int()) {
            Some(1) => Side::Middle,
            Some(2) => Side::Right,
            _ => Side::Left,
        }
    }

    /// A text field's value.
    fn text_look(
        &mut self,
        dict: &Dict,
        flags: i64,
        room: Bounds,
    ) -> Result<Option<(String, Object)>, Exhausted> {
        let mut text = self.value(dict)?;
        let longest = self.longest(dict);
        if let Some(longest) = longest.and_then(|m| usize::try_from(m).ok()) {
            text = text.chars().take(longest).collect();
        }
        if flags & PASSWORD != 0 {
            text = "*".repeat(text.chars().count());
        }
        let side = self.side(dict);
        let lines = flags & SEVERAL_LINES != 0;
        let cells = self.cells(dict, flags);
        let place = if lines { Place::Top } else { Place::Middle };
        self.one_text(dict, &text, room, Way { side, lines, cells, ..plain(room) }, place)
    }

    /// How many letters a text field may hold, if that is limited.
    fn longest(&self, dict: &Dict) -> Option<u32> {
        let longest = self.field_entry(dict, b"MaxLen")?.as_int()?;
        u32::try_from(longest).ok().filter(|m| *m > 0)
    }

    /// How many cells a text field is divided in, if it is a comb.
    fn cells(&self, dict: &Dict, flags: i64) -> Option<u32> {
        self.longest(dict).filter(|_| flags & COMB != 0)
    }

    /// What a combo box has chosen.
    fn combo_look(
        &mut self,
        dict: &Dict,
        [x0, y0, x1, y1]: Bounds,
    ) -> Result<Option<(String, Object)>, Exhausted> {
        let value = self.value(dict)?;
        let items = self.items(dict)?;
        // Of several of one name, the one that is numbered, or else the first.
        let number = match self.field_entry(dict, b"I") {
            Some(Object::Array(numbers)) => numbers.first().and_then(Object::as_int),
            _ => None,
        };
        let numbered = number.and_then(|n| items.get(usize::try_from(n).ok()?));
        let numbered = numbered.filter(|(name, _)| *name == value);
        let named = || items.iter().find(|(name, _)| *name == value);
        let text = numbered.or_else(named).map_or(value.as_str(), |(_, shown)| shown);
        let room = [x0, y0, (x1 - COMBO_BUTTON).max(x0), y1];
        self.one_text(dict, text, room, plain(room), Place::Middle)
    }

    /// A list, from the first item that shows, with a bar behind what is chosen.
    fn list_look(
        &mut self,
        dict: &Dict,
        room: Bounds,
    ) -> Result<Option<(String, Object)>, Exhausted> {
        let items = self.items(dict)?;
        let first = self.field_entry(dict, b"TI").and_then(|t| t.as_int()).unwrap_or(0);
        let first = usize::try_from(first).unwrap_or(0);
        let numbers: Option<Vec<i64>> = match self.field_entry(dict, b"I") {
            Some(Object::Array(numbers)) => {
                Some(numbers.iter().filter_map(Object::as_int).collect())
            }
            _ => None,
        };
        let values = match self.field_entry(dict, b"V") {
            Some(Object::Array(several)) => several,
            one => one.into_iter().collect(),
        };
        let mut named = BTreeSet::new();
        for value in values.iter().take(MAX_ITEMS) {
            named.insert(self.said(Some(value))?);
        }
        // By number; or else by name, of which the first is meant.
        let chosen: BTreeSet<usize> = match &numbers {
            Some(numbers) => numbers.iter().filter_map(|n| usize::try_from(*n).ok()).collect(),
            None => (0..items.len())
                .filter(|at| items.get(*at).is_some_and(|(name, _)| named.remove(name)))
                .collect(),
        };
        if items.is_empty() {
            return Ok(None);
        }
        let appearance = self.text_appearance(dict)?;
        // Of a long list the first letters do.
        let shown = items.iter().skip(first).flat_map(|(_, item)| item.chars());
        let shown: String = shown.take(MAX_LETTERS).collect();
        let fonts = self.field_fonts(dict, &appearance, &shown)?;
        if fonts.lacks(&shown) {
            self.features.add(Feature::FontMissing);
        }
        let [x0, y0, x1, y1] = room;
        let (mut content, mut top) = (String::new(), y1);
        for (at, (_, item)) in items.iter().enumerate().skip(first) {
            if top < y0 {
                break;
            }
            let pieces = fonts.pieces(item);
            let way = Way { size: Some(appearance.size.unwrap_or(LIST_SIZE)), ..plain(room) };
            let set = set(&pieces, fonts.own.reach, &way);
            let bottom = top - set.height;
            let colour = if chosen.contains(&at) {
                put(&mut content, format_args!("{CHOSEN_BAR} "));
                square(&mut content, [x0, bottom, x1, top]);
                content.push_str("f ");
                CHOSEN_TEXT
            } else {
                &appearance.colour
            };
            put(&mut content, format_args!("BT {colour} "));
            fonts.write(&mut content, &pieces, &set, (x0, top));
            content.push_str("ET ");
            if set.height <= 0.0 {
                break;
            }
            top = bottom;
        }
        Ok(Some((content, fonts.resources)))
    }

    /// A push button's caption, or the mark of a button that is on.
    fn button_look(
        &mut self,
        dict: &Dict,
        flags: i64,
        caption: Option<&Object>,
        room: Bounds,
    ) -> Result<Option<(String, Object)>, Exhausted> {
        let way = Way { side: Side::Middle, ..plain(room) };
        if flags & PUSH_BUTTON != 0 {
            let caption = self.said(caption)?;
            return self.one_text(dict, &caption, room, way, Place::Middle);
        }
        let state = dict.get(b"AS").and_then(|s| self.doc.resolve(s).ok());
        if state.as_ref().and_then(Object::as_name).is_none_or(|s| s == b"Off") {
            return Ok(None);
        }
        // A letter of ZapfDingbats: as the field says, or a tick, or a dot for one of several.
        let usual: &[u8] = if flags & RADIO != 0 { b"l" } else { b"4" };
        let mark = match caption {
            Some(Object::String(mark)) if mark.len() == 1 => mark,
            _ => usual,
        };
        let appearance = self.text_appearance(dict)?;
        self.budget.spend(LETTER_COST)?;
        let font = dictionary(&[
            (b"Type", b"Font"),
            (b"Subtype", b"Type1"),
            (b"BaseFont", b"ZapfDingbats"),
        ]);
        let loaded = LoadedFont::load(self.doc, &self.programs, &font);
        let code = mark.first().copied().unwrap_or(b'4');
        let piece = Piece { letter: 'x', width: loaded.width(u32::from(code)) / 1000.0 };
        // The marks stand on the line and reach some seven tenths up.
        let set = set(&[piece], (0.0, 0.7), &Way { size: appearance.size, ..way });
        let Some(run) = set.runs.first() else { return Ok(None) };
        let [x0, y0, _, y1] = room;
        let (x, y) = (x0 + run.x, y1 + run.y - (y1 - y0 - set.height) / 2.0);
        let content =
            format!("BT {} /F {} Tf {x} {y} Td <{code:02x}> Tj ET ", appearance.colour, set.size);
        Ok(Some((content, holding(vec![(OWN, Object::Dict(font))]))))
    }

    /// `text` set in `room`.
    fn one_text(
        &mut self,
        dict: &Dict,
        text: &str,
        room: Bounds,
        way: Way,
        place: Place,
    ) -> Result<Option<(String, Object)>, Exhausted> {
        if text.is_empty() {
            return Ok(None);
        }
        let appearance = self.text_appearance(dict)?;
        let fonts = self.field_fonts(dict, &appearance, text)?;
        if fonts.lacks(text) {
            self.features.add(Feature::FontMissing);
        }
        let pieces = fonts.pieces(text);
        let set = set(&pieces, fonts.own.reach, &Way { size: appearance.size, ..way });
        let [x0, y0, _, y1] = room;
        let down = match place {
            Place::Top => 0.0,
            Place::Middle => (y1 - y0 - set.height) / 2.0,
        };
        let mut content = format!("BT {} ", appearance.colour);
        fonts.write(&mut content, &pieces, &set, (x0, y1 - down));
        content.push_str("ET ");
        Ok(Some((content, fonts.resources)))
    }

    /// What the field holds, as text.
    fn value(&mut self, dict: &Dict) -> Result<String, Exhausted> {
        let held = match self.field_entry(dict, b"V") {
            // Of several that are chosen, the first.
            Some(Object::Array(several)) => several.first().cloned(),
            other => other,
        };
        self.said(held.as_ref())
    }

    /// The text that `object` is, or refers to, its lines ended by `\n`; as much of it as is set, and paid for.
    fn said(&mut self, object: Option<&Object>) -> Result<String, Exhausted> {
        let object = object.and_then(|o| self.doc.resolve(o).ok());
        let decoded;
        let bytes = match &object {
            Some(Object::String(s)) => s.as_slice(),
            Some(Object::Name(n)) => n.as_bytes(),
            Some(Object::Stream(s)) => {
                decoded = self.doc.stream_data(s).data;
                &decoded
            }
            _ => b"",
        };
        // No letter takes more than four bytes.
        let bytes = bytes.get(..MAX_LETTERS.saturating_mul(4)).unwrap_or(bytes);
        let letters = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.budget.spend(letters.saturating_mul(LETTER_COST).saturating_add(TEXT_COST))?;
        let text = crate::strings::text(bytes);
        let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', " ");
        Ok(text.chars().take(MAX_LETTERS).collect())
    }

    /// What a choice field has to choose from: what each is called in the file, and what it shows.
    fn items(&mut self, dict: &Dict) -> Result<Vec<(String, String)>, Exhausted> {
        let Some(Object::Array(listed)) = self.field_entry(dict, b"Opt") else {
            return Ok(Vec::new());
        };
        let mut items = Vec::new();
        for item in listed.iter().take(MAX_ITEMS) {
            items.push(if let Ok(Object::Array(pair)) = self.doc.resolve(item) {
                (self.said(pair.first())?, self.said(pair.get(1))?)
            } else {
                let one = self.said(Some(item))?;
                (one.clone(), one)
            });
        }
        Ok(items)
    }

    /// Whether the button `dict` is pressed and springs back, and has no state.
    pub(super) fn is_push_button(&self, dict: &Dict) -> bool {
        let flags = self.field_entry(dict, b"Ff").and_then(|f| f.as_int());
        flags.unwrap_or(0) & PUSH_BUTTON != 0
    }

    /// The document's form (§12.7.3).
    pub(super) fn form_dict(&self) -> Option<Dict> {
        let root = self.doc.catalog().ok()?;
        self.doc.resolve(root.get(b"AcroForm")?).ok()?.as_dict().cloned()
    }

    /// The field's `/DA`, or the form's: content that selects a font and a colour.
    fn text_appearance(&mut self, dict: &Dict) -> Result<Appearance, Exhausted> {
        let string = |object: Option<Object>| match object {
            Some(Object::String(s)) if !s.is_empty() => Some(s),
            _ => None,
        };
        let own = string(self.field_entry(dict, b"DA"));
        let said = own.or_else(|| {
            string(self.form_dict().and_then(|f| self.doc.resolve(f.get(b"DA")?).ok()))
        });
        let said = said.unwrap_or_default();
        self.budget.spend_usize(said.len())?;
        let (mut font, mut size, mut paint) = (Vec::new(), None, None);
        for op in Content::new(&said, self.limits, self.meter).map_while(Result::ok) {
            match op.operator {
                b"Tf" => {
                    let [.., Object::Name(name), stated] = op.operands.as_slice() else { continue };
                    font = name.as_bytes().to_vec();
                    size = stated.as_number().map(f64::abs).filter(|s| *s > 0.0);
                }
                b"g" | b"rg" | b"k" => {
                    let numbers: Option<Vec<f64>> =
                        op.operands.iter().map(Object::as_number).collect();
                    paint = numbers.and_then(|n| colour(&n, false));
                }
                _ => {}
            }
        }
        Ok(Appearance { font, size, colour: paint.unwrap_or_else(|| "0 g".to_owned()) })
    }

    /// The fonts for `text` in the field `dict`: the one its appearance names, among the field's own or the
    /// form's resources, and one for the letters that it lacks.
    fn field_fonts(
        &mut self,
        dict: &Dict,
        appearance: &Appearance,
        text: &str,
    ) -> Result<Fonts, Exhausted> {
        let named = |holder: &Dict| -> Option<Dict> {
            let resources = self.doc.resolve(holder.get(b"DR")?).ok()?;
            let fonts = self.doc.resolve(resources.as_dict()?.get(b"Font")?).ok()?;
            let font = self.doc.resolve(fonts.as_dict()?.get(&appearance.font)?).ok()?;
            // One whose codes are longer than a byte, or whose letters are drawings, is not written in.
            let kind = font.as_dict()?.name(b"Subtype")?;
            (!matches!(kind, b"Type0" | b"Type3")).then(|| font.as_dict().cloned())?
        };
        let own = named(dict).or_else(|| named(&self.form_dict()?)).unwrap_or_else(helvetica);
        self.budget.spend(super::text::FONT_COST)?;
        let font = LoadedFont::load(self.doc, &self.programs, &own);
        let described = own.get(b"FontDescriptor").is_some();
        let font = font.meaning_read(self.doc, &self.programs, &own);
        let own_letters = Letters::of(&font, described);
        let lacking: BTreeSet<char> = text
            .chars()
            .filter(|c| !c.is_control() && !own_letters.codes.contains_key(c))
            .take(LETTERS_LACKING)
            .collect();
        let mut fonts = vec![(OWN, Object::Dict(own))];
        let mut usual = BTreeMap::new();
        if !lacking.is_empty() {
            self.budget.spend(super::text::FONT_COST)?;
            let font = helvetica_with(&lacking);
            let loaded = LoadedFont::load(self.doc, &self.programs, &font);
            for (code, letter) in (1..=u8::MAX).zip(&lacking) {
                if loaded.shows(u32::from(code)) {
                    usual.insert(*letter, (code, loaded.width(u32::from(code)) / 1000.0));
                }
            }
            fonts.push((USUAL, Object::Dict(font)));
        }
        Ok(Fonts { own: own_letters, usual, resources: holding(fonts) })
    }

    /// The border that `dict` states (`/BS`); one point of a line if it states none.
    fn border(&self, dict: &Dict) -> Border {
        let get = |dict: &Dict, key: &[u8]| self.doc.resolve(dict.get(key)?).ok();
        let stated = get(dict, b"BS");
        let stated = stated.as_ref().and_then(Object::as_dict);
        let width = stated.and_then(|s| get(s, b"W")).and_then(|w| w.as_number());
        let width = width.filter(|w| w.is_finite()).unwrap_or(1.0).max(0.0);
        let style = stated.and_then(|s| get(s, b"S"));
        let style = style.as_ref().and_then(Object::as_name).and_then(<[u8]>::first);
        let style = style.copied().unwrap_or(b'S');
        let dash = stated.and_then(|s| get(s, b"D")).as_ref().and_then(number_array);
        let dash = match dash.as_deref() {
            Some([on, off, ..]) => [*on, *off],
            Some([both]) => [*both; 2],
            _ => [3.0, 3.0],
        };
        // Raised and sunken ones have two lines.
        let lines = if matches!(style, b'B' | b'I') { 2.0 } else { 1.0 };
        Border { style, width: width * lines, dash }
    }
}

/// A text of one line that begins at the left of `room`.
fn plain([x0, y0, x1, y1]: Bounds) -> Way {
    let (width, height) = (x1 - x0, y1 - y0);
    Way { width, height, size: None, side: Side::Left, lines: false, cells: None }
}

/// A dictionary of names.
fn dictionary(entries: &[(&[u8], &[u8])]) -> Dict {
    let name = |n: &[u8]| Name(n.to_vec());
    Dict(entries.iter().map(|(key, value)| (name(key), Object::Name(name(value)))).collect())
}

/// The font for text that no other font is for.
pub(super) fn helvetica() -> Dict {
    dictionary(&[
        (b"Type", b"Font"),
        (b"Subtype", b"Type1"),
        (b"BaseFont", b"Helvetica"),
        (b"Encoding", b"WinAnsiEncoding"),
    ])
}

/// Helvetica, whose codes from 1 on are `letters`.
fn helvetica_with(letters: &BTreeSet<char>) -> Dict {
    let mut font = helvetica();
    let named = |letter: &char| Object::Name(Name(format!("u{:04X}", u32::from(*letter)).into()));
    let codes = std::iter::once(Object::Int(1)).chain(letters.iter().map(named)).collect();
    let encoding = Dict(vec![(Name(b"Differences".to_vec()), Object::Array(codes))]);
    // The last entry of a name is the one that counts.
    font.0.push((Name(b"Encoding".to_vec()), Object::Dict(encoding)));
    font
}

/// Resources that hold `fonts`.
fn holding(fonts: Vec<(&[u8], Object)>) -> Object {
    let fonts = fonts.into_iter().map(|(name, font)| (Name(name.to_vec()), font)).collect();
    Object::Dict(Dict(vec![(Name(b"Font".to_vec()), Object::Dict(Dict(fonts)))]))
}

/// The operator that puts the lower left corner of a field turned by `turn` degrees in its place in
/// `bounds`, and its width and height.
fn turned([x0, y0, x1, y1]: Bounds, turn: i64) -> (String, [f64; 2]) {
    let (width, height) = (x1 - x0, y1 - y0);
    match turn.rem_euclid(360) {
        90 => (format!("0 1 -1 0 {x1} {y0} cm"), [height, width]),
        180 => (format!("-1 0 0 -1 {x1} {y1} cm"), [width, height]),
        270 => (format!("0 -1 1 0 {x0} {y1} cm"), [height, width]),
        _ => (format!("1 0 0 1 {x0} {y0} cm"), [width, height]),
    }
}

/// Draws the border of a field within `whole`.
fn frame(content: &mut String, whole: Bounds, border: &Border, line: Option<&[f64]>) {
    let width = border.width;
    let [x0, y0, x1, y1] = whole;
    if width <= 0.0 {
        return;
    }
    let half = width / 2.0;
    let deflated = |by: f64| [x0 + by, y0 + by, x1 - by, y1 - by];
    let (area, stroke) = (line.and_then(|c| colour(c, false)), line.and_then(|c| colour(c, true)));
    let ring = |content: &mut String, by: f64| {
        if let Some(colour) = &area {
            put(content, format_args!("{colour} "));
            square(content, whole);
            square(content, deflated(by));
            content.push_str("f* ");
        }
    };
    match border.style {
        b'D' => {
            if let Some(colour) = stroke {
                let [on, off] = border.dash;
                put(content, format_args!("q {colour} {width} w [{on} {off}] 0 d "));
                let [left, low, right, high] = deflated(half);
                put(content, format_args!("{left} {low} m {left} {high} l {right} {high} l "));
                put(content, format_args!("{right} {low} l {left} {low} l S Q "));
            }
        }
        b'B' | b'I' => {
            // Light from the upper left: raised, or sunken. Each half is a corner between two frames.
            let (upper, lower) = if border.style == b'B' { ("1", "0.5") } else { ("0.5", "0.75") };
            let outer = deflated(half);
            let inner = deflated(width);
            let corner = |content: &mut String, grey: &str, points: [(f64, f64); 6]| {
                put(content, format_args!("{grey} g "));
                for ((x, y), then) in points.into_iter().zip(["m", "l", "l", "l", "l", "l"]) {
                    put(content, format_args!("{x} {y} {then} "));
                }
                content.push_str("f ");
            };
            let ([left, low, right, high], [in_left, in_low, in_right, in_high]) = (outer, inner);
            let (rising, falling) = ((right, high), (left, low));
            let (in_rising, in_falling) = ((in_right, in_high), (in_left, in_low));
            corner(
                content,
                upper,
                [falling, (left, high), rising, in_rising, (in_left, in_high), in_falling],
            );
            corner(
                content,
                lower,
                [rising, (right, low), falling, in_falling, (in_right, in_low), in_rising],
            );
            ring(content, half);
        }
        b'U' => {
            if let Some(colour) = stroke {
                let y = y0 + half;
                put(content, format_args!("q {colour} {width} w {x0} {y} m {x1} {y} l S Q "));
            }
        }
        _ => ring(content, width),
    }
}
