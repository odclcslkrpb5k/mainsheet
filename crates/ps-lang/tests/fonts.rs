//! Text in fonts that a program brings, in every kind there is: a glyph fills one of the page's squares of 20 points.

#![expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    clippy::indexing_slicing,
    clippy::cast_sign_loss,
    reason = "the sizes of small fonts made here"
)]

mod support;

use support::squares;

/// A contour: points in thousandths of an em, and whether the outline goes through them.
type Contour = &'static [(i16, i16, bool)];

/// The square that a glyph of size 20 fills on the page.
const FULL: Contour = &[(0, 0, true), (0, 1000, true), (1000, 1000, true), (1000, 0, true)];

/// The square to the right of that one.
const BESIDE: Contour = &[(1000, 0, true), (1000, 1000, true), (2000, 1000, true), (2000, 0, true)];

/// A curve that covers the middle of the square; the line between its ends covers nothing.
const HILL: Contour = &[(0, 0, true), (500, 2000, false), (1000, 0, true)];

/// `contour` as `glyf` has it (OpenType, "glyf"); nothing for a glyph of nothing.
fn glyf(contour: Contour) -> Vec<u8> {
    if contour.is_empty() {
        return Vec::new();
    }
    let least = contour.iter().map(|p| p.0).min().unwrap_or(0);
    let mut out = vec![0, 1];
    out.extend_from_slice(&least.to_be_bytes());
    // The rest of the box, which nobody reads; the last point; no instructions.
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&[0, contour.len() as u8 - 1, 0, 0]);
    out.extend(contour.iter().map(|p| u8::from(p.2)));
    for of in [|p: &(i16, i16, bool)| p.0, |p: &(i16, i16, bool)| p.1] {
        let mut at = 0;
        for point in contour {
            out.extend_from_slice(&(of(point) - at).to_be_bytes());
            at = of(point);
        }
    }
    if out.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// A TrueType file of `glyphs`, each with its advance; without outlines if they are elsewhere.
fn truetype(glyphs: &[(Contour, u16)], has_outlines: bool) -> Vec<u8> {
    let (mut outlines, mut offsets) = (Vec::new(), vec![0u32]);
    for (contour, _) in glyphs {
        outlines.extend(glyf(contour));
        offsets.push(outlines.len() as u32);
    }
    let count = glyphs.len() as u16;
    // `head`: 1000 units to the em, and offsets of four bytes.
    let mut head = vec![0u8; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[51] = 1;
    let maxp = [&[0, 0, 0x50, 0][..], &count.to_be_bytes()].concat();
    let hhea = [&[0; 34][..], &count.to_be_bytes()].concat();
    let bearing = |c: Contour| c.iter().map(|p| p.0).min().unwrap_or(0);
    let hmtx = glyphs
        .iter()
        .flat_map(|(c, advance)| [advance.to_be_bytes(), bearing(c).to_be_bytes()].concat())
        .collect();
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> =
        vec![(b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"maxp", maxp)];
    if has_outlines {
        tables.push((b"glyf", outlines));
        tables.push((b"loca", offsets.iter().flat_map(|o| o.to_be_bytes()).collect()));
    }
    let mut out = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
    let mut at = out.len() + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        at += data.len();
    }
    out.extend(tables.into_iter().flat_map(|(_, data)| data));
    out
}

fn hexadecimal(bytes: &[u8]) -> String {
    let digits = |b: &u8| [b >> 4, b & 15].map(|d| char::from_digit(d.into(), 16).unwrap_or('0'));
    std::iter::once('<').chain(bytes.iter().flat_map(digits)).chain(['>']).collect()
}

/// Glyphs 1 to 3, and none.
const GLYPHS: [(Contour, u16); 4] = [(&[], 1000), (FULL, 1000), (HILL, 2000), (BESIDE, 1000)];

/// A Type 42 font `f` of those as `a`, `b` and `c`, with `more` in its dictionary.
fn type42(more: &str, has_outlines: bool) -> String {
    let file = truetype(&GLYPHS, has_outlines);
    // In two strings: the first has a byte more, which says nothing.
    let (one, two) = file.split_at(100);
    let one = hexadecimal(&[one, &[0xEE]].concat());
    format!(
        "/f 20 dict begin /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /PaintType 0 def \
         /Encoding 256 array 0 1 255 {{1 index exch /.notdef put}} for \
         dup 97 /a put dup 98 /b put dup 99 /c put def \
         /CharStrings 4 dict dup begin /.notdef 0 def /a 1 def /b 2 def /c 3 def end def \
         /sfnts [{one}{}] def {more} currentdict end definefont pop /f 20 selectfont 0 0 moveto ",
        hexadecimal(two)
    )
}

