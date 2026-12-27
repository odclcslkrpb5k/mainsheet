# PostScript and EPS: the plan

Status: approved by the owner, 2026-12-27, as draft 3, after two red-team passes (§12). P0 is done (§13). It adds to `plan.md`,
whose rules all hold: bulletproof first, then the first frame, then accuracy; every control's rung is named.

## 1. What makes PostScript different

A PDF page is a list of things to draw. A PostScript file is a *program*, and its pages are what the program
happens to draw as it runs. Four things follow:

| Fact | What it means here |
|---|---|
| It has loops, recursion and variables | Whether a file ever finishes cannot be known in advance. Something has to stop it. |
| Its language has file and device operators | Ghostscript's sandbox escapes went through these: a command run through `%pipe%`, a device the document chose. |
| Pages come out in order | Page 50 cannot be drawn without running pages 1 to 49, and the number of pages is unknown until the end. |
| There is one serious interpreter to compare with, Ghostscript | "Where two readers agree, that is the truth" does not work as it did for PDF. |

## 2. Decisions of the owner

Taken 2026-12-27, as recommended.

| # | Question | Decision |
|---|---|---|
| D1 | How does a page reach the screen? Your rule is "load only the code the format needs", and this way every PostScript page is drawn by the PDF renderer, with all that is in it: PDF parser, JBIG2, JPEG 2000, decryption, annotations, form fields. | Accepted. Two confined processes: one runs the program and hands over each page as a small one-page PDF, the PDF renderer we ship draws it (§4). The page writer never uses those extras; only a runner that was taken over could, and it would then face what any hostile PDF faces. |
| D2 | How far does the program run by itself, and how long may a document be? | One page ahead of the reader, no more. The title says "3 of ?" until the end was reached. The End key and searches run on, showing how far they are, and any key stops them. At most 10,000 pages and 1 GiB of them: any book of text, but only some 40 pages of uncompressed colour scans at 300 dpi. |
| D3 | Which language level? | Level 3, less what §3 removes, in order of what real files use. |
| D4 | The 35 standard fonts: we have stand-ins for 14 | The other 21 are wanted: 22 of 391 surveyed files (6%) ask for one, AvantGarde above all (§13). TeX Gyre has them; its licence and widths are checked before P3. **Done 2026-12-27:** bundled unchanged (LPPL), and for Times, Helvetica and Courier too, where ours lacked 60 of 314 glyphs; its punctuation is not as wide as Adobe's, so widths come from Adobe's files. |
| D5 | `.ps.gz`, and links made with `pdfmark` | Not in the first release. |

## 3. What does not exist (Eliminate)

**An allow-list.** The operators we have are a table in the program. A name that is not in it is `undefined`, as for
any misspelt word. So the question is never "did we forget to forbid something?". `postscript-operators.tsv` has all of
them, each with its verdict; a test will hold the table in the program to it (Engineer).

- **Files.** The document itself, by `currentfile`, and nothing else. No path, no `%pipe%`, no temporary file.
  `%stdout` and `%stderr` can be written to, for real files do so, and what is written is counted and dropped.
- **Devices.** `setpagedevice` keeps the page's size and orientation and ignores the rest.
- **The system.** No jobs, passwords, or parameters with an effect; no environment, no clock.
- **Facts about the machine.** `vmstatus`, `product`, `version`, `serialnumber` and the like are constants.
- **Previews** in EPS files (TIFF, WMF, EPSI) are skipped, never read.
- **Privileged operators.** Several Ghostscript escapes stole one from a procedure of its own. All of ours are Rust,
  and none can do more than another.
- **The program's words in our window.** `$error` can hold any text the program likes, so an error reaches the title
  as a number from a fixed list, and the words are ours.

**The same file always gives the same pages** (Eliminate). Limits are fixed numbers, not shares of what memory
happens to be free, for the runner and for the renderer. Random numbers start from a fixed seed. `realtime` and `usertime` follow the work done, a
thousand times faster than it, so a program that waits two seconds waits two milliseconds.

## 4. Architecture

```
mainsheet  →  mainsheet-ps   (viewer; trusted; links no parser)
                │                                        │
      document  │  "run to the next page"      one page  │  the same frames as for a PDF
                ▼                                        ▼
        mainsheet-ps-run  (confined)            mainsheet-pdf-render  (confined; as shipped)
        runs the program; writes each page      draws, selects, searches that page
        as a PDF into shared memory
                │                                        ▲
                └── viewer copies it, unread, into a ────┘
                    sealed document of its own
```

