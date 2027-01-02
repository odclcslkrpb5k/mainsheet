<p align="center"><img src="svg/mainsheet.svg" width="128" height="128" alt="Mainsheet logo"></p>

# Mainsheet

A paranoid, fast, accurate document viewer for Linux (X11), written from scratch in Rust. It reads
PDF, PostScript (EPS too) and XPS, with EPUB to follow.

In priority order, it aims for:

1. **Bulletproof.** Open any known malicious PDF and laugh it off. Every document is parsed and
   drawn by a helper process that can make no system calls except reading and writing its three
   standard streams and exiting; the viewer checks that confinement before the helper may read a
   byte, and survives whatever the helper does.
2. **Fast to first frame.** Keep the time from launch to the correct page on screen as short as it
   can reasonably be.
3. **Accurate.** Match the consensus of PDFium and MuPDF, measured page by page.

## Status

**Pre-alpha: it opens PDFs and shows their vector graphics, text, gradients and images, JPEG,
JPEG 2000, fax and JBIG2 included, with transparency, and annotations. Encrypted files open, and one that needs a password asks for it.** A page that uses something not drawn says so in the window title. M0–M6 are done. The design is in
[docs/plan.md](docs/plan.md).

XPS and OpenXPS (2026-12-28), a first release:
- **One confined program reads and draws it**: no part of the PDF renderer is loaded for an XPS file, and a PDF loads
  nothing of XPS.
- **A file that could be read as two different documents is refused**, and a page is drawn whole or not at all: an XPS file
  is a zip of XML pages, and both leave room to show one reader what another never sees. Only a picture or a font that is
  missing, broken or of an unknown kind is stood in for by a grey box, and the window's title says so.
- **54 of the 58 pages that Microsoft published with its own pictures of them come out like those** by a strict measure (MuPDF
  has 42, libgxps 38). What is left is tiny letters, which Microsoft draws heavier, and a row of pixels in a gradient.
- Shapes, strokes, letters, gradients, drawings and pictures as brushes, opacity masks; JPEG, PNG and TIFF with their
  resolutions, profiles and opacity. Links, the outline, selecting and searching work as in a PDF. Not yet: JPEG XR pictures.
- **Digital signatures are not checked**, and nothing is said about them.

PostScript and EPS (2026-12-27):
- **A PostScript file is a program, so it is run**, by a second confined process that can do no more than the first: it
  has no files, no clock and no way out, a fixed heap, and an allowance of work for each page and for the document. It
  writes every page as a small PDF of one page, and the renderer that PDF has draws that.
- **766 of some 820 pages from 391 real files agree with Ghostscript's**, 20 nearly, and 18 differ, ten of
  them for Asian fonts that we have a stand-in for and it had not ([page by page](docs/accuracy/postscript.txt)). The files are by dvips, Illustrator,
  Acrobat, FrameMaker, gnuplot and others. The first page takes 38 ms in the middle, from the command to a finished image.
- **Fonts of every kind that programs bring**: Type 1, Type 3, TrueType, CFF, and those of Chinese, Japanese and Korean
  text with their character maps, across and down the page; such a font that is only named is stood in for.
- The 35 fonts that every PostScript printer has are there: TeX Gyre's shapes, each glyph as wide as Adobe's own metrics
  say.
- **27 PostScript attacks, 27 laughed off**: every published exploit of Ghostscript we found, and what a printer
  exploitation kit prints. They join the 405 PDFs below. An independent reviewer then wrote 47 programs against the
  interpreter; what those broke is fixed, and among the tests.
- Colours by CIE's measures are taken for the screen's; that is what they were in every file we have that uses one.

Stand-in fonts (2026-12-24):
- **A font a document names but does not embed is drawn as PDFium draws it, with PDFium's own
  fonts.** The 14 standard fonts, Symbol and ZapfDingbats included, have one each, and every test
  page set in them has its ink where PDFium's has. For any other name there are two adjustable
  fonts, sans and serif, that take the weight the document states and the width it gives each
  character, so the text fills the space it was laid out for. Characters those lack (Greek,
  Cyrillic, Polish) come from the Liberation fonts.