#[test]
fn text_in_truetype_fonts_shows() {
    let plain = type42("", true);
    let cases = [
        ("", "(aba) show", vec![(0, 0), (1, 0), (3, 0)]),
        ("", "(cz) show currentpoint exch 20 div cvi exch s", vec![(1, 0), (2, 0)]),
        ("", "/b glyphshow (a) show", vec![(0, 0), (2, 0)]),
        // The metrics of the dictionary count, and not the font's: an advance, a place to begin, both in both directions.
        ("/Metrics 1 dict dup /a 2 put def", "(aa) show", vec![(0, 0), (2, 0)]),
        ("/Metrics 1 dict dup /c [2 3] put def", "(ca) show", vec![(2, 0), (3, 0)]),
        ("/Metrics 1 dict dup /a [1 1 2 2] put def", "(aa) show", vec![(1, 1), (3, 3)]),
    ];
    for (more, text, wanted) in cases {
        let font = if more.is_empty() { plain.clone() } else { type42(more, true) };
        assert_eq!(squares(&format!("{font}{text} showpage")), [wanted], "{more} {text}");
    }
}

#[test]
fn a_truetype_fonts_glyphs_may_come_one_by_one() {
    // Before each its numbers: an advance and a side bearing, and, where there are four, before those the ones for text
    // that runs downwards.
    let glyph = |numbers: &[i16], contour| {
        let numbers: Vec<u8> = numbers.iter().flat_map(|n| n.to_be_bytes()).collect();
        hexadecimal(&[numbers, glyf(contour)].concat())
    };
    let (full, hill) = (glyph(&[], FULL), glyph(&[], HILL));
    let two = glyph(&[3000, 0], FULL);
    let four = glyph(&[9, 9, 2000, 0], FULL);
    let cases = [
        (format!("/GlyphDirectory 4 dict dup 1 {full} put def"), "(ab) show", vec![(0, 0)]),
        (format!("/GlyphDirectory [null {full} {hill}] def"), "(ab) show", vec![(0, 0), (1, 0)]),
        (
            format!("/MetricsCount 2 def /GlyphDirectory [null {two}] def"),
            "(aa) show",
            vec![(0, 0), (3, 0)],
        ),
        (
            format!("/MetricsCount 4 def /GlyphDirectory [null {four}] def"),
            "(aa) show",
            vec![(0, 0), (2, 0)],
        ),
        // One that comes after the font was defined, and after other text was shown.
        (
            format!("/GlyphDirectory 4 dict dup 1 {full} put def"),
            &*format!("(a) show /f findfont /GlyphDirectory get 2 {hill} put (b) show"),
            vec![(0, 0), (1, 0)],
        ),
    ]
    .map(|(more, text, wanted)| (type42(&more, false), text.to_owned(), wanted));
    for (font, text, wanted) in cases {
        assert_eq!(squares(&format!("{font}{text} showpage")), [wanted], "{text}");
    }
}

#[test]
fn a_type_1_fonts_metrics_count() {
    // `n` of ZapfDingbats is a square: here a copy of the font gives it another advance and another place.
    let font = |metrics: &str| {
        format!(
            "/ZapfDingbats findfont dup length 1 add dict begin {{1 index /FID ne {{def}} {{pop pop}} ifelse}} forall \
             /Metrics 1 dict dup /a73 {metrics} put def currentdict end /g exch definefont pop /g 25 selectfont \
             0 0 moveto (nn) show showpage"
        )
    };
    assert_eq!(squares(&font("1600")), [vec![(0, 0), (2, 0)]]);
    assert_eq!(squares(&font("[835 2400]")), [vec![(1, 0), (4, 0)]]);
}

/// Two fonts of one glyph, `a`: that of `low` fills its square, that of `high` the one above.
fn two_fonts() -> String {
    let named = |name: &str, more: &str| {
        type42(more, true)
            .replacen("/f ", &format!("/{name} "), 1)
            .replace("/f 20 selectfont 0 0 moveto", "")
    };
    named("low", "") + &named("high", "/Metrics 1 dict dup /a [0 1 1 0] put def")
}