1. The viewer makes the shared memory, sealed in its size, and starts the runner, which locks itself down as every
   helper does.
2. The viewer says "go on". The runner runs one slice and answers; then it waits. It never looks for messages while it
   runs, for its confinement has no call to look with, and needs none.
3. When a page is done, the viewer checks the length, copies the bytes without looking at them (`pread`, as it does for
   pixels), and keeps them.
4. To show a page, the viewer puts its bytes into a sealed document and starts a PDF renderer on it, which takes about a
   millisecond (0.9 ms to ready, measured for PDF). A page that the renderer had to repair, or calls encrypted, or finds
   more than one page in, is refused: our writer makes no such thing.
5. From then on it is a PDF of one page. Zooming, dragging, selecting and searching are what they are today.

**What the runner can say**, each in a fixed frame:

| Frame | With |
|---|---|
| Ready | its open descriptors, as now |
| Size | the first page's size as the comments promise it, before the program runs |
| Not yet | — |
| Page | its length |
| End | why: finished, an error by its number, or which allowance was used up |

**One renderer at a time** (Eliminate). All would draw into the same framebuffer, so the old one is ended and gone before
the next starts. Which pages are poisoned, and how many renderers have failed, is counted for the document and not for
each page: after three failures the rest are placeholders, as in a PDF.

**Deadlines.** The runner has 5 seconds for a slice that should take 20 ms; the renderer has those it has now.

**When the window opens.** With the first page, or after a tenth of a second at the size the comments promise (US
Letter if none), so that a slow program does not look like a dead one. If the page then turns out otherwise, it is
fitted into the window, which does not change.

**Why two processes.** The first two reviewers found that one process for running and drawing does not work (§12). Apart:

- a crash while *drawing* costs one page, and a crash while *running* costs only the pages not yet reached. Nothing is
  ever run a second time;
- each has memory, work and deadlines of its own, and what the renderer does cannot change what the program sees;
- the window stays alive while a program runs: the runner is waited for beside the keyboard and the mouse. (While a page
  is being drawn it waits, as it does for a PDF.)
- a page can say nothing a hostile PDF could not say, and that is what the renderer was built to survive;
- the PDF interpreter and parser need no change, and the runner contains neither.

**Ways not taken.**

| Way | Why not |
|---|---|
| Draw straight to pixels while running | Zooming or going back runs the whole program again. Images, patterns, shadings and text would be built twice. |
| Run and draw in one process (draft 1) | The findings in §12. |
| A page format of our own, shared by PDF, PostScript and XPS | Cleaner in the long run, but 11,000 working lines would be taken apart first, for nothing a reader would see. |

**New crates:** `mainsheet-ps-lang` (the interpreter), `mainsheet-ps-page` (writes pages). **New programs:** `mainsheet-ps`
(the viewer) and `mainsheet-ps-run`. **Changed:**
`mainsheet-font` (a Type 1 font as a dictionary the program built), `mainsheet-filters` and the shared codecs
(§5, streams), `mainsheet-raster` (outlines of strokes and clips as paths, §6), `mainsheet-viewer` (documents of one
page each, an unknown number of pages, the runner in its event loop). The first three are in the PDF programs as well: no
step is done before the PDF corpus, attack classes and hostile files give what they gave before (Engineer).

**What the viewer never asks** a page made from PostScript: links, outline, layers, passwords (Eliminate). A program
that smuggled one into its page gains nothing.

## 5. The runner

**No recursion** (Eliminate). One loop over an execution stack of its own. Objects live in a table and are named by
number, so letting go of a million nested arrays recurses nowhere. Everything that walks a structure the program
built (`bind`, `==`, shadings, forms) uses a work list, and remembers where it has been. A structure is never copied out:
known entries are read one by one, and what is written is charged by the byte before it is.

**Memory** (Eliminate). The program's objects live in two blocks taken at the start, local and global, with a
bookkeeping of their own. `restore` cuts the local block back, and undoes from a journal what was changed in older
objects since the `save`; global objects stay, as the language has it. The journal counts as the program's memory. The
general allocator never joins freed blocks and rounds sizes up to a power of two, so nothing large goes through it: a
decoder writes straight into the page's shared memory and holds a small window. The shares are constants, and their sum
is checked when the runner is compiled:

| Share | Size |
|---|---|
| The program's objects, global ones, and the journal | 256 MiB |
| Fonts, the path, work lists, decoders' windows | 256 MiB, none in pieces over 16 MiB |
| The page being written, in the shared memory | 256 MiB |
| All finished pages, as bytes in the viewer | 1 GiB, each counted in whole 4 KiB and with 4 KiB on top; at most 10,000 |
| The renderer's memory, for a page from PostScript | 1 GiB, whatever is free |

Images that arrive as JPEG, fax, Flate, LZW or run lengths are passed on as they came; others are written as run lengths
where that is shorter. There is no garbage collector: the
hungriest of 391 real files used 9.5 MB without one (§13).

**Limits** that the program meets as ordinary PostScript errors: operands 100,000; execution depth 10,000; open
dictionaries 1,000; `save` 256; `gsave` 256; nested braces 1,000; filters on filters 32; a string or array 16 MiB; all
paths that are held at a time, in saved states and clips too, one million segments.

**Work** is counted in units of about a nanosecond, and charged *before* it is done, by what an operator will touch:
bytes, entries, points, curve steps. An operator that could be worse than linear is written so that it is not
(`search`), or charged for what it is. Allowances:

| Allowance | Units | About |
|---|---|---|
| One slice | 2^24 | 20 ms, 150 at worst |
| One page, for the program | 2^31 | 2 seconds, 20 at worst: a real plot needs 25 million steps (§13) |
| One page, for decoding its images | 2^31 | 2 seconds, 300 MB of image data |
| The document, both together | 2^36 | a minute, 10 at worst; some 80 pages of colour at 600 dpi |
| The document, under `--check`, `--render` and for thumbnails | 2^34 | 20 seconds, 2 and a half minutes at worst |

Decoding is counted apart because an ordinary scan needs it: to find where the program goes on, an image has to be
decoded to its end, and one Letter page in colour at 600 dpi is 101 MB, more than the program's half second. Every decoder
stops at the end of a slice, wherever its data comes from.

A page that uses up its allowance is shown as far as it came, and the program ends there. The document's allowance
and one page of running ahead mean that no file can keep a computer busy that nobody is using.

**Streams** (Engineer). A program reads images and fonts out of itself: `currentfile /ASCII85Decode filter
/DCTDecode filter`. The program goes on right behind the data, so every decoder must say exactly how much it took, and
must be able to stop halfway when its data comes from a procedure. It must also start *late*: a filter reads nothing
until it is read from, for programs make one, run on, and read the picture then (§13). Ours take a whole buffer today and say neither.
This is P1 work, tested with a word standing directly behind the data of each filter.

**Numbers** are 32-bit integers and single-precision reals, as Adobe's. **The device** says 1200 dots an inch, so that
programs that round their lines to whole dots move them by no more than 0.03 points.

## 6. From program to page

The writer has one function that paints, and it is given the *whole* state each time: path, matrix, colour, clip, line
style. It writes the differences. So a stale state cannot be expressed (Eliminate). "The same operators" is not enough,
for the two languages differ where it hurts:

| PostScript | How it is written |
|---|---|
| A path keeps its points when the matrix changes before `stroke` | Paths are held and filled in device space. To stroke, they are written through the inverse of the matrix at that time; under a matrix with no inverse a stroke draws nothing |
| `initclip`, `grestore` and `initgraphics` widen the clip; PDF can only narrow it | Clips are held as a stack; to widen, the state is closed and the clip written anew, charged by its size |
| An empty clip hides all that follows | A rectangle of no size, which PDFium, MuPDF and we all take so (measured) |
| `clippath`, `strokepath`, `charpath`, `flattenpath`, `pathbbox` hand geometry back to the program | Worked out in the runner at 1200 dots an inch: a stroker that makes outlines, and clips cut with each other as paths |
| Text | A Type 3 font of the glyphs the page uses, as outlines. Meaning, for selecting and searching, comes from glyph names; old TeX bitmap fonts have none, and their text is found only if their codes are letters |
| Type 3 fonts | Kept per glyph only after `setcachedevice`. After `setcharwidth` the procedure may draw something else each time, so it is run each time |
| Tints with a procedure, and CIE colours | The procedure is run when the colour is set. Tables only for images and shadings, of at most 65,536 entries |
| Images from a procedure | The data is read first |
| JPEG data | Passed on as it came if the image reads it directly; some programs decode it and read the pixels themselves |
| Glyphs kept from an earlier page | Written again into each page that uses them, with the pictures they are made of |
| Numbers | Never with an exponent, which PDF does not have: a turn by nearly nothing makes one |
| Halftones, black generation, overprint | No effect on a screen |

