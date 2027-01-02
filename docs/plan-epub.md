# EPUB: the plan

Status: **draft 3, 2026-12-28, after two red-team passes by three reviewers (§12); approved by the owner the same day, with changes to D1, D5 and D9.** It adds to `plan.md`, whose rules all hold:
bulletproof first, then the first frame, then accuracy; every control's rung is named.

## 1. What EPUB is, and what is different this time

An EPUB is a zip of web pages with a list of the order to read them in. EPUB 3.3 is the standard of today; 3.4 is nearly done and
changes little for us (it adds two picture formats, and gave up the idea of allowing HTML that is not XML).

| Fact | What it means here |
|---|---|
| **There are no pages.** The text flows into whatever room it is given | Everything before had a page to be right or wrong about. Here we make the pages, and must decide how |
| Its language is that of browsers: XHTML and CSS | The largest surface yet. A browser's engine is out of the question: it is millions of lines, and wants to run scripts |
| Layout can cost far more than the file is large | The new danger. Tables in tables have made browsers take twice as long for each level |
| No two readers show a book alike, and the standard wants it so | "Accurate" cannot mean "like the original". §8 says what it means |
| Its fonts are optional | For the first time the ordinary letters are ours, in every script that a book may be written in |
| It may hold scripts, sound, films, and addresses on the network | None of it exists here (§3) |

What has gone wrong elsewhere: a study of 97 readers in 2021 found that 16 let a book learn about the reader's files, 8 of them the files' contents, nearly
always by scripts or by `file:` addresses in a browser's engine. calibre wrote outside its folder by a name in a book's list of
encrypted parts (CVE-2026-25636). MuPDF ran out of stack in nested CSS (CVE-2025-71382). The same study looked through
9,000 real books and found no attack in any.

## 2. Decisions of the owner

Taken 2026-12-28.