/// A font `t` made of `fonts` by the rules of `kind`, set in size 20.
fn made_of(kind: u32, fonts: &str, more: &str) -> String {
    format!(
        "/t 9 dict begin /FontType 0 def /FMapType {kind} def /FontMatrix [1 0 0 1 0 0] def \
         /Encoding [0 1] def /FDepVector [{fonts}] def {more} currentdict end definefont pop \
         /t 20 selectfont 0 0 moveto "
    )
}

#[test]
fn a_font_made_of_others_goes_by_its_rules() {
    let both = "/low findfont /high findfont";
    let inner = "/t findfont /high findfont";
    let fonts = two_fonts();
    let cases = [
        (made_of(2, both, ""), "<0061 0161 0061 00>", vec![(0, 0), (1, 1), (2, 0)]),
        (made_of(3, both, ""), "(a\\377\\001aa\\377\\000a)", vec![(0, 0), (1, 1), (2, 1), (3, 0)]),
        (made_of(3, both, "/EscChar 33 def"), "(a!\\001a!)", vec![(0, 0), (1, 1)]),
        (made_of(4, both, ""), "<61 e1>", vec![(0, 0), (1, 1)]),
        (made_of(5, both, ""), "<0061 00e1>", vec![(0, 0), (1, 1)]),
        (made_of(6, both, "/SubsVector <00 80> def"), "<61 e1>", vec![(0, 0), (1, 1)]),
        (made_of(6, both, "/SubsVector <01 0100> def"), "<0061 0161>", vec![(0, 0), (1, 1)]),
        (made_of(8, both, ""), "(a\\016aa\\017a)", vec![(0, 0), (1, 1), (2, 1), (3, 0)]),
        // The first of them is made of two itself.
        (
            made_of(2, both, "") + &made_of(3, inner, ""),
            "<0061 0161 ff01 61 ff00 0161>",
            vec![(0, 0), (1, 1), (2, 1), (3, 1)],
        ),
    ];
    for (font, text, wanted) in cases {
        assert_eq!(
            squares(&format!("{fonts}{font}{text} show showpage")),
            [wanted],
            "{font}{text}"
        );
    }
    // `FMapType` 7: a second mark goes on to the fonts from the 256th on.
    let many = "/Encoding 257 array 0 1 255 {1 index exch 0 put} for dup 256 1 put def";
    let font = made_of(7, both, many);
    let program = format!("{fonts}{font}(a\\377\\377\\000a) show showpage");
    assert_eq!(squares(&program), [vec![(0, 0), (1, 1)]]);
    // One that is a part of itself is refused.
    let font = made_of(2, "10 dict dup /low exch def dup 1 1 put pop /low findfont", "");
    let endless = format!(
        "{fonts}{font}/t findfont /FDepVector get 0 /t findfont put <00000000000000000000> show"
    );
    let (_, end) = support::pages_of(&endless, support::small(), support::PLENTY);
    assert_eq!(end, mainsheet_ps_lang::End::Error(mainsheet_ps_lang::error::Error::InvalidFont));
}

/// A `CIDFont` `c` with the glyphs of [`GLYPHS`], by their numbers there unless `more` says otherwise.
fn cid_font(more: &str) -> String {
    let file = hexadecimal(&truetype(&GLYPHS, true));
    format!(
        "/c 12 dict begin /CIDFontType 2 def /CIDFontName /c def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def \
         /CIDSystemInfo 3 dict dup begin /Registry (Adobe) def /Ordering (Identity) def /Supplement 0 def end def \
         /CIDCount 9 def /sfnts [{file}] def {more} currentdict end /CIDFont defineresource pop "
    )
}

/// A character map `m`.
fn map(body: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /m def {body} endcmap \
         CMapName currentdict /CMap defineresource pop end end "
    )
}

/// Sets font `t` so that a glyph fills a square, at the first of them.
const SET: &str = "/t 20 selectfont 0 0 moveto ";