- Chinese, Japanese and Korean text whose font is not in the document is drawn in Droid Sans Fallback,
  in one style. It is 5 MB of the renderer, none of which is read before a page needs it.
- **The accuracy check now sees small text.** It masks edges, where renderers rightly differ, and
  small text is nothing but edges: a page with the wrong letters could pass. Each page's ink is now
  also compared box by box with nothing masked. That found two old faults, a lost text colour and an
  undrawn glyph, both fixed; the scores since are against the stricter check.

What M4 established:
- **Text is drawn.** TrueType, CFF (bare and in OpenType), Type 1 (including PFB and `eexec`)
  and Type 3 fonts, simple and composite (CID fonts with embedded CMaps), every text operator and
  render mode, text as a clipping path. Fonts a document does not embed are drawn with
  bundled stand-ins (since M6, PDFium's own; see below); the window title says when one stood
  in. Vertical writing is
  drawn since M8. The predefined Chinese, Japanese and Korean CMaps
  are there since M8, half a megabyte that stays out of memory until a document names one; what is not is a
  font with their glyphs, so text in one that the document does not embed can be found but not seen.
- **Every font reader is written here and held to the same bar.** Fonts are programs: CFF and
  Type 1 glyphs run in small interpreters. Each has depth limits and a fuel allowance, a page's
  glyph caches share one bound, and a font that loops, recurses, lies about its lengths or
  floods its tables is stopped and reported. An independent review found six ways a hostile font
  could take far more time or memory than its budget paid for; all are fixed and tested. Each
  reader is tested against an encoder written from the font specification, and mutation testing
  leaves 7 of 838 changes to the readers uncaught, each judged unobservable.
- **The first accuracy score.** Of the 320 pdf.js test-corpus pages, **90 match both reference
  readers** (MuPDF and PDFium) at 72, 150 and 300 dpi, up from 20 at M2, and **none fails**.
  Two more match one reader exactly where the two disagree on small hinted text (Mainsheet
  draws unhinted, like MuPDF). The other 226 pages use something not drawn yet (images,
  annotations, shadings) or a substitute font, whose shapes differ from the references' own
  substitutes by design, so they are not judged yet
  ([verdicts](docs/accuracy/raster.txt)).
- **Still laughing it off.** The 405 known-hostile documents, with fonts now drawn: none
  crashed or hung the viewer, no helper died ([verdicts](docs/accuracy/laugh-off.txt)).

What M3 established:
- **A viewer you can run.** `mainsheet file.pdf` opens a window at the page's printed size and
  shows it; Page Up/Down, Home/End, the arrows and the wheel move, `+`, `-` and `0` zoom (only
  what shows is rendered), `q` quits.
- **The document never meets the viewer.** The viewer links no parser. It seals the file into
  a memory file and starts the helper; the helper locks itself down, and only once the viewer
  has seen the lockdown in `/proc` does it say go. Pixels come back through shared memory the X
  server reads directly, never copied.
- **The viewer survives a hostile helper.** A deliberately misbehaving helper (unconfined,
  silent, flooding, lying about sizes or ids, sending garbage, hanging, crashing on one page or
  every page) is killed at its deadline; the page it was drawing shows a placeholder and the
  others still render, with at most three restarts per document.
- **405 known-hostile documents, 405 laughed off, now end to end.** The same 100 live malware
  samples and research corpora, through the shipped viewer and its confined helper: 1,422 pages
  rendered, none failed, no helper died ([verdicts](docs/accuracy/laugh-off.txt)).
- **A full Letter page is on screen some 20 to 40 ms after launch** (medians of rounds of 20 launches;
  measured again on 2026-12-25, when the first release and the newest did the same. Of that the page
  takes about 4 ms once the document is open, and most of the rest is the X server's and the window
  manager's; under Xvfb with the xfwm4 window manager, measured from outside by grabbing the
  screen). The page is rendered while the window manager maps the window, and shown on the first
  expose. The gate pins the counters behind that: one round trip to the X server before the
  window maps, and one frame presented.
- **A safe page renderer for other programs.** `mainsheet --render --size 256 --output
  thumb.png -- file.pdf` renders a page through the same confined helper without a window;
  releases include a file-manager thumbnailer, off until you turn it on.

What M2 established:
- **Vector graphics draw like the reference readers.** Paths, curves, fills under both rules,
  strokes with every cap, join and miter limit, dashes, clipping, transforms, page rotation,
  form XObjects and device colour are drawn with exact-area anti-aliasing and compared with
  MuPDF and PDFium pixel by pixel (edges masked, CIEDE2000 on the rest). On 21 test pages
  written for this, 19 match both; on the other two the references disagree with each other,
  and Mainsheet follows the PDF specification. Every vector-only page of the pdf.js corpus
  (20) matches both; none fails ([verdicts](docs/accuracy/raster.txt)). Pages with text or
  images are not judged yet: fonts are M4, images M5.
- **A page's work is budgeted honestly.** Every operator, byte, segment, cell and pixel draws on
  a per-page budget whose unit costs about a nanosecond whatever the page does: 18 attack
  classes (form fan-out, comment floods, sub-pixel dashes, nested clips, ...) are run until
  they run out, and the gate fails if any spends a unit more than 6 times slower than the
  middle class. A page that runs out stops, keeps what it drew, and says so.

What M1 established:
- **Mainsheet reads the structure of real PDFs as the reference readers do.** On 211 test
  documents from the pdf.js project, many of them broken on purpose, the page count and the size
  of every page match MuPDF and PDFium on 206. Two are refused by every reader alike. On two the
  references disagree with each other, and Mainsheet follows the PDF specification. One is
  encrypted with a password nobody has. None fails ([verdicts](docs/accuracy/structure.txt)).
- **It's written from scratch, including decompression,** with no third-party code on any path
  that touches a document. Damaged files are repaired by scanning, as other readers do.
- **Hostile input is bounded.** One meter per document charges every byte read, decoded or
  walked, so total work is linear in the file's size whatever the document asks for. Two
  independent adversarial reviews tried to break that; each attack they found is now a
  regression test with a time bound (21 of them). 18 attack *classes* are checked to cost the
  same per byte at every size. Fuzzing, property tests and mutation testing check every decoder;
  an 8-hour soak on 11 cores (about 1.6 billion inputs, seeded with the hostile corpus) found
  no crash, hang or memory blow-up.
- **405 known-hostile documents, 405 laughed off.** 100 live malicious PDFs from MalwareBazaar,
  qpdf's OSS-Fuzz crash reproducers and the "Portable Document Flaws 101" research suite
  (denial of service, disclosure, manipulation, exploits) all open or are refused cleanly, the
  slowest in about 1 s ([verdicts](docs/accuracy/hostile.txt)).

What M0 established:
- **The render helper's confinement works and is cheap.** A seccomp filter leaves it only
  read/write on fds 0–2 and exit, and the gate proves 14 cases on every run. Opening a file,
  opening a socket, `getrandom` and writing to another fd are each killed; panics are contained.
  The helper is confined and ready 0.9 ms after spawn.
- **An X11 window shows a full page about 13 ms after launch** under Xvfb with a real window
  manager, before shared-memory presentation, which should cut most of the rest.
- **Both accuracy oracles render the first 13-document corpus** in an isolated container with no
  network.

| Milestone | What | State |
|---|---|---|
| M0 | Tooling: Docker dev and oracle images, the `./check` gate, the sandbox proven, startup baseline | done |
| M1 | PDF syntax: lexer, xref and repair, object streams, filters | done |
| M2 | Raster core: paths, anti-aliasing, strokes, clipping, device colour | done |
| M3 | First photons: viewer, sandboxed helper, headless rendering, first release | done |
| M4 | Fonts: TrueType, CFF, Type1, Type3 | done |
| M5 | Images, colour and shadings: JPEG, CCITT, JBIG2, JPEG 2000, ICC | done |
| M6 | Transparency: groups, soft masks, blend modes, knockout; transfer functions | done |
| M7 | Encryption, annotations, links, outline, text selection and search | done |
| M8 | Accuracy and performance | done |
| Then | PostScript/EPS ([the plan](docs/plan-postscript.md)), then XPS, then EPUB ([the plan](docs/plan-epub.md)) | PostScript is done; XPS ([the plan](docs/plan-xps.md)) shows its pages, and they can be read; for EPUB there is a viewer that shows whole books, with links, contents and search, which is not released yet: drawings, fixed pages, larger letters and a review from outside are still to come |

The accuracy score is the share of test pages that match both oracles: 257 of 454 now (57%), 0
failing. On 171 more the oracles disagree and Mainsheet sides with one or with the specification;
most of those are set in fonts the document does not embed, where Mainsheet matches PDFium. The
other 26 use something not drawn yet, or cannot be read by anyone. The score grows as each milestone
lets more pages be judged.

## Major choices

| Choice | Why |
|---|---|
| **We write everything except the X11 layer**: parser, decoders, fonts, colour, rasterizer and crypto | By design, every byte of a document passes only through code we hold to our own bar: no `unsafe`, no panics, and lints that check bounds and overflow. Third-party code is limited to the trusted UI side, which never touches document bytes. |
| **Rust**, current stable | It rules out the memory-safety bugs that most PDF exploits use, and it has no garbage collector or runtime to slow startup. C, C++ and Zig are not memory-safe. Go, Java and .NET add GC pauses and startup cost. Ada/SPARK came a close second. |
| **One pair of binaries per format** (`mainsheet-pdf`, `mainsheet-ps`, `mainsheet-xps`) behind a `mainsheet` dispatcher script | Each binary loads only what its format needs: showing a PostScript file never loads an HTML engine. The viewer half contains no parser, and the renderer half contains no display code. |
| **A renderer helper under a minimal seccomp filter** | Exploits need system calls to do damage, and after setup this process may only read and write its three standard streams and exit. It can't open files, reach the network, map memory or start programs. If it crashes, that page shows a placeholder and the viewer carries on. The plan was the kernel's strict mode, but M0 found the kernel refuses it in any process already under a filter (containers, many desktop launchers), and the custom filter is tighter anyway. |
| **The helper is a static musl binary** | It starts about 0.35 ms faster than glibc (no dynamic loader) and behaves the same under the filter. |
| **Features removed on purpose**: JavaScript, XFA forms, launch, submit and import actions, embedded files, 3D and rich media, network access, saving | Most PDF exploits live in these features. Fillable forms are out too: use another viewer for those. |
| **No GUI toolkit** (x11rb directly) | A sibling app measured 70 ms to first frame without a toolkit, against 221 ms with GTK 4, and 3 shared libraries against 111. |
| **PDFium and MuPDF as the accuracy standard** | Both run headless in Docker. Where they agree, that is the truth; where they disagree, we decide case by case against the PDF specification. They are test tools only, never shipped. |
| **Formats in the order PDF, PS/EPS, XPS, EPUB** | This orders them by how much of the drawing code each one reuses. EPUB needs an HTML/CSS layout engine, the biggest attack surface, so it comes last and is limited to a strict subset with no scripting. |
| **No CI. A local gate and signed releases** | One command, `./check`, gates every push. Releases are built in a pinned container and published with signed checksums, which protect the release files from tampering. |

## Install

On Ubuntu 26.04 (x86_64), into `~/.local`, without root:

```sh
curl -fsSL https://raw.githubusercontent.com/odclcslkrpb5k/mainsheet/main/install.sh | bash
```

The installer checks the release's signed checksums and refuses anything that does not verify.
It never makes itself your default viewer or turns on thumbnails; it prints the commands for
both, for you to run if you choose. `MAINSHEET_UNINSTALL=1` removes what it installed.

## Use

```sh
mainsheet document.pdf                                        # view it
mainsheet --render --output page.png --page 3 --dpi 150 -- document.pdf   # one page as PNG
mainsheet --render --size 256 --output thumb.png -- document.pdf          # a thumbnail
mainsheet --check -- document.pdf                             # render every page, report
```

Keys: Page Down / Space and Page Up / Backspace turn pages, Home and End go to the first and
last, the arrows and the mouse wheel scroll (and turn pages at the ends), `+` and `-` zoom, `0`
fits the page, `q` or Escape quits. While a page is larger than the window, drag it with the mouse. The
title says the page and the zoom, in percent of the printed size. Over a link it says where that leads: a
click goes there, or opens an `http`, `https` or `mailto` address with `xdg-open`, exactly as the title
shows it. Nothing else a document may ask for is done. `o` shows the document's outline beside it, where
a click or the arrow keys turn to an entry's page. Alt+Left, or the mouse's thumb button, goes back to where a
link, the outline, a search, Home or End was followed, and Alt+Right there again.

`t` keeps your place in this document: it opens at the page you left the next time, and the title says "place kept".
Pressed again, it forgets it. Unless you ask for it nothing is written down; for each document you ask for it is one line in
`~/.local/state/mainsheet/places`: the file's size, a fingerprint of its contents and the page, no name, for the last 200.
Someone with your home folder and the same document could tell by it that you opened that one.

`l` lists the document's layers, if it has any: a click, Space or Enter shows or hides one. Nothing of that is
written to the file.

To select text, drag over it; on a page larger than the window hold Shift, since a drag alone moves the page.
Held past the window's edge, the selection brings in more of the page.
Two presses take a word, three a line. What is selected can be put in elsewhere with the middle button, and
Ctrl+C copies it to the clipboard. `/` or Ctrl+F asks what to find: Enter goes to the next place, as do `n`
and `N` (back) in the page's window. Case, line ends and hyphens at them do not matter. `--render` writes PNG unless the output ends in `.ppm` or
`--format ppm` is given; `--output -` writes to stdout (never to a terminal).

The thumbnailer follows the freedesktop thumbnailer convention (tumbler, KDE, GNOME). It is not
yet tested with any file manager; GNOME runs thumbnailers in its own sandbox, which may not see a
program installed under `~/.local`.

## Development

You need only Docker. Everything else runs in a pinned container.

```sh
./check                        # the one gate (21 steps); stamps the tree so it can be pushed
./dev cargo test               # any command, in the dev container
./dev prove-checks             # plants one bug per control; each must fail the gate at its step
./dev tools/fuzz 60            # fuzz every target for 60 s each
tools/soak 8h                  # fuzz every target at once for hours: all cores but one, memory capped
./dev tools/corpus-fetch --hostile && tools/hostile-check   # judge the known-hostile set, offline
tools/malware-fetch 100        # add live samples from MalwareBazaar (needs a key; see the tool)
./dev tools/corpus-fetch       # fetch the accuracy corpus (by sha256) into .cache/corpus
tools/oracle-render IN OUT     # render PDFs with MuPDF and PDFium in an isolated container
tools/raster-check corpus/raster .cache/corpus   # judge our renders against both, pixel by pixel
./dev tools/xrun CMD           # run CMD under Xvfb with a window manager (as the gate does)
./dev tools/ttff 30            # time from launch to the final frame on screen, 30 runs
tools/host-settings            # check the GitHub settings against docs/host-settings.md
tools/docker-clean             # remove this project's obsolete Docker images and build cache
```

Mainsheet cleans up after itself in Docker. Every image build removes the images it replaces and
their build cache, and nothing belonging to other projects is touched. Build output stays under
`.cache/`, which is safe to delete.

The design is in [docs/plan.md](docs/plan.md), house-standard conformance in
[docs/conformance.md](docs/conformance.md), and dependency justifications in
[docs/dependencies.md](docs/dependencies.md).

## License

MIT. See [LICENSE](LICENSE).