**Pages and their size.** A page is made at `showpage`, and at the end of the program if something was drawn since the
last one: many EPS files have no `showpage`. `copypage` makes one and leaves the drawing for the next. `BeginPage` and
`EndPage` procedures are run, as programs rely on them, and one that says no page is wanted is obeyed.

- EPS: `%%HiResBoundingBox`, else `%%BoundingBox`, also when it stands at the end; the drawing is moved there, and a
  box that is empty or not a number is not believed.
- Others: what the program sets (`setpagedevice`, `a4`, `letter`); else `%%DocumentMedia`,
  `%%DocumentPaperSizes` or `%%PaperSize`; else a `%%BoundingBox` of a page's size; else US Letter. `%%Orientation: Landscape` turns the page as it is shown.
- Comments are hints from whoever wrote the file. They decide no more than size and turning, never where a page is.

**What is a PostScript file** is written down once as a grammar, with test files that the dispatcher and the viewer both
have to judge alike: `%!` at the very start, or behind one Ctrl-D, or behind a printer header
(`ESC%-12345X` and lines that begin with `@PJL`), all within the first 1,024 bytes, which is what the dispatcher reads; or the DOS EPS mark, whose offsets are checked against the file's
length. `%PDF-` in the first KiB still means PDF.

## 7. Fonts

The part most easily underestimated. Programs do not only show text: they copy a built-in font, change its
encoding, read its boxes and widths, and lay lines out by them.

- Built-in fonts appear as the dictionaries programs expect (`Encoding`, `CharStrings`, `FontBBox`, `FontInfo`,
  `Private`), made from our stand-ins, with **Adobe's widths**, from a table checked against the published metrics. A
  wrong width shifts every line that is centred or justified.
- A font that is not there is replaced, as Ghostscript does, never an error.
- Resources (`findresource`, `defineresource`, categories) come in P1, for fonts and prologs load through them.
- Order: Type 1, Type 3 and the built-in ones; then Type 42, CFF and composite fonts, a milestone of its own.

## 8. Accuracy: what is the truth?

No source is enough alone, and each is weak in a different place:

| Source | Judges | Cannot see |
|---|---|---|
| Our PDF corpus turned into PostScript by `pdftops`, cairo and Ghostscript, compared with our picture of the PDF | The interpreter on hundreds of pages, against pictures PDFium and MuPDF have judged | Old prologs, built-in fonts. The drawing half is ours on both sides |
| Documents made with dvips, groff, gnuplot, R, matplotlib, Inkscape, LibreOffice and enscript, with the PDF each makes as its twin | What people's programs really wrote | Programs that are gone |
| Real old files, and all of the above, drawn by Ghostscript | Everything, by a second opinion | Ghostscript's own mistakes |
| Pages written from the language reference, with pixels worked out by hand | Each row of the table in §6 | What we did not think of |

- For every operator the report says which source reaches it. One that none reaches counts as **untested**.
- Where only Ghostscript speaks, the verdict says "one oracle", and the README's figure is given apart from PDF's.
- Ghostscript runs in an oracle container of its own, without network or repository. Its licence (AGPL) does not
  touch us: we neither link nor ship it.

## 9. Proving it bulletproof

- Everything in `plan.md` §5, for both processes: confinement proof, red helper, panic list, attack classes, planted
  bugs. The red helper learns to lie about pages: lengths, numbers, a page that changes while it is copied.
- **A page made by our writer that needs repair is a failure**, in every test and in the viewer (§4).
- **An attack class for each finding in §12**: pages without end, a needle in a long string, clips widened in a loop,
  structures that contain themselves, structures that share themselves, memory taken in every size, filters on filters.
- **Every collected file counts as hostile.** Ghostscript sees them only in its isolated container, and samples known to be
  malware not at all. The PDFs we make from malware are drawn by us only.
- **Exploits are kept under a neutral ending** (`.sample`), so that no desktop makes a thumbnail of one with a vulnerable
  Ghostscript. Malware itself is never committed, as now.