#[test]
fn a_character_map_selects_glyphs_by_number() {
    let identity = format!("/t /Identity-H [/c] composefont pop {SET}");
    let own = format!("/t /m [/c /CIDFont findresource] composefont pop {SET}");
    let spaces = "2 begincodespacerange <00> <7f> <8000> <ffff> endcodespacerange ";
    let map = |body: &str| map(&format!("{spaces}{body}"));
    let maps = [
        map("1 begincidrange <41> <43> 0 endcidrange 1 begincidchar <8001> 1 endcidchar"),
        // What comes later counts; the rest is the other's.
        map("1 begincidchar <42> 1 endcidchar")
            + &map("/m usecmap 1 begincidchar <43> 1 endcidchar"),
    ];
    let cases = [
        (cid_font("") + &identity, "<0001 0002 0001> show", vec![(0, 0), (1, 0), (3, 0)]),
        (
            cid_font("/CIDMap <0000 0003 0001> def") + &identity,
            "<0002 0001> show",
            vec![(0, 0), (2, 0)],
        ),
        (
            cid_font("/CIDMap [<0000> <0003 0001>] def") + &identity,
            "<0002 0001> show",
            vec![(0, 0), (2, 0)],
        ),
        (cid_font("/CIDMap 1 def") + &identity, "<0000 0001> show", vec![(0, 0), (1, 0)]),
        (cid_font("/CIDMap 1 dict dup 7 1 put def") + &identity, "<0007 0001> show", vec![(0, 0)]),
        (
            cid_font("/Metrics 1 dict dup 1 2 put def") + &identity,
            "<0001 0001> show",
            vec![(0, 0), (2, 0)],
        ),
        (
            format!("{}{}{own}", cid_font(""), maps[0]),
            "<42 41 8001 42> show",
            vec![(0, 0), (2, 0), (3, 0)],
        ),
        (format!("{}{}{own}", cid_font(""), maps[1]), "<41 42 43> show", vec![(1, 0), (2, 0)]),
        // Both advances of each character, of which there are half as many as bytes.
        (cid_font("") + &identity, "<0001 0001> [40 20 0 0] xyshow", vec![(0, 0), (2, 1)]),
        (cid_font("") + &identity, "20 0 2 <0002 0001> widthshow", vec![(0, 0), (3, 0)]),
        // A procedure of the font's own is told the number.
        (
            "/c 9 dict begin /CIDFontType 1 def /CIDFontName /c def /FontMatrix [1 0 0 1 0 0] def \
             /BuildGlyph {exch pop 1 0 0 0 9 9 setcachedevice 0 exch 1 1 rectfill} def \
             currentdict end /CIDFont defineresource pop "
                .to_owned()
                + &identity,
            "<0001 0003 0001> show",
            vec![(0, 1), (1, 3), (2, 1)],
        ),
    ];
    for (font, text, wanted) in cases {
        assert_eq!(squares(&format!("{font}{text} showpage")), [wanted], "{text}");
    }
}

#[test]
fn text_runs_downwards_where_its_map_says_so() {
    // The middle of a glyph's top is at the current point; there is an em from one to the next.
    let down = "/t /Identity-V [/c] composefont pop /t 20 selectfont 50 97.6 moveto <0001 0001> show showpage";
    assert_eq!(squares(&(cid_font("") + down)), [vec![(2, 3), (2, 4)]]);
    // Or as the font says: an advance, and what is at the current point.
    let own = cid_font("/Metrics2 1 dict dup 1 [1 -2 0 1] put def");
    assert_eq!(squares(&(own + &down.replace("50 97.6", "20 100"))), [vec![(1, 4), (2, 2)]]);
}