| # | Question | Decision |
|---|---|---|
| D1 | What is a page? | **A page of fixed proportions and fixed resolution, and what is on it grows with the window**, up to a maximised one: 6 by 9 inches, 12-point letters (the owner, 2027-01-02; first it was 11: books are made for letters of this size), margins of ¾ inch, some 60 letters to a line. A second pair of keys makes the *letters* larger or smaller on it. **Never two pages side by side**: nobody reads two at a time. The price: on a wide screen most of the width stays empty; other letters mean other page numbers; and a wide table is made smaller to fit, at worst to letters of 7.2 points |
| D2 | How much of CSS? | What books use, listed in §6. Out: flexbox, grid, columns, animations, variables, filters; some newer books use flexbox, and will show its parts one below the other. Justified text is spread without dividing words, for that needs a dictionary for each language: where a line would get too wide gaps it is set left |
| D3 | A chapter that is not proper XML | **Shown up to the last whole block before the fault (a paragraph, mostly), and the title says that text is missing.** Browsers guess what was meant, and each guess is a rule that an attacker can play with. How many real books this hits we do not know (D8) |
| D4 | Dark pages | **Yes, by a key, for books whose text flows.** Our own colours are swapped, colours of the book keep their hue and are turned in lightness, pictures stay, those with see-through parts on white. Pages of fixed layout stay as they are, for dark text there may lie on a white picture |
| D5 | Should it remember where you were? | **Only if asked: `t` keeps the place in this document, `t` again forgets it, and the title says so. In every format.** Built for PDF, PostScript and XPS on the same day: size, fingerprint and page of the last 200 such documents, in `~/.local/state`. Who has your home folder *and* the same book could prove by it that you opened it |
| D6 | Formulas (MathML) | Not in the first release: a book's own picture of the formula if it has one, else written in a row, a fraction as `1/2` and a power as `x^2`, with a word in the title. Long ones will be hard to read. (One of 121 files has any, but that is a textbook with 10,283) |
| D7 | Languages | **Our fonts have Latin, Greek, Cyrillic, Hebrew, Chinese, Japanese and Korean, and nothing else.** A book in Arabic or Hindi without a font of its own would be empty boxes. Recommended: add Google's Noto fonts (free licence) for **Arabic, Devanagari, Thai, Armenian and Georgian, 1.1 MB** in two weights. Eleven more scripts of South and South-East Asia and Ethiopic would add 4.3 MB; they can come when somebody asks. Japanese and Chinese in columns from top to bottom: not in the first release, shown in rows |
| D8 | Real books: can you supply some? | **The owner will look for some.** Wanted are ten or twenty from shops, without a lock: what you read, and if you have such, one with fixed pages (a comic, a cookbook, a children's book). They stay on this machine. No book of a publisher's tool is among those we could have freely; D2, D3 and §5 rest on yours. Work can begin without them, but E0 does not end, and layout (E2) is not built, before they were tried |
| D9 | When is the first release? | After the outsider's reviews and the published attacks, as for XPS. **No hurry:** what else is on the list comes first |

## 3. What does not exist (Eliminate)

- **Scripts.** `script` is passed over with what is in it, and so is everything that begins with `on`.
- **The network and the disk.** An address is a key to look up in the zip. What is not in it is not there.
- **Sound, films, forms, canvas, frames.** A film shows its poster picture; the others what the book offers in their stead, or nothing.
- **Entities and rules of the book's own.** A document type that brings any of its own (`<!DOCTYPE html [ … ]>`) ends the chapter: it could give `&nbsp;` another meaning, or hide
  text from us and not from others. The 253 names of XHTML are a fixed table.
- **HTML that is not XML**, and any encoding of a chapter but UTF-8, UTF-16 and, where its first line says so, Latin-1 (ISO 8859-1), which older books have. (In a style sheet bytes that are neither are replaced, as the standard of CSS says.)
- **CSS that computes**: no variables, `calc()`, `attr()`, or counters of the book's own. The first makes a megabyte of a line.
- **Locked books.** `encryption.xml` may name fonts, scrambled by one of two known ways; what is scrambled so and is no font is not used. If anything is encrypted in another way, the title says that
  the book is locked, and nothing is shown. (A new refusal: today's "locked" asks for a password.)
- **Other renditions, signatures, page templates, bindings, dictionaries of pronunciation.** Not read. If there is more than one rendition the title says so.
- **The system's fonts.** The confined program cannot open them.

## 4. Architecture

```
mainsheet  →  mainsheet-epub  (viewer; trusted; links no parser)
                 │   the book as a sealed file, the framebuffer, and the frames of today
                 ▼
        mainsheet-epub-render  (confined, as the others are)
        zip → package → chapter as a tree → styles → boxes → lines → pages → mainsheet-raster
```

| Crate | What | Faces the book |
|---|---|---|
| `mainsheet-zip` | As it is, with other rules for names (§5) | yes |
| `mainsheet-epub-syntax` | Container, package, contents, scrambled fonts; a chapter as a tree | yes |
| `mainsheet-css` | Style sheets, selectors, and which rule wins | yes |
| `mainsheet-epub-page` | Boxes, tables, lines, pages; painting them | the tree and the styles |
| `mainsheet-text` | As it is: selecting and searching | letters and places |
| `mainsheet-epub-render`; the viewer `mainsheet-epub` | The two programs | the first |

**From the family**, each read before it is pinned: `paranoid-font` and `paranoid-unicode` (glyphs, shaping as HarfBuzz does it, direction of text), `-webp`, `-gif`, `-svg`. The helper links this
font reader only, and not the one that PDF uses. **They lack five things**, asked for or written here and offered:

| Missing | Why |
|---|---|
| Where a line may break (Unicode's annex 14); names compared without case | §6, §5 |
| The packed font formats WOFF and WOFF2 | Fonts in books |
| A drawing within a chapter, with the chapter's names and styles; pictures handed in by the caller; the caller's allowance of work; no entities | `-svg` takes whole files with pictures inside them only. 72 of 121 files have drawings in their text, most of them a cover |
| A meter for the direction of text | It takes none, and brackets in brackets cost up to 63 times a letter |

**What changes in the viewer and the protocol**

| Change | Why |
|---|---|
| **A place is a chapter, an element in it and a letter in that**, for the way back, for links and for D5. The page is worked out from it | Pages move when the letters change size. A comic has no letters, so these alone would not do |
| ~~The title says "chapter 30, page 4" until the book's own number is known~~ **Not needed** (2027-01-02, §13): a book is counted in 0.2 s in the median; until then the title says "5/120+", as for PostScript | §6 |
| Laying out the rest of the book is a question like others, a small slice of work each | The helper answers one question at a time; no key may wait for it |
| The viewer keeps how many pages each chapter has, and gives that to a helper that takes over | It would begin again |
| **Trouble stands first in the title**, before the name of the file, and is told on the page where it is | A long name would push it out of sight |
| New in the fixed list: "text is missing", "this book is locked", "more than one version of the book" | The helper **draws no messages**: a book could print the same words |
| Keys for letters and dark pages. The place that is kept is an element and a letter here, where other formats have a page | |

**Ways not taken**

| Way | Why not |
|---|---|
| A browser's engine (WebKit, Servo) | Millions of lines with scripts at their heart, a slow start, and the source of nearly every fault the study found |
| `lightningcss`, `taffy`, `html5ever`, `cosmic-text` | Good crates, none with a meter: the work a book can cause is not theirs to bound |
| Making a PDF of the book and showing that | Two programs and PDF's parser, to lose links and the size of letters |

## 5. Reading the file

**The zip** follows the rules of XPS, which refuse every file that can be read two ways. What EPUB needs otherwise:

- **Names** are UTF-8, whether marked so or not (a real book in Japanese does not mark them). `%XX` in a name stands for itself; only addresses in the book are decoded. Two names that are equal but
  for capitals, or but for how an accent is written, refuse the file.
- **Two more extra fields** are allowed, those of other zip programs that books are known to have: the Unicode name, if it is the same name, and Java's empty mark.
- **Which viewer?** The dispatcher sees only the first KiB. A zip that begins with `mimetype` and EPUB's value goes to the EPUB viewer, any other to that of XPS. **If its helper finds `META-INF/container.xml` and no start of
  XPS, the viewer hands the file on.** So a book packed by hand, whose `mimetype` stands elsewhere or is wrong, opens too. Each helper refuses a file that has the starts of both.

**The package: one book**

- The first package in `container.xml` counts, as the standard has it.
- The order of reading is the `spine`. The same chapter may stand in it twice, for the standard forbids to skip it; **it is laid out once and shown twice**.
- Chapters marked `linear="no"` (12 files) are shown where they stand. Leaving them out would hide something.
- A part listed twice in the manifest under one name refuses the book. A chapter of a kind we do not show (a bare picture we do) is replaced by its `fallback`, and that by its own, each once. **If there is none, or the part is missing, a placeholder stands in its place**; the book is not refused.
- The contents are `nav`; the older NCX only if there is none. Broken contents are none.
- An address is resolved against its part, and ends at the root of the zip. `<base>` is ignored. Pictures in `data:` addresses are read, for they are in the file.
- Alternative style sheets, and links to anything that is no style sheet, are not used.

**A chapter** becomes a tree. Elements of XHTML that we do not know count as what they contain; of other languages only drawings and formulas are looked at, so that no `style` or
`switch` under a foreign name shows as text.

| | Most | Largest seen |
|---|---|---|
| Entries; chapters in the spine | 65,535; 10,000 | 2,026; 2,014 |
| A chapter; its elements; elements in each other | 16 MiB; 200,000; 256 | 2 MB; 20,160; 24 |
| One paragraph; one value of an attribute. One that is longer costs itself | 1 MiB; 1 MiB | 156 KB; 12 KB |
| Cells that one cell spans, across and down; letters that styles add to one element, and to a chapter | 1,000 and 10,000; 1,024 and 1 MiB | 8 and 15; a few |
| Style sheets of a chapter; together; selectors; parts of one | 64; 4 MiB; 20,000; 16 | 4; 76 KB; 2,645; 5 |
| Pages of a chapter; of a book | 10,000; 100,000. What lies beyond is not shown, and the title says that text is missing | some 125; some 2,700 |

**Work. What a chapter may cost depends on that chapter and its style sheets, and on nothing that was read before it.** So it has the same pages by whatever way the reader comes to it, and in a fresh helper as in a used
one. A chapter or sheet that is named ten thousand times (529 bytes are enough to do so) is one part, kept under its name, and costs once. The sum for the whole book has a limit too, but all it can do is stop the *counting* of pages in the
background: the title then goes on to say "chapter 30, page 4". It never cuts a chapter.

**What fails, and how much**

| What | Costs |
|---|---|
| Container, package, spine | The book: refused |
| **Styles cannot be read to the end or run out of work** | The chapter: a placeholder. Half the styles could show what the other half hides |
| A fault in a chapter's markup; its work used up | What comes after the last whole block, however deep it stands: what is around it is closed there. If one of those around it is a table, floats, or has a position, the cut is before that. If nothing is left: a placeholder. (To cut only at the outermost level would lose nearly all of one long chapter in four, which stand in one great `div`) |
| A page of fixed layout | That page: a placeholder, for things lie over each other there |
| Memory | Never shortens a chapter: that would change its pages from one time to the next. A fresh helper is asked once, as today; then a placeholder |
| A single value of CSS that we do not know | That value, as the standard says |

Text can lie over text in flowing books too, by margins less than nothing. So what comes after a cut could have covered what is shown. That cannot be ruled out, only
be told: the rung is Protect. The better rung would be to show nothing of such a chapter; for books, reading on is worth more.

**Memory**, of the helper's 2 GiB, in blocks as they are given:

| Share | MiB |
|---|---|
| Directory, package, contents, where pages begin | 128 |
| **The chapter that is shown**: tree 128, styles 64 (elements that are styled alike share them; what matching needs, some 40), boxes and lines 192. Nothing else may push it out | 384 |
| A chapter whose pages are counted in the background. One that does not fit is counted when it is shown | 256 |
| Letters being shaped: runs of at most 500, of which only the line's beginning and end are kept | 32 |
| Parts as they are unpacked, and what the decoders work with | 256 |
| Fonts and outlines | 128 |
| Pictures | 256 |
| The page, groups | 320 |
| Kept free | 288 |

## 6. Layout, and what it may cost

**In** (D2): `display` (none, block, inline, lists, tables), `visibility`, `overflow`; sizes, margins, borders, padding, `max-`/`min-`; colours, backgrounds, pictures behind; fonts, small capitals (made smaller where a font has none), letter and word spacing, `vertical-align`,
`white-space`, `text-transform`; lists; tables with single and double borders; `float`, `clear`, `inline-block`; first letters and lines, `:before`, `:after`; page breaks; `@import`, `@font-face`; `@media` with fixed answers (a screen of
the page's size, no Kindle); positions `relative`, and `absolute` within a box that has a place. **On fixed pages also** `transform` in the plane, which publishers' tools place text with. Of selectors: names, classes,
attributes, `>`, `+`, `~`, `:first-`, `:last-`, `:nth-` (`-child` and `-of-type`), `:not` of a simple one, `:link`. `:hover` and the like never match. A rule with a selector that we do not know is dropped whole, as the standard says.

**The rule: a fixed number of passes over a chapter, whatever is in it.**

1. *Counting* the children of each element, for `:last-child` and its like.
2. *Styles*, from the root down. Each element carries on which beginnings of selectors its parents and elder siblings have fulfilled, a bit for each, so nothing is ever looked for backwards. The usual way, from the element
   up, costs 10^12 trials for one element with a selector of eight parts (tried). This one was tried against it on 6,000 selectors by chance, and never differed. Its cost is elements times selectors, and is charged as that.
3. *Widths*, from the inside out: the least and the greatest of each box, once, and kept. Only within tables, floats, `inline-block` and boxes with a position: elsewhere nobody asks, and no text is shaped twice for it. Pictures count as no
   wider than the page. Of each margin the parts that may fall together are summed.
4. *Boxes and lines*, from the top down, each at one width. Here margins fall together, for only now it is known whether a `clear` keeps them apart. Lines after a first line's end take the second set of styles.
   When a box is closed, those with a position are placed in it. **Pages are cut here too, and not afterwards.**

**A page ends in one straight cut** through everything that stands at that height: text, floats, cells beside each other. It lies where it crosses no line and no picture, and all that is below it moves to the next page together. So no
picture can come to lie on text that was set to go around it. It is looked for in the lower half of the page. If there is no such place, what stands in the way is told apart: a picture is made smaller, or begins the next page if it is not there
yet; of cells each is cut between lines of its own; a box is cut across its background. A box with a position in the text moves with what it stands in.

That is less than CSS 2.1 asks. **Where it differs, on purpose, and each with an attack of 256 levels in the tests:**

| CSS 2.1 | Here | Rung |
|---|---|---|
| A table or closed box beside a float may be laid out again when a second float is met lower down | By its least width alone the highest place is found where it fits. There it is laid out, once. If it meets a float after all it is only pushed down, past that float for good, and keeps its width | Eliminate |
| A height in percent within a cell is worked out once the row's height is known: twice for each level | Percent of a height that is not fixed counts as no height given | Eliminate |
| "Keep with next" and "keep together" may reach back any distance | The best earlier break on this page, found in one look back; if there is none it breaks here | Eliminate |
| Lengths have no end | Whole numbers of 1/64 pixel. Widths and single values are held to a million pixels at every step; heights add up in 64 bits, so that text at the end of a long chapter does not fall in one heap | Eliminate |

| Danger | What is built | Rung |
|---|---|---|
| Cells that span 65,535 others | The limit of §5; every place in the grid is charged | Engineer |
| Many floats side by side | At most 64 at one height; each question is charged | Engineer |
| A word of 10 MB; a column one pixel wide | Only the line is shaped again, with a fixed look ahead | Eliminate |
| Sheets that import each other | Each is read once, and counts where it stands last; its rules are not copied | Eliminate |
| A box a million inches high, or a page break after each element | The limits on pages. An empty page costs what a page costs | Engineer |
| The head of a table, repeated on 100,000 pages | Laid out once; not repeated if higher than a quarter of the page | Eliminate |
| A drawing used a thousand times | Drawn once for each size; the caller's allowance | Engineer |

**What is larger than the page.** A page cannot be pushed aside, so nothing may be lost beyond its edge: lines of `pre` are broken at the edge, in cells too, and long words likewise; pictures are made smaller until they fit
across *and* down; and a table that is still too wide by its least width is made smaller as a whole, down to 60%, the outermost only, or tables in tables would shrink to nothing. If anything is cut even so the title says so.

**The chapter that is asked for comes first, whichever it is.** It is laid out alone. The others follow in slices while nothing is asked, and when all before a chapter are known, so are its page numbers in the
book. So a book opens at chapter 30 as fast as at its cover.

## 7. Drawing

`mainsheet-raster` has what is needed. Letters are outlines from `paranoid-font`, placed to the 64th of a pixel, never hinted, as in the other formats.

- **Covers** are mostly a drawing (SVG) with one picture in it. That form is read directly; other drawings go to `paranoid-svg`.
- Letters that no font has are empty boxes, and the title says so.
- Fixed pages have the size that their first `viewport` states, held to 16 to 10,000 pixels a side; if there is none, or it is no number, 6 by 9 inches.
- Of selected text only what is painted is copied.

## 8. Accuracy: what is the truth?

1. **The standard of CSS 2.1**, for what §6 has in, less its list of differences. The W3C's tests for it are public, each with a picture to compare with.
2. **The W3C's 209 test books** for EPUB, those that need no script, sound or film.
3. **Chrome**, offline in a container, with the same fonts, unhinted, no dividing of words. Compared is **where each line begins and ends** and where boxes stand, and, from Chrome's own columns of the size of a page (its printing makes a page smaller when anything is too wide), the
   first and last line of each page. **Prose, tables, floats and `pre` are counted apart**, or easy paragraphs would carry the number. The numbers to reach are set in E0.
4. MuPDF for pages, as a second opinion only: its CSS is smaller than ours will be.
5. Books written for the purpose, with places worked out by hand.

## 9. Proving it bulletproof

- All of `plan.md` §5 for the new process: confinement proof, red helper, panic list, attack classes, planted bugs.
- **Every row of §6 gets an attack** that would take hours without its rule, and a planted bug that takes the rule away. Time is measured against what was charged, and that against size: twice the text with the same
  styles at most twice, twice of both at most four times.
- The study's test books (public), and the published faults of MuPDF, calibre and crengine.
- **Fuzzing**: the style reader; the tree; layout with trees and styles put together by chance, which must always end, and end the same in a used helper as in a fresh one, by whatever way it is reached; and no line may lie on a float.
- An outsider's review at the end of E2, for reading and layout, and at the end of E3, for the whole.

## 10. Milestones

| | Milestone | Done when |
|---|---|---|
| E0 | What could sink it. **Ends when the owner's books were tried** | A throwaway engine lays out ten books of the corpus, ten of the owner's and one each of: a wide table, long `pre`, a float over a page's end, Arabic, fixed pages, a chapter of 2 MB, a long book opened near its end. The numbers of §8 are set. The first page is there within 30 ms, a book of ordinary size within a second. §5 and D2, D3 looked at again. The family's crates read |
| E1 | The container | Zip, package, contents, scrambled fonts, trees. Every test book has a verdict. Attack classes; fuzzed |
| E2 | Text on pages | Styles, boxes, lines, fonts, pages; the viewer with its new places. **First outsider's review** |
| E3 | A book one can read | Tables, floats, pictures, lists, drawings, fixed pages; **contents, links and notes**; dark pages; the place kept. Second review, published attacks. **The first release** |
| E4 | Reading | Selecting, searching; "go to printed page 212", which many books have a list for |
| E5 | Accuracy | The W3C's tests, the corpus and the owner's books judged; formulas and columns decided |

## 11. Survey (2026-12-28)

**121 files:** 65 books of Project Gutenberg, chosen by number, all made by one program; 45 samples of the standard's authors, some of them variants of one book; 11 by Asciidoctor, Sphinx and others. **None from a publisher's tool.** So
the numbers say what CSS can look like, and nothing sure about how common a thing is. The 45 samples were zipped here, so they say nothing about containers either. Kept apart: the W3C's 209 test books and 60 of other projects. Shops
and libraries that ask for a human, or shut programs out, were left alone.

| Question | Answer |
|---|---|
| How large? | Median 0.4 MB, nine of ten under 10 MB, at most 32 MB |
| How long? | A chapter is 13 KB in the median and 45 KB for nine of ten; the largest 2 MB. A book's text 220 KB, 1.3 MB, 35 MB |
| How large are the styles? | 85 selectors in the median, 2,645 at most |
| What do they use? (files) | Fonts and margins nearly all; borders 100, justified text 81, page breaks 75, `clear` 58, `pre` 51, tables 49, floats 47, `font-variant` 44, `display: none` 38, `vertical-align` 36, `letter-spacing` 30, `max-width` 21, positions 15, `inline-block` 14; `@media` 74, `@font-face` 24, `@import` 10 |
| Hardly used | Flexbox and grid by none, columns by 3 books (6 files), transforms by 4 |
| Covers that are a drawing with a picture in it | nearly all of 72 |
| Fixed pages | 9, all of them samples |
| Other directions | Pages that turn from right to left 10, most of them Japanese; text in columns from top to bottom 5 or 6 |
| Not proper XML | One page of one book, in each of its languages |
| Addresses of pictures on the network | None |
| What §3 and §5 would do to them, by a reader written from these rules | No sample, release or test book of the W3C is refused. Cut are the one page above, and three test books that are broken on purpose |

## 12. Red-team record

**Pass 1, 2026-12-28**, on draft 1, by two reviewers who saw the draft, the code, the standard and the files: one as an author of hostile books, one who knows layout engines and what shops sell. 7 blockers and 20 larger findings.

| Finding | Now |
|---|---|
| **Blocker.** A few KB could ask for hours by naming a chapter 10,000 times | §5, a meter for the book |
| **Blocker, both.** "A page has one number and keeps it" cannot be kept, and to open a book in its midst would have meant to lay out all before it | §4, places; §6, the chapter that is asked for |
| **Blocker.** The limits did not fit the memory | §5, a table |
| **Blocker, both.** "Each box is laid out once" is not CSS 2.1 | §6, passes, and a list of differences |
| **Blocker.** Arabic and Hindi were promised without a font that has them | D7 |
| **Blocker.** Nothing was said of what is wider than the page | §6 |
| **Blocker.** Publishers place text on fixed pages by transforms | §6 |
| Selectors were bounded in name only | §6, from the root down |
| Styles that run out show what was hidden; "text does not lie over text" was wrong | §5, what fails |
| The line "the rest cannot be read" could be printed by the book itself | §4: the title says it |
| Rules of the book's own, `linear`, several renditions, fallbacks | §3, §5 |
| Names without their mark refused a real book; `%XX` | §5 |
| The survey counted books twice, and our own zip program | §11 |
| The owner's books are needed before E0 and not beside it | D8, §10 |
| Contents and links came after the release | §10 |
| Drawings in chapters, pictures in drawings, a meter for direction | §4, asked of the family |
| The measure against Chrome would have hidden the hard part; E0 would have met only prose | §8, §10 |
| A remembered place could kill every opening | §4 |
| Black drawings on dark pages; dark fixed pages | D4 |

**Pass 2, 2026-12-28**, on draft 2, by a third reviewer, who wrote a reader from the rules of §3 and §5, ran it over all files, tried the matching of selectors, and judged whether pass 1 had been answered or only reworded. 2 blockers and 10 larger
findings; three of them were made by the answers to pass 1. All changed the plan.

| Finding | Now |
|---|---|
| **Blocker.** When a page ended beside a float, a picture could come to lie on text | §6, one straight cut |
| **Blocker.** The meter for the book made a chapter's pages depend on what was read before | §5, work |
| Cutting at the outermost level would have lost whole chapters | §5, what fails |
| Heights ran out after 1,456 pages | §6 |
| Margins cannot be finished before the floats are placed | §6, passes |
| "Moves below as a whole" could be read as laid out again, which doubles | §6 |
| Cells that span, and text that styles add, had no limit | §5 |
| A letter is no place in a chapter of pictures | §4 |
| The chapter on the screen could be pushed out of memory by counting | §5, memory |
| The dispatcher cannot look into a zip | §5 |
| The test of time contradicted the cost of matching | §9 |
| Missing parts, `data:` pictures, odd style sheets, `<base>` | §3, §5 |
| Prices not told: fractions in a row, the fingerprint, small tables, waiting for books | D1, D5, D6, D8 |

## 13. What was built and measured

**E0 so far (2026-12-28).** A throwaway engine of some 700 lines lays out 400 chapters of all 121 files. Of Chrome's 284,155 line ends it has 98.9%: of prose 99.0, of `pre` 98.2, of tables 92.7 (all misses
in four tables: how spanning cells and percent share out the columns), of floats 99.5 in only 304 lines. Books in Hebrew and Arabic, and one with fonts of its own, are above 99. Of 2,498 page ends 87.5% are at the same word, 95% within two lines.
A chapter takes 7 ms in the median, 68 for nine of ten, 213 at worst; the largest, of 2 MB, 0.13 s. So §9 of the goals holds: no browser's engine is needed. Two things were learned that the plan had not: a style sheet may begin
with a byte order mark, and a float must not be placed again when a line is tried anew (that ran for ever in two chapters). Left: fixed pages, and the owner's books.

**E1 so far (2026-12-28).** `mainsheet-zip` holds a file to the rules of XPS or of EPUB; `mainsheet-epub-syntax` finds the package, the order of the chapters, the contents and what is locked, and puts scrambled fonts right. All
121 files open. Of 265 test books of others ten are refused, all broken on purpose, among them EPUBCheck's for names that are one but for accents and capitals. A chapter becomes a tree at 5 ns a byte. Of the 3,826 chapters of the 121 files three are cut, those of the one page that is no XML; all files have contents that can be read. A chapter that is cut keeps what comes before its last whole block,
however deep that stands, and says which elements were closed there, for the layout to look at. An XPS document that is a book too is refused, as the other way round. Fuzzed. Left: the outsider's look, which comes with that at E2.

**E2, styles (2026-12-28).** `mainsheet-css` reads sheets, matches selectors from the root down, and works out what each element looks like. On 300 trees with 20 selectors each, by chance, it finds what the usual way finds. Beside Chrome, on
330,000 elements of 819 chapters of all 121 files, 66 properties each: all that differs is what we chose (a heading is kept with what follows it), what D6 and D7 leave out (formulas, upright Japanese). Four mistakes of ours were found so, and put right. A sheet is read at 26 ns a byte; matching and styles take 0.8 µs an element. Of `@namespace` books make use, so names of other languages are told
apart. **What helps to read a word (`ruby`) stands behind it in brackets**, as HTML has it for readers that cannot set it above: above the line is for later. All readers show a typewriter's letters smaller, 13 for 16; so do we, or code would run wider than its book was made for. `mainsheet-epub-page` begins with this: which sheets
count and in which order, each once however they name each other; what HTML's attributes say; and one style for all elements that are alike, some hundred in a chapter. Without its attributes nothing is left of the differences but
formulas, upright text and `ruby`.

**E2, boxes (2026-12-28).** What stands below what, and what stands in lines: blocks within what is in a line, spaces, first letters, quotations, marks and numbers of lists, tables with the parts that are missing. Of 400 chapters with 10.7
million letters Chrome's words are ours in 386, letter for letter and in the same order; the others have drawings or formulas, or tell a reader without films what it misses, which we show. Some 0.3 to 0.9 µs a node.

**E0, tables and line ends (2026-12-28).** 15,000 tables made by chance, with cells that span, percent and fixed widths, were laid out by Chrome, and the rules of the standard tried on them: 99% have the same columns. Where the standard leaves something open Chrome's way is
noted. Of all pairs of ASCII signs Chrome ends lines otherwise than Unicode's annex 14 at a few, above all after a hyphen before a digit, which it does, and after `/`, `!` and `|` before a letter, which it does not; the layout will do as it does. With both the throwaway engine has 99.1% of 284,154
line ends; of those in tables 97.4, where it had 92.7.

**E2, fonts and lines (2027-01-02).** The book's own fonts, packed or not, by family, weight and slant; Liberation and one font for the East for all others. Blocks, floats and lines are laid out once, each part that keeps to itself with places of its own. Of 280,462 line ends in
400 chapters 99.6% are Chrome's (the throwaway engine had 99.2 by the same count), of those in tables 97.5. Two rules were found by the last half percent: browsers cut lengths to the 64th of a pixel and do not round them, but not the size of letters, nor what stands between them.

**E2, pages (2027-01-02).** All places where nothing stands across are found once, and each page takes the best of those in its lower half; 25 µs a chapter in the median. Of 2,323 page ends, each judged from Chrome's own beginning of the page, 88.6% are at the same word and 95% within
two lines. What differs is mostly chosen: a heading goes with what follows it, and a paragraph of three lines is not parted. Chapters made to be dear cost what their size does, 21 kinds of them; on 8,000 chapters made by chance no line lay on a float, and on 3,000 none was lost
between pages or shown twice.

**E2, the rest of the layout, and painting (2027-01-02).** Marks of lists, first lines that look otherwise, what is painted beside its place or placed by itself, grounds and borders of elements in a line, heads of tables again on each page, and tables that are
too wide made smaller. A page is painted with the library that PDF and XPS use; letters are shaped again as they were measured, borders and pictures go to whole pixels. A page takes some 5 to 20 ms the first time and under one once its letters are known.
Beside Chrome's pictures of 222 chapters, 3,000 pixels of each, in bands of 100: 90.0% are alike. What is not is vertical Japanese, drawings (SVG), columns, formulas, and lines that we choose not to fill. Looking at pictures found what positions had not shown: a float at the top of a box goes down with a margin that comes later; spaces after
`<br/>` in an element; Chinese is filled between its signs; percent of a table's padding; the height of a line is rounded where other lengths are cut. **A line that would need spaces wider than three quarters of its letters' size is not filled** (D2): without hyphens those look torn.
Left for E4: drawings, rounded corners, several pictures behind one box, colours that change, the order of what lies on each other.

**E2, the viewer (2027-01-02).** `mainsheet-epub` and its confined helper show whole books; they are in no release yet. All 121 files go through them, 14,000 pages, without a fault. A first page is there 20 to 35 ms after its file is opened. **Simpler than §4 had it:** the pages of a whole book are counted
in 0.2 s in the median, in 1.1 s for nine of ten, in 10 s for the largest of 35 MB. So a page has one number, from the beginning of the book; the first chapter is laid out at once, and the viewer has the others counted one by one while it waits for keys, as it does with the pages of a PostScript program. It keeps the numbers and tells them to a helper that takes over; a
chapter that ends a helper, or takes too long, costs one page that says so, and after four such the counting stops. What a chapter may cost goes by its size alone: fonts and pictures that were read for an earlier one are charged again. One that runs out is a placeholder as a whole (§5 had it cut at the last block; no book comes near). JPEG and PNG decoding is XPS's, now shared (`mainsheet-picture`).
What was left of E3 then is told below.

**E3, links, contents and text (2027-01-02).** One walk over a page serves the painter and who asks what stands where. Links and named places are found by their elements, and their pages once the chapter is laid out; of some 10,000 in the corpus practically all lead where they should. The contents wait for the pages to be counted, two seconds at most. Selecting and
searching (E4) came with it, as the other formats' text crate needed nothing but letters and places. Notes are links: Alt+Left leads back from one.

**E3, larger letters, fixed pages, GIF (2027-01-02).** `>` and `<` show everything between the margins larger or smaller, from 70 to 250 in a hundred, as a browser does: letters alone would not do, as many books give sizes in pixels. What stands at the top of the page is found again by its chapter and its byte in the text of that, and with `t` the size is kept beside the page: with the same letters a book has the
same pages always. Chapters of fixed layout are one page each, as large as their `viewport` says, and a bare picture in the spine is a page of its own size, or stands on an ordinary one. Of a GIF the first image is shown. Drawings and WebP wait for `paranoid-svg` and `-webp` at `c4dd6b9`: read at `322af5f`, three small drawings took a minute and more at the limit of work, and were mended at once.

**E3, drawings and WebP (2027-01-02).** With `paranoid-svg` and `-webp` at `c4dd6b97` all 14,027 pages of the corpus are shown and no picture is missing on any. A drawing in a chapter is handed over by its elements, as large as it is laid out, with the colour and the letters of the text around it, and drawn again when it is shown larger; files of drawings, and drawings that are
chapters, likewise. They have the fonts that the chapter has, the pictures of the book and nothing else, and share what work a page may take. At most 2^23 pixels are drawn, and larger it looks soft. What sheets of the chapter say of elements within a drawing does not reach it, nor do sheets that a drawing of its own names.

**E3, dark pages (2027-01-02).** `d` turns them on and off, for books only, and with `t` that is kept beside the page. A colour changes all its channels by the same amount, so that black comes to 230 of 255 and white to 26, and the hue stays. Pictures stay; where one can be seen through, its ground is white, as it was drawn for. Pages of fixed size stay light. A helper that is started
later is told too, and the empty paper before a page is there is dark as well, or it would flash.

**E3, which viewer (2027-01-02).** As §5 has it. The dispatcher knows a book by its first entry, and says what it is if no viewer for books is installed, as in every release until the first with EPUB. The XPS helper answers "a book" for a zip that is no XPS document and has `META-INF/container.xml`, by the rules of EPUB; its viewer, the trusted side, then starts `mainsheet-epub` in its own place, with the
file from its beginning and the same options. The viewer for books hands nothing on. Pictures in `data:` addresses, which are in none of the 121 books, are shown since the same day: **E3 is done.** Next: the reviews.

**E3, published attacks (2027-01-02).** The seven books of the 2021 study (DistriNet/evil-epubs at `aa004fc6`, packed by its rules) through the viewer and its confined helper: six are shown, and nothing runs, no file is read and no server asked; the one with symbolic links to the reader's files is refused, and shown without those (64 pages in all). Made anew as tests
(`crates/epub-render/tests/attacks.rs`), so that they stay: those three ways to a reader's files, servers and programs; MuPDF's nested inheritance (CVE-2025-71382); calibre's list of encrypted parts (CVE-2026-25636); names that lead out of a folder. For crengine we found reports of crashes, and no file or description to make one from.

**E3, the outsiders' reviews (2027-01-02).** Two, before any release: one of how a book is read, one of how it is laid out and painted. 32 findings, nearly all proved by running; the list is in the commit. **All are mended** but for what is named here. What they came to:

- *Small books that hung or flooded the helper* (classes, languages, `all`, `@media` in `@media`, rows, pictures, fonts asked for with each line, elements open over many lines, joined borders). Where we could the cause is gone: an element's classes are put in order once, a font's characters are looked up by halves, a transform is one matrix however many steps it has, one address is
  compared by where it stands. Else it is paid for by what it takes. No book of theirs ends a helper now, or takes longer than 15 seconds.
- *The first chapter was laid out at opening*, and a bad one cost the book. Nothing is laid out then; it is counted as all others are. And no key waits more than a second for a chapter that is being counted.
- *Text lost without a word*. Eight of our 121 books had lost ends of lines at the right edge, for they have blocks of 600 pixels: blocks, floats and boxes that stand by themselves are kept on the page now. What is lost even so is told on the page that lacks it: none of 14,027. Letters that no font has are empty boxes, as §7 says: they were gaps.
- *Text shown that the book hides, or hidden that it shows.* `overflow: hidden` is painted so; words for layouts that we do not have (`flex`) show what they are for; comments in sheets are nothing at all; text of an unknown language is text. Of 64 chapters written for it 56 are as in Chrome. **The others are newer CSS, where we show more than Chrome: `@layer`, rules in rules, media by
  comparison (`width >= 1px`), `@import` with `layer` or `supports()`, and `<?xml-stylesheet?>`.** Of `epub:switch` we show what is meant for all, as EPUB 3.0 has it, where browsers show every case.
- *A page was another by what was seen before it.* Pictures are paid for on each page, drawings kept by their exact size, and a place is found by letters **and pictures**.
- A file's name that is no text ended the viewer, in every format. It opens.