- **Fuzzing**: the scanner, each filter in small steps, programs from random bytes, programs put together from real
  operators with fitting operands, and the page writer, whose every page our strict reader must accept without repair.

## 10. First frame

Target: a simple EPS as fast as a simple PDF, plus two or three milliseconds for the second process, which cannot be
started before the page is there. The operators are a
table, not a program that is run at each start as Ghostscript's are. `tools/ttff` measures it from P2 on.

## 11. Milestones

| | Milestone | Done when |
|---|---|---|
| P0, **done 2026-12-27** (§13) | What could sink it | **The list of every operator in the language reference, each with its verdict: as specified, a constant, no effect, or not there.** Three spikes: a small interpreter and page writer that show one dvips, one gnuplot and one Illustrator-style file; the two processes with a page handed over; memory and work used by a 600 dpi scan and a 500-page file. And the survey: operators, fonts and memory in real files. Then D4, and this plan again |
| P1, **done 2026-12-27** | The language | Scanner, objects, memory, control, resources, and filters that say what they took; operator tests; attack classes; fuzzed |
| P2, **done 2026-12-27** | Drawing | The page writer, every row of §6 for paths and clips, geometry handed back, page sizes, the viewer with an unknown number of pages: first page on the screen |
| P3, **done 2026-12-27** | Fonts, first half | Type 1, Type 3, built-in fonts with Adobe's widths, re-encoding |
| P4, **done 2026-12-27** but for CIE's colours, which moved to P6 | Images and colour | All forms and filters, colour spaces, tints, patterns, shadings. **The first release**, with the dispatcher and the desktop entry |
| P5, **done 2026-12-27** but for `usefont` and `beginbfchar` in character maps, `CDevProc`, and `CIDFontType` 4 | Fonts, second half | Type 42, CFF, composite fonts |
| P6, **done 2026-12-27**: 766 pages of the corpus agree (`accuracy/postscript.txt`), 27 attacks laughed off, an EPS file presented 22.5 ms after the start where a PDF takes 20.2. CIE's colours stay the screen's: the four files that have some mean sRGB | Accuracy and hostile files | The corpus judged, exploits and malware laughed off, first frame measured |

## 12. Red-team record

Three independent reviewers, none told the reasoning behind the plan. Drafts 1 and 2 are kept with the working notes.

**Pass 1, 2026-12-27**, on draft 1, by two reviewers: one wrote hostile programs, one looked for wrong pages and for
costs not admitted. 29 findings, 5 of them
blockers. All were checked, and all but the one noted below changed the plan.

| Finding | Now |
|---|---|
| **Blocker.** `{showpage} loop` with work between kept a computer busy for hours while nobody looked | One page ahead, and an allowance for the document (§2, §5) |
| **Blocker, both.** The memory limits added up to more than there is, and freed blocks are never joined | Fixed shares, a block of its own for objects, two processes (§5) |
| **Blocker.** Running again after a crash misses the deadlines and loses the document | Nothing is run twice (§4) |
| **Blocker.** "Paths and clips: the same operators" is false: matrix before `stroke`, clips that widen, empty clips | The writer takes the whole state; the table in §6 |
| The page count depended on free memory; an error could show a false picture on the second run | Fixed limits (§3, §5) |
| Glyphs and tints from procedures that answer differently each time | Run each time, unless the program promised otherwise (§6) |
| Structures that contain or share themselves; a million nested arrays | Objects by number, work lists (§5) |
| Filters cannot say what they took, or stop | P1 work (§5) |
| Text of the generated PDF as a way in; the reader's repair scanning image data | One small PDF for each page, a renderer built for hostile ones, and no question it could abuse (§4) |
| Running and drawing did not fit in one deadline, and froze the window | Two processes, slices (§4, §5) |
| Operators worse than linear | Charged before, attack classes (§5) |
| Waiting programs, error names, constants, operators not listed, what counts as PostScript | §3, §6 |
| `clippath`, `strokepath` and others had no owner | §6, P2 |
| EPS without `showpage`; A4 and landscape files | §6 |
| What programs read from fonts; widths; resources; missing fonts | §7, and fonts in two halves |
| The accuracy plan tested the easy half | §8 |
| Exploit files and thumbnailers; "never given malware" cannot be known | §9 |
| The hand-made spike would have hidden the hardest finding | P0 |
| *Not taken:* a clip without any path was called a bug in our PDF renderer | PDFium and MuPDF differ there, and we do as PDFium does |