#[test]
fn glyphs_of_a_collection_may_be_type_1_programs() {
    // `0 1000 hsbw 1000 hlineto 1000 vlineto -1000 hlineto closepath endchar`, and the same by a subroutine.
    let number = |v: i32| {
        // The long form: 108 to 1131 in two bytes (Adobe Type 1 Font Format, §6.2).
        let of = |v: i32, first: u8| {
            let v = v - 108;
            [first + (v / 256) as u8, (v % 256) as u8]
        };
        if v < 0 { of(-v, 251) } else { of(v, 247) }
    };
    let (thousand, back) = (number(1000), number(-1000));
    let sides = [&thousand[..], &[6], &thousand, &[7], &back, &[6, 9]].concat();
    let whole = [&[139][..], &thousand, &[13], &sides, &[14]].concat();
    // Subroutine 0, and `return`.
    let called = [&[139][..], &thousand, &[13, 139, 10, 14]].concat();
    let subroutine = [&sides[..], &[11]].concat();
    let parts = "/FDArray [3 dict dup begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 6 dict dup begin \
                 /lenIV -1 def PRIVATE end def end] def";
    let font = |parts: &str, how: &str, end: &str| {
        format!(
            "/CIDInit /ProcSet findresource begin 20 dict begin /CIDFontName /c def /CIDFontType 0 def \
             /FontMatrix [1 0 0 1 0 0] def /FDBytes 1 def /CIDCount 3 def {parts} {how} {end}\
             /t /Identity-H [/c] composefont pop {SET} <0001 0002> show showpage"
        )
    };
    let defined = "CIDFontName currentdict end /CIDFont defineresource pop end ";
    let strings = parts.replace("PRIVATE", &format!("/Subrs [{}] def", hexadecimal(&subroutine)));
    let glyph = |program: &[u8]| hexadecimal(&[&[0], program].concat());
    let directory = format!("/GlyphDirectory [null {} {}] def", glyph(&whole), glyph(&called));
    let both = [vec![(0, 0), (1, 0)]];
    assert_eq!(squares(&font(&strings, &directory, defined)), both);
    // All in one: the places of three glyphs and of what follows, of a subroutine and what follows, and all of those.
    let begin = 4 * 2 + 2;
    let ends = [begin, begin, begin + whole.len(), begin + whole.len() + called.len()];
    let mut data: Vec<u8> = ends.iter().flat_map(|end| [0, *end as u8]).collect();
    data.extend([ends[3] as u8, (ends[3] + subroutine.len()) as u8]);
    data.extend([whole, called, subroutine].concat());
    let listed = parts.replace("PRIVATE", "/SubrMapOffset 8 def /SDBytes 1 def /SubrCount 1 def");
    let map = "/CIDMapOffset 0 def /GDBytes 1 def";
    let text = hexadecimal(&data);
    let start = format!("(Hex) {} StartData {} ", data.len(), text.trim_start_matches('<'));
    assert_eq!(squares(&font(&listed, map, &start)), both);
    // In two strings, broken in the middle of a glyph.
    let (one, two) = data.split_at(20);
    let pieces = format!("{map} /GlyphData [{} {}] def", hexadecimal(one), hexadecimal(two));
    assert_eq!(squares(&font(&listed, &pieces, defined)), both);
}

#[test]
fn a_cff_font_is_read_from_the_programs_file() {
    let file = include_bytes!("../../../fonts/foxit/FoxitDingbats.cff");
    let name = mainsheet_font::cff::Font::parse(&file[..]).map(|f| f.name().to_vec());
    let name = String::from_utf8_lossy(&name.unwrap_or_default()).into_owned();
    let mut program =
        format!("/FontSetInit /ProcSet findresource begin /Set {} StartData ", file.len())
            .into_bytes();
    program.extend_from_slice(file);
    program.extend_from_slice(
        format!(
            " /{name} 25 selectfont 0 0 moveto /a73 glyphshow /a73 glyphshow /{name} findfont /FontType get 20 mul 60 20 20 rectfill \
              /Set /FontSet findresource /{name} known {{80 80 20 20 rectfill}} if showpage"
        )
        .as_bytes(),
    );
    let (pages, end) = support::pages_of(&program, support::small(), support::PLENTY);
    assert_eq!(end, mainsheet_ps_lang::End::Finished);
    let dark: Vec<_> = pages.iter().map(support::dark).collect();
    assert_eq!(dark, [vec![(0, 0), (1, 0), (2, 3), (4, 4)]]);
}

#[test]
fn a_font_that_is_only_named_is_stood_in_for() {
    // A black square, whose code is in Shift-JIS, in JIS and in Unicode; and downwards.
    let shown = |font: &str, text: &str| {
        squares(&format!("/{font} 20 selectfont 0 1 moveto {text} show showpage"))
    };
    for (font, text) in [
        ("Ryumin-Light-RKSJ-H", "<81a1 81a1>"),
        ("GothicBBB-Medium-H", "<2223 2223>"),
        ("STSong-Light-UniGB-UCS2-H", "<25a0 25a0>"),
        ("HYSMyeongJo-Medium-KSC-EUC-H", "<a1e1 a1e1>"),
    ] {
        assert_eq!(shown(font, text), [vec![(0, 0), (1, 0)]], "{font}");
    }
    let composed = "/x /EUC-H [/Ryumin-Light] composefont pop /x 20 selectfont 0 1 moveto <a2a3> show showpage";
    assert_eq!(squares(composed), [vec![(0, 0)]]);
    // Letters of one byte are half as wide.
    let width = "/Ryumin-Light-RKSJ-H 20 selectfont (W) stringwidth pop 10 sub abs 0.01 lt {0 0 20 20 rectfill} if showpage";
    assert_eq!(squares(width), [vec![(0, 0)]]);
}