**Tried and not broken:** files, devices and pipes, given the allow-list; plain endless loops; 1200 dots an inch;
single precision; the budget for Type 3 text; that no better way than pages as PDF was found.

**Pass 2, 2026-12-27**, on draft 2, by a third reviewer, who also judged whether pass 1 had been answered or only
reworded. 16 findings, one a blocker; the two processes held. All 16 changed the plan.

| Finding | Now |
|---|---|
| **Blocker.** The runner was to look for messages between slices; its confinement allows no such call | It is told to go on, slice by slice; its frames and deadline are written down (§4) |
| An ordinary colour scan used up a page's allowance, and with it the rest of the document | Decoding is counted apart (§5) |
| 1 GiB holds few raw scans; the limit on pages had been lost, and each page cost a descriptor | More is kept compressed; 10,000 pages; bytes, not descriptors; said to the owner in D2 |
| Several renderers on one framebuffer; failures forgotten with each page; the event loop | One at a time, counted for the document (§4) |
| Draft 2 no longer asked the owner whether PostScript may load the PDF renderer | D1 |
| "The PDF renderer is not changed" was untrue for crates it shares | Said so, with a gate on the PDF results (§4) |
| `restore` undoes changes and spares global objects | Two blocks and a journal (§5) |
| The allocator's fault came back through decoders | They write into the page's memory (§5) |
| Replaced fonts, errors and used-up allowances could not be told | The Page and End frames (§4) |
| No window until page 1 was done | A tenth of a second (§4) |
| `--check` slower than the test that runs it; the dispatcher's 1 KiB; a name used twice; hidden writer bugs; the renderer's memory; the missing list of operators | §5, §6, §4, §9, P0 |

**Searching backwards** from the first page, with the end unknown, stops there and says so, rather than run the whole
program first.

## 13. P0: what was tried and measured (2026-12-27)

**The survey.** 391 files, old and new, by dvips (some 150), Acrobat, Illustrator, Photoshop, matplotlib, xfig, GIMP, gnuplot,
cairo, MetaPost, others and by hand: 286 from CTAN (at most two from a directory), 59 old papers from Netlib, and the examples and tests of
seven projects. `corpus/postscript.tsv` has their addresses and checksums; none is committed.

| Question | Answer |
|---|---|
| Is a garbage collector needed? | No. Run by Ghostscript with its own switched off, for up to 40 pages each, the median file used 2.9 MB and the hungriest 9.5, a good part of it Ghostscript's own |
| Which fonts? | 136 files ask for one of the 14 we have, 22 for one of the other 21 |
| Which filters? | ASCII85 50 files, run length 23, JPEG 15, sub-file 12, LZW 7, Flate and fax 2 each |
| Which operators? | 311 of the 342 in the reference manual's summary are named by some file |
| How much work is a page? | Median 31,000 steps, nine in ten below 365,000; one plot 25 million |
| How large is a page as PDF? | About 100 kB for old papers with bitmap fonts; 10,000 of them fit in 1 GiB. A 600 dpi colour page is 101 MB raw, 57 as it came |

**The spike.** A throwaway interpreter of 300 operators in Python, with the page writer of §6, ran all 391 files; the
renderer we ship drew its pages; and they were compared at 72 dpi, in boxes of 8 pixels, with Ghostscript's.

- 370 files ran to their end. Of 831 pages, 697 agree, 57 nearly (at most one box with ink in twenty differs), 51 do not.
- What differs is mostly hairlines (we draw at least a pixel, Ghostscript fades them) and what the spike leaves out: TrueType
  and composite fonts, patterns, shadings, some JPEG files. Nothing found speaks against the design.
- The page writer as a function of the whole state held: no page was wrong for a matrix, clip or colour gone stale, as far as
  the differing ones were looked at.
- It found four things the plan did not have: filters that start late, glyphs that carry their pictures from page to
  page, JPEG data that a program decodes itself, and numbers with exponents. They are in §5 and §6 now.
- A page handed to a viewer and renderer started anew is drawn in 31 ms (median, at 96 dpi).

**Not tried:** the runner as a confined process of its own (P2 builds it), and Ghostscript's agreement at higher resolutions.
