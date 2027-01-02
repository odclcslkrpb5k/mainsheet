# Mainsheet design plan

Status: approved 2026-12-18 after one red-team pass. This file is the design; `README.md` is the
public summary. Rungs refer to the Hierarchy of Defect Controls: Eliminate > Substitute > Engineer >
Administer > Protect.

## 1. What it is

A document viewer for Linux (X11, Xubuntu 26.04, x86_64). PDF comes first, then PostScript/EPS,
then XPS, then EPUB.

## 2. Targets, in order

When targets conflict, the higher one wins.

1. **Bulletproof.** Mainsheet can open any known malicious document and come to no harm. Section 5
   defines that and §9 gates it.
2. **Time to first frame.** As short as reasonably possible from exec to the first *final*, correct
   frame on screen. Interim low-resolution frames don't count toward this number.
3. **Accuracy.** Pages should match the consensus of PDFium and MuPDF (§8).

## 3. Major decisions

| Decision | Choice | Rung, and why |
|---|---|---|
| How much we write | Everything except the X11 layer | **Substitute.** Every byte from a document goes only through our own code, which has no panics and no `unsafe` (§6). |
| Language | Rust, current stable (1.100.1), edition 2024 | **Substitute.** It removes memory-unsafety, the defining class of PDF bugs. It has no GC and no runtime start-up cost. |
| Formats | PDF → PS/EPS → XPS → EPUB | Ordered by how much of the imaging model each one reuses. EPUB, with the largest attack surface, comes last. |
| Binaries | Two binaries per format plus a `mainsheet` dispatcher script | Each binary loads only what its format needs (§4). |
| Toolkit | None; `x11rb` with MIT-SHM | A sibling project measured 70 ms against 221 ms for GTK4. The cost is no fillable forms. |
| Sandbox | A render helper confined by a seccomp filter that allows only read and write on fds 0–2 and exiting (M0: strict mode is impossible inside an existing filter) | **Eliminate.** The helper has no syscalls left to abuse (§5). |
| Gold standard | PDFium + MuPDF consensus, used only for testing | One oracle would pass its quirks on to us; two that agree make a stronger ground truth. |
| CI and shipping | No CI. A local gate, and signed releases built on the workstation | This is the family pattern, with a signature that protects the release files (§10 gives its limits). |
| Licence | MIT | Matches the sibling projects. The oracles are never distributed. |

Alternatives that were rejected:

- **Using hayro instead of writing our own:** it would cap our accuracy and decide our design.
- **Owning the X11 layer too:** a large cost, and no security gain, because that layer never sees
  document bytes.
- **C, C++ or Zig:** not memory-safe.
- **Go, the JVM or .NET:** they add GC and runtime start-up cost.
- **Ada/SPARK:** the runner-up. It is strong for proofs, but it loses on ecosystem and on reuse of
  the family's tooling.
- **Wuffs:** it emits C.
- **GTK:** slower start-up, and about 111 shared libraries against 3.

## 4. Architecture

```
mainsheet  (strict bash)
  open file once on fd 3 → first 1 KiB as hex via od /dev/fd/3 → exec mainsheet-<fmt> --stdin <&3
  │
  ▼
mainsheet-pdf  (UI; trusted; links viewer + display + ipc + sandbox crates; NO parser crates)
  1. seal the document into a memfd; make the framebuffer memfd (8192² × 4, sparse, size-sealed)
  2. spawn the helper (before X connect): doc memfd on stdin, socket on stdout, pipe on stderr,
     framebuffer on fd 3
  3. connect X (one round trip), wait for READY, verify /proc/<helper>/status: one seccomp filter
     more than the viewer; send GO
  4. open the window at its final size; the helper renders page 1 while the WM maps it; present
     from the framebuffer via MIT-SHM AttachFd on the first Expose
  │  fixed 32-byte IPC frames, one request at a time, each under a deadline;
  │  helper death = EOF on the socket (it cannot close descriptors under its filter)
  ▼
mainsheet-pdf-render  (untrusted after GO; NO X code; single-threaded; static musl)
  pre-lockdown: close_range, map framebuffer from fd 3, close it, reserve the heap arena, map the
                doc, rlimits, no_new_privs, PDEATHSIG, oom_score_adj, probe fds, warm the
                unwinder → seccomp filter
  then: parse → interpret → rasterize viewports into the framebuffer (BGRX) under per-page fuel
```

**Headless rendering (M3, owner request).** `mainsheet --render --output OUT [--page N]
[--dpi N | --size PX] FILE` runs the same viewer and confined helper without a window and writes
the page as PNG or PPM: a safe page renderer for other programs, and thumbnails. The viewer reads
the pixels back with `pread` (it never maps memory the helper can write) and only the viewer
writes the file. A freedesktop `.thumbnailer` ships with releases but is not enabled: a
thumbnailer runs on every PDF a file manager lists, so turning it on is the user's choice, and
the installer prints the command.

**Planned crates.** Shared crates are linked statically into each binary.

| Crate | Purpose | Touches document bytes |
|---|---|---|
| `mainsheet-bytes` | Bounded, checked reader primitives | yes |
| `paranoid-sandbox` (its own repository since 2026-12-28, kept by this project) | Lockdown, arena allocator, memfd and seals, raw exit, and **every** `mmap`, including the viewer's and display's view of the framebuffer. This is the only crate with `unsafe` of any size: it uses `unsafe_code = "deny"`, because `forbid` can't be overridden by `#[expect]`, and the gate counts each `#[expect(unsafe_code, reason)]` | no |
| `mainsheet-ipc` | The viewer–helper protocol: fixed frames, fuzzed | yes (helper output) |
| `mainsheet-display` | x11rb window, MIT-SHM, input. The only crate allowed to use x11rb | no |
| `mainsheet-viewer` | Helper supervision, navigation, zoom, layout, chrome, `--check` and `--render`. Shared by every format's viewer (planned as `mainsheet-ui`) | no |
| `mainsheet-raster` | Paths, anti-aliased coverage, strokes, clipping, compositing, blend modes | no (geometry only) |
| `mainsheet-color` | Colour spaces, ICC subset, functions | yes |
| `mainsheet-font` | TrueType (unhinted), CFF, Type1, Type3 glue | yes |
| `mainsheet-cmap` | Character maps of composite fonts, the predefined ones and a document's own, for PDF and PostScript | yes |
| `mainsheet-filters` | a85, ahx, rl and the predictors, and the way to the shared codecs (flate, brotli, lzw, ccitt; dct from the interpreter) | yes |
| `mainsheet-jbig2` | JBIG2 (ITU-T T.88) | yes |
| `mainsheet-jpx` | JPEG 2000 (ITU-T T.800) | yes |
| `mainsheet-mq` | The arithmetic decoder of JBIG2 and JPEG 2000 | yes |
| `mainsheet-crypt` | RC4, AES, MD5, SHA-2, for decryption only | yes |
| `mainsheet-pdf-syntax` | Lexer, objects, xref and repair, object streams | yes |
| `mainsheet-pdf-interp` | Content streams, resources, graphics state | yes |
| `mainsheet-ps-lang` | The PostScript language: scanner, objects, memory, control, files and filters (`plan-postscript.md`) | yes |
| `mainsheet-ps-page` | Writes what a PostScript program draws as a PDF of one page | yes |
| `mainsheet-ps-run` | The confined program that runs a PostScript document, page by page | yes |
| `mainsheet-ps` | The PostScript viewer: the shared viewer, that program, and the PDF render helper | — |
| `mainsheet-pdf`, `mainsheet-pdf-render` | The two PDF binaries | — |
| `mainsheet-zip` | Zip files with one meaning only (`plan-xps.md` §5) | yes |
| `mainsheet-xps-syntax` | The package of an XPS document, its markup checked against the schema, values | yes |
| `mainsheet-xps-page` | Draws the pages of XPS, and reads their letters and links | yes |
| `mainsheet-picture` | JPEG and PNG pictures of XPS and EPUB, in the colours of the screen | yes |
| `mainsheet-epub-syntax` | The package of a book, its contents, and a chapter as a tree (`plan-epub.md`) | yes |
| `mainsheet-css` | Style sheets, selectors, and which rule wins | yes |
| `mainsheet-epub-page` | Lays chapters out, cuts them into pages, and paints them | the tree and the styles |
| `mainsheet-text` | Letters and their places into words and lines, selecting, searching: for every format | letters and places |
| `mainsheet-xps`, `mainsheet-xps-render` | The two XPS binaries | — |
| `mainsheet-epub`, `mainsheet-epub-render` | The two EPUB binaries; not released yet | — |
| `mainsheet-ask` | Asks for a document's password, for every format's viewer: the one program with a GUI toolkit | — |

**Images (M5).** `mainsheet-pdf-interp` reads an image's samples, decode array, colour space
and masks (stencil, explicit, colour key, soft with matte) once per object. To draw it, it builds
a tile: only the part of the image that can show through the clip, converted to RGB with an
opacity and box-filtered by exact overlap to about the size it is drawn at, so an image drawn
small is smoothed and a huge image magnified costs only what shows. `mainsheet-raster` paints
the tile with MuPDF 1.27's sampling, copied exactly (its 14-bit fixed-point positions and
truncations): nearest sample, or a bilinear blend when the image is enlarged or turned but not
enlarged more than twice (unless `/Interpolate`). An image whose sides stay parallel to the
device's axes is first fitted outward to whole pixels, as MuPDF does, so its edges are sharp
and neighbouring images leave no seams; any other image gets anti-aliased edges. Sampling
starts from the page's origin (or a rectangular clip), never from what is visible, so a
viewport is exactly that part of the whole page. Every sample read, colour table entry and
pixel painted is charged to the page's budget before it is done, and tiles are allocated
fallibly.

JPEG data is decoded by `paranoid-jpeg` (the shared paranoid-codecs repository, decided
2026-12-20) at the smallest DCT scale that still covers the device pixels it is drawn over,
and kept per scale in a page-wide cache. The decoder meters its own work step by step; it is
allowed what the page has left and the page pays what it reports, whatever the outcome. Its
memory is bounded from the frame before it starts. Both oracles decode with libjpeg-turbo,
which `paranoid-jpeg` matches exactly. CCITT fax data is
decoded by `paranoid-ccitt`, from the same repository, as an ordinary stream filter (`mainsheet-filters`):
its output is plain rows of bits, so images, masks and inline images need nothing of their own. The
rows wanted are the image's height, whatever `Rows` says, and rows that are not there read as
zeros, as both oracles have it (measured 2026-12-21).

JBIG2 data is decoded by `mainsheet-jbig2`, written here from ITU-T T.88: generic regions (arithmetic and
fax coded), refinement, symbol dictionaries and text regions (arithmetic and Huffman coded), patterns and
halftones, striped pages. Its output is plain rows of bits too, turned to PDF's polarity. The page is made
the size PDF says the image has, whatever the data says, as PDFium does; a damaged segment costs itself and
what builds on it, and the rest of the page is drawn. Two things are refused, and named as such: the
template of twelve adaptive pixels and coloured regions, neither of which any writer of PDF is known to
use. Every bitmap is counted against one limit before it is made (128 MiB together), and so is whatever a
segment keeps for later ones; work is metered per pixel, row, code and segment, and
`crates/jbig2/tests/meter.rs` proves a unit costs about the same whatever a file does. The proof of
correctness is the SerenityOS project's suite: one picture coded through each feature of the standard, 116
files that must all give it bit for bit (`crates/jbig2/tests/suite.rs`).

JPEG 2000 data is decoded by `mainsheet-jpx`, written here from ITU-T T.800: JP2 files and bare codestreams,
every progression and coding style, both wavelets, regions of interest, tile-parts and packed headers. Refused
and named: the high-throughput coding of part 15. JBIG2 and JPEG 2000 share an arithmetic decoder,
`mainsheet-mq`. An image is decoded at half its size, or a quarter, as often as that still covers the pixels it
is drawn over, or as it must be to fit in 192 MiB. Rounding is OpenJPEG's, which both oracles use. The measure
(2026-12-22): against the ISO conformance suite (T.803, fetched and not committed, its licence allowing only
such use) every lossless component is exact, and the lossy ones of eight bits are off by at most 2 levels, but
for one file by 15; against the
oracles, 87 of 94 pages made of that suite and SerenityOS' agree with one of them to within one level in every
pixel, nothing masked. SerenityOS' suite is committed: 37 files that must give one picture
(`crates/jpx/tests/suite.rs`). PDF's rules: a `/ColorSpace` entry wins over the file's own, a palette gives way
to an `Indexed` space, and opacity in the file counts only where `/SMaskInData` says so. Such images are smoothed
however far they are enlarged, as both oracles do.

A dense JPEG 2000 scan takes more work than any page's drawing, so its decoding has an allowance of its own
(`Options::codec_budget`, 2^31 units a page, about four seconds): an image it does not suffice for is left out
and named, and the page goes on.

**Colour (M5 stage 3).** The truth for colour is `PDFium`, which manages colour, checked against
textbook conversions; the `MuPDF` build used as an oracle has no colour management (colour
probes, 2026-12-21). `mainsheet-color` holds it:
- CMYK as `PDFium` and Acrobat show it, through `PDFium`'s Adobe-like CMYK-to-sRGB table
  (generated from its source by `tools/gen-color-tables`) and its fixed-point interpolation, not
  ISO 32000-2's §10.4.2.4 formula (owner, 2026-12-21);
- functions of types 0, 2, 3 and 4, ported from `PDFium`'s (single precision, its sampled
  interpolation one input at a time, its PostScript engine: 100 values, procedures nested at
  most 128 deep, no loops), with each evaluation's cost known when the function is built and
  charged before it runs; Separation (`None` paints nothing; a missing or unusable transform
  puts the tint in every component, as `PDFium` does) and `DeviceN` through them. A colour is
  converted once when it is set, so a costly transform is not re-run for every fill;
- Lab and `CalRGB` as `PDFium` converts them (`mainsheet_color::cie`): its sampled sRGB curve,
  Lab against its fixed white whatever the space's white point, `CalRGB` through gamma, matrix
  and a white-point matrix without chromatic adaptation; a `CalRGB` image's samples taken as
  RGB, and a Lab image's bytes decoded by `PDFium`'s fixed rules. `CalGray` stays `DeviceGray`,
  as both oracles draw it. Each needs a valid white point. An Indexed lookup is scaled into its
  base's component ranges;
- ICC profiles of the matrix-and-curve kind (`mainsheet_color::icc`: RGB with three colorants
  and curves, grey with one; `curv` and `para` curves), converted as lcms2 converts them for
  `PDFium` (perceptual intent into sRGB, which for such a profile is colorimetric), in single
  precision where lcms2 uses fixed point (within a level). A fill colour's components are
  truncated to bytes first, as `PDFium` hands them to lcms2. Anything else (table-based
  profiles, a profile disagreeing with `/N`, damage) is drawn as `/N`'s device space (owner:
  table-based profiles later, if the corpus needs them).

**Shadings (M5 stage 4).** All seven types, under `sh` and as shading patterns in fills, strokes
and text (`mainsheet-pdf-interp`'s `shading.rs` reads them, `mainsheet-raster`'s `shade.rs` paints
them). The oracles agree on them inside their edges (probe, 2026-12-21); where one had to be
chosen, or a dictionary is damaged, `PDFium` is followed.
- Types 1 to 3 work a colour out for each pixel, at its corner as `PDFium` does; types 2 and 3
  through a table of 256 steps, as both oracles do.
- Meshes (types 4 to 7) are drawn into a tile of only what can show, reserved fallibly, and
  painted from it, so opacity and clip coverage apply once however often a mesh overlaps itself. A
  patch is cut into a grid of flat triangles about 4 pixels across (at most 128 a side), with no
  recursion. Colours blend smoothly across it, as `MuPDF`'s do; `PDFium` paints flat cells.
- A pattern's matrix is taken from the page's (or form's) starting transform, whatever `cm` has
  done since. Its background shows only as a pattern.
- A shading is read once per name. Reading, each evaluation of its functions, each vertex, row and
  pixel are charged; classes in `tests/scaling.rs` hold their rates together, and those for meshes
  paint through a small clip, so that the mesh spends the budget rather than its tile.
- A stencil mask painted in a pattern becomes a clip: the opacity of each device pixel as the image
  painter would sample it, times the clip there was, and the pattern is painted through that.

**Tiling patterns (M5).** `interp/tiling.rs` follows `PDFium`'s method, so that cells land on the same
pixels: a cell is drawn once into a transparent layer of whole pixels, its content stretched to fill
them, and repeated at each cell's rounded place (by whole pixels when cells meet edge to edge). A cell
larger than what shows is drawn directly at each place instead; one of under 16 pixels is drawn at
8 × 8 and shrunk. The repeated cells are then composited once through the shape and its opacity.
- The layer is a `Pixmap` that keeps opacity, its colours premultiplied, so painting blends both by
  one rule (`mainsheet-raster`'s `canvas.rs`, `layer.rs`). Transparency groups use it too.
- A pattern that paints with itself is caught by its reference, and nesting by the form depth limit.
  Layers are reserved fallibly and paid for by the pixel, and each place a cell repeats at is
  charged besides its pixels.

**Transparency (M6).** Where the oracles split, the standard (ISO 32000-2 §11) decides: `PDFium` ignores
knockout and departs from it for nested groups that are not isolated, `MuPDF` for some blend modes and masks.
- A group is a layer (`Pixmap::cover` and `lift`) the size of what shows of it, painted into and then
  composited once, with the opacity, mode, clip and soft mask it was shown with. A layer never holds a
  copy of its backdrop: painting in a mode other than Normal reads the backdrop through the layers
  beneath, as far as the first isolated group or opaque pixel, so nothing needs taking out after.
- A page is itself such a group, laid on white paper last, so nothing blends with bare paper. Only a page
  that selects a mode other than Normal pays for that: it is drawn again on a clear layer.
- In a knockout group an object takes the place of what the group painted before, as far as the object's
  *shape* goes (§11.4.6), which is kept apart from its opacity there and in the groups within. A path
  filled and stroked at once by a stroke that lets something through is such a group (§11.7.4.4).
- A soft mask is drawn when something is first painted through it, over what the clip then shows, and
  narrows the clip; where shapes matter the clip keeps its own outline beside it. An image with a soft
  mask of its own is not seen through the state's.
- Layers are reserved fallibly and paid for by the pixel, and blending by the layers read. Nesting is
  bounded by the form depth limit, and a group or mask that draws itself is caught by its reference.
- Encryption (M7, `mainsheet-crypt` and `pdf-syntax/src/security.rs`): the standard security handler in
  every revision, 2 to 6, for reading only. The empty password is tried; a document that needs another
  is refused as such, before anything of it is drawn, and one encrypted by a handler that is not the
  standard's (a certificate's) as that. Each key made and each byte decrypted is charged to the document's
  meter and the page's budget. Permissions (`/P`) are not enforced: they hide nothing.
- Passwords (M7): when the helper refuses a document as locked, the viewer starts `mainsheet-ask`, a
  program of its own with a window of its own (owner, 2026-12-24), reads the password from its stdout, and
  starts a new helper, which hears it in frames once its confinement is checked and before it may read the
  document. A wrong one asks again. The password is never an argument, a file or part of a message, and the
  program that asks cannot be dumped and goes when the viewer does. `--render` and `--check` do not ask.
- Annotations (M7, `interp/annots.rs`): the normal appearance each carries (`/AP /N`), fitted to its
  rectangle and painted over the page, form fields last. Hidden ones and popups are left out; links show
  nothing, as in both oracles. Squares, circles, ink and marks on text that carry none are given PDFium's
  (`interp/looks.rs`, M8), and so are notes, free text and form fields (`interp/fields.rs`): a field shows what
  it holds in the font its document names, laid out as PDFium lays it out, where it brings no appearance or
  its form asks for new ones (`/NeedAppearances`). No script runs and no form is filled in. Any other that
  carries no appearance is named in the title.
- Stand-ins for characters (M8, `standin.rs`): a character that PDFium's fonts lack is drawn from Liberation, and
  one that Liberation lacks from Droid Sans Fallback (`fonts/droid`, 5 MB, owner 2026-12-26): Chinese, Japanese and
  Korean. Each source has its range of glyph numbers. Of the large font nothing is in memory until a page shows a
  character that only it has (`tests/lazy.rs`); starting takes as long as before (8.9 ms against 9.0 for
  `--render`, medians of 300, 2026-12-26).
- Predefined CMaps (M8, `mainsheet-cmap`, `fonts/cmaps`): the 59 of table 116, from Adobe's CMap resources,
  packed by `tools/gen-cmaps` into 517 KB of read-only data in the helper. Nothing reads them until a font names
  one or is of a collection of Adobe's: then the index and that one's own pages come into memory, and it is
  unpacked, in 0.1 ms or up to 3 for one laid over another, once for a page. `tests/lazy.rs` asks the kernel.
  Run backwards, the ones from Unicode say what the glyphs of a collection mean.
- Layers (M8, `layers.rs`; optional content, §8.11) show or not as the document's default configuration says
  and as a layer says of itself, where the configuration asks for that; `/AllOn`, `/AnyOff`, `/AllOff` and
  `/VE` are kept. What is hidden is not drawn, not read and no link, but still clips and moves what follows
  it. The reader may switch them (`Request::Switch`): the helper keeps what was switched and goes by it in all
  it draws and reads, before what the document says; one of a set of which one shows (`/RBGroups`) hides the
  others, and a locked one stays. The list is the document's own (`/Order`), 4096 lines at most. The viewer
  keeps the switches too, and tells a helper that takes over; the list is a window of `mainsheet-ask`.
- Transfer functions (`/TR`, `/TR2`, §10.5) change red, green and blue last, before painting, as in
  PDFium (MuPDF ignores them): one for all, or an array's first three. Overprint is not simulated, as in
  PDFium: it has no effect to give on an RGB device.

**Engineer controls on this structure:**

- A structure check rejects any parser crate in the viewer's dependency graph, and rejects x11rb
  in the render graph.
- Adding a format means one crate pair, one dispatcher entry and one fixtures directory. The gate
  checks that the dispatcher, the `.desktop` MIME list and the binaries agree.

## 5. Threat model and security design

**Adversary.** The adversary fully controls the document bytes and the file name. The goal is
that they gain nothing: no code execution outside the helper, no data from the user, no network
access, no lasting effect, and no denial of service beyond the page being poisoned.

**Eliminate (the feature does not exist):**

- **Scripting and forms:** no JavaScript and no XFA.
- **Actions:** no OpenAction or AA actions; no Launch, GoToR, GoToE, SubmitForm or ImportData.
- **Rich media:** no RichMedia and no 3D.
- **External content:** no embedded files, no external `/F` file specs, no reference XObjects.
- **Fonts:** no TrueType bytecode hinting VM.
- **Network:** none.
- **Writing:** documents are never written or saved. The one thing the viewer writes down by itself is where the reader
  was, and only in documents for which they asked for it with `t` (`crates/viewer/src/keeper.rs`; owner, 2026-12-28): size,
  fingerprint and page, no name.
- **Helper syscalls:** after lockdown the helper can call only read and write on descriptors
  0–2, exit, exit_group and rt_sigreturn; anything else, or another syscall ABI, kills it with
  SIGSYS (`filter.rs` in `paranoid-sandbox`, verified by a BPF interpreter in its tests, and on the
  real kernel by the sandbox proof's syscall matrix). It cannot open files, create sockets, map
  memory, exec or clone. The one exception is the kernel's, not ours: `uretprobe` (335) and
  `uprobe` (336) bypass every seccomp filter by design, for uprobe trampolines. Called from
  anywhere else they have no effect (SIGILL, and -ENXIO or, on newer kernels, -EPROTO), and the matrix pins exactly that. Rule DP-7 (no network) is therefore met
  by construction, and the sandbox proof's `socket` case shows the attempt killed.

**Engineer (a mistake is caught):**

- **Lints.** Every crate that touches document bytes carries the no-panic block: deny
  `indexing_slicing`, `arithmetic_side_effects`, `unwrap_used`, `expect_used`, `panic`,
  `string_slice`, `unreachable`, `todo`, `unimplemented` and `as_conversions`. All workspace
  crates forbid `unsafe_code`, except the confined programs' `main.rs`, each with the one call that
  starts it by `paranoid_sandbox::confined::run`; the gate counts them (`#[expect(unsafe_code, reason)]`). What they
  call is in `paranoid-sandbox`, whose own gate counts its exceptions.
  Every crate must opt in with `[lints] workspace = true`, and the gate enforces it.
- **Banned in render crates** (`disallowed_types` and `disallowed_methods`): `HashMap` and
  `RandomState` (they call `getrandom`), `Instant` and `SystemTime`, `process::exit`, `std::env`
  and `std::fs`.
- **Allocation is fallible.** The helper calls `try_reserve` and checks sizes before allocating,
  so a decompression bomb becomes a `Result`.
- **One meter per document (M1).** Every byte the lexer reads, every byte a filter reads or
  writes, every cross-reference entry and every page-tree node draws on it, so total work is
  linear in the file's size whatever the document asks for. Decoded data, including the
  object-stream cache, has its own cap. Indirect lengths are read as one token, object-stream
  objects only within their own slots, repair in windows, and `endstream` from an index built
  once. `crates/pdf-syntax/tests/hostile.rs` holds an attack for each.
- **Per-page fuel is deterministic (M2).** A page's budget counts work in units of about a
  nanosecond: each operator 32 plus the bytes read for it, each form drawn 64, each flattened
  segment 1, each coverage cell 4, each stroke polygon 8, each dash 16, each pixel painted or
  masked 1. The allowance is 2^29 units plus 64 per pixel of the page, so a Letter page at
  150 dpi gets about 6.7e8. `crates/pdf-interp/tests/scaling.rs` runs 18 attack classes (page
  fills, wide strokes, fine dashes, mask clips, form fan-out, comment floods, ...) until each
  runs out, and fails if any spends a unit more than 6 times slower than the middle class. In a
  release build they cost 0.4 to 9 ns a unit, which bounds any page to a few seconds. Memory
  has fixed caps on top: 1 Mi segments per path, 8 Mi cells per path, 32 dash entries, 256
  saved states, 16 nested forms. Masks are paid for per pixel, and rectangle clips need no
  mask. Colour spaces, graphics states and `XObject`s are read once per resource, never per
  use. When the budget runs out the page stops, keeps what it drew, and says so. The count
  doesn't depend on the clock, so runaway work is testable.
- **Explicit depth limits.** These cover object nesting, Form XObject and Type3 nesting, CFF
  subroutines (at most 10) and Type1 othersubrs. The xref `/Prev` chain keeps a visited set.
- **The viewer verifies the sandbox.** It checks that the helper runs in seccomp filter mode with
  exactly one filter more than the viewer, and the helper reports its open descriptors (probed
  with `F_GETFD` before confinement, while still trusted), before GO. Document memfds are sealed `WRITE|SHRINK|GROW|SEAL`; the framebuffer is sealed
  `SHRINK|GROW`.
- **The helper is spawned before X is connected**, then `close_range` runs, so the X socket can
  never be inherited. stderr is either `/dev/null` or a pipe that the viewer sanitizes.
- **The dispatcher opens the file once on fd 3** and hands that open file to the viewer as its
  stdin (M3: the viewer then adopts no raw descriptor). It scans the first 1 KiB for magic
  numbers as hex only, read through `/dev/fd/3`, byte-aligned. Readers such as Acrobat, PDFium and MuPDF accept `%PDF-` anywhere in that range, so
  requiring it at offset 0 would turn real files away. The dispatcher always passes `--` and never
  uses libmagic. Each binary validates the magic again.
- **Links.** Only `http`, `https` and `mailto` can be followed, and only by an explicit user action.
  Bidi and control characters are stripped from any URI or text that is shown or copied.
  As built (M7): the viewer asks the helper what lies under the pointer (`Request::LinkAt`), fetches an
  address in fixed frames, and judges it itself (`crates/viewer/src/address.rs`), since the helper may lie.
  An address is refused if it names a user before the host (`https://bank.example@evil.example`), a host
  that is not plain ASCII, or a `mailto:` field that could attach a file; what no address may contain is
  percent-encoded. The window's title shows the result while the pointer is over the link, and that
  very text is the one argument `xdg-open` gets. A press that moves more than 4 pixels is a drag and
  follows nothing. Everything but addresses and places in the same document leads nowhere.
- **The outline** (M7, `crates/pdf-interp/src/outline.rs`): at most 16384 entries of 200 characters and 32 levels,
  fetched entry by entry when the user asks for it, and cleaned by the viewer as every text that is shown.
  Its window is `mainsheet-ask --outline`, for the reason passwords have one: the viewer links no font
  reader and no toolkit. It gets the entries on stdin and answers with an entry's number, which the
  viewer looks up in its own copy.
- **Text** (M7, `reading.rs` and `finding.rs` in `mainsheet-pdf-interp`): the helper runs a page's content as
  it would to draw it, with nothing painted, and notes what each glyph says (`/ToUnicode`, else its name, else
  the usual order of a font that is not in the document) and where it stands. Spaces and line ends come from the
  distances; what is written from the right is put in the order it is read. The viewer asks what lies between
  two places, or where words are, and gets boxes to mark, and the text only when it is handed on: cleaned of
  control characters and of marks that turn letters around, 200 KB at most. It marks the page itself, with
  RENDER, over the pixels the helper drew. Not read: text that is only a picture.
- **Fuzzing.** Every decoder and the IPC decoder are fuzzed; the corpus is replayed as a stable
  test. Every parser has property tests (TS-16).

**Protect (a defect is absorbed):**

- **Limits.** The helper runs with `RLIMIT_AS`, `RLIMIT_CPU`, `RLIMIT_CORE 0` and
  `oom_score_adj=1000`. Its arena is sized from `MemAvailable`.
- **Deadlines and death.** The viewer enforces wall-clock deadlines on every step (ready 5 s,
  open 30 s, render 20 s, geometry 5 s). A helper's death shows as end-of-file on its socket
  (M3: simpler than a pidfd, and equivalent, since a confined helper cannot close it); the
  viewer then kills and reaps it. A helper that dies without answering is a crash.
- **Seal order.** The viewer seals a document memfd before handing it over, since `F_SEAL_WRITE`
  fails while any writable shared mapping exists. The framebuffer memfd is sealed
  `SHRINK|GROW|SEAL`, so its seals can't change later.
- **Poisoned pages.** The viewer marks the page poisoned, draws a placeholder in its own chrome,
  respawns the helper for the other pages, and caps how many respawns one document gets.
- **A page short of memory** is asked for once more, of a fresh helper (2026-12-28): blocks that were given back are never
  joined, so what is missing may be the fault of the pages before it. Not counted among the respawns; the second answer stands.
- **Layout.** Trusted UI is never drawn inside the helper's pixel region. Text and links arrive
  only over IPC.

**The M0 sandbox spike (2026-12-18), as built.** `SECCOMP_MODE_STRICT` was the plan, but the
kernel refuses it in any process already under a seccomp filter: Docker, systemd
`SystemCallFilter=`, snaps and browser children all install filters. So the helper installs its
own filter instead. It stacks on whatever it inherits and allows strictly less than strict mode
would (descriptors 0–2 only). `exit_group` is allowed, which removes the "a normal exit is a kill"
hazard. The first unwind of a process makes one `futex` call (seen with strace), so the lockdown
catches one silent panic before confining.

`tools/sandbox-proof` (since 2026-12-28 the proof is in `paranoid-sandbox`, and runs in both gates) runs 14 cases and the syscall matrix on glibc and on static musl, in the gate:

- **Survive as designed:** `catch_unwind`, `RUST_BACKTRACE=1`, overflow panic, `try_reserve` past
  the arena, a leaked inherited fd (closed), `exit_group`, the clock (vDSO).
- **Killed with SIGSYS:** `HashMap` (getrandom), open, socket, write to fd 3, an infallible
  allocation failure (abort).
- **Refused before confinement:** a stderr that is not a pipe (a device, as a terminal would be).
- **The syscall matrix:** 465 real attempts from a confined child: every x86-64 number from 0 to
  460 but the five allowed, the x32 forms of the allowed five, and `int 0x80` read, write, exit
  and exit_group. Every argument is poison (a non-canonical address, a negative id), so a call
  the filter wrongly let through would still fail harmlessly. All must die with SIGSYS but the
  two kernel passthroughs above, whose exact no-op outcomes are pinned.
  The helper checks that it holds exactly fds 0–2, as a sealed memfd, a socket and a pipe.

The sandbox API is held to its own soundness bar. Raw `prctl` and `fcntl` are private behind
typed operations, so safe code cannot have the kernel write through an argument. Closing
inherited descriptors is an `unsafe fn` that only `main` calls, as its first act. `exit` is
`exit_group`.

The render helper ships as static musl: it reaches ready in 0.88 ms median against 1.24 ms on
glibc, and passes the same cases.

### Verifying "bulletproof" (owner decisions, 2026-12-19)

Bulletproof means five properties, for any input:
1. **Containment:** nothing escapes the helper.
2. **Robustness:** no crash, no hang, and work linear in size.
3. **Viewer integrity:** the viewer survives a compromised helper.
4. **No silent actions.**
5. **Clean failure.**

Deception (shadow attacks, changes after signing, hidden text) is out of scope: a much-later
stretch goal.

| Control | Proves | Where |
|---|---|---|
| Syscall matrix | the filter on the real kernel (465 attempts per libc) | `tools/sandbox-proof`, gate |
| Attack classes | 18 families cost the same per byte at n and 8n | `tests/scaling.rs`, gate |
| Budget honesty (M2) | 18 rendering attack classes spend a budget unit at rates within 16x of each other | `crates/pdf-interp/tests/scaling.rs`, gate |
| Panic-site inventory | no new way to panic without review | `panic-sites`, gate |
| `pdf_tight` fuzz target | no work the meter misses (2 s timeout on a 4 M-unit allowance) | `tools/soak` |
| `shading` fuzz target (M5) | one shading of any type, geometry and mesh data, under `sh` or as a pattern, on a 4 M-unit budget | `tools/fuzz` |
| `transparency` fuzz target (M6) | two groups, a soft mask and three graphics states, drawing one another, on a 4 M-unit budget | `tools/fuzz` |
| `jbig2` and `jpx` fuzz targets (M5) | any segments, any file, on 8 M units and 16 MiB | `tools/fuzz` |
| `tiling` fuzz target (M5) | one tiling pattern of any box, steps, matrix and content, on a 4 M-unit budget | `tools/fuzz` |
| `render` fuzz target (M2) | every page of any input rendered on a 4 M-unit budget, 2 s timeout | `tools/soak` |
| `ps` fuzz target (P1) | any bytes as a PostScript program, and words put together from real operators, on a 1 M-unit allowance, the same in slices of any size | `tools/fuzz` |
| Soak fuzzing | all targets for hours, nproc-1 cores, memory capped, paused when low | `tools/soak` |
| Known-hostile corpus | 100 live MalwareBazaar PDFs, qpdf crash reproducers and PDF101: 405 documents, 0 FAIL | `tools/hostile-check` |
| Laugh-it-off (M3) | the 405 known-hostile documents through the shipped viewer and its confined helper: 1,422 pages, 0 failures, no helper died | `tools/hostile-check`, `docs/accuracy/laugh-off.txt` |
| Red helper (M3) | the viewer survives a compromised helper: unconfined, silent, flooding, lying about ids, sizes and page counts, garbage, hangs, crashes on one page or all | `crates/red-helper/tests/supervision.rs`, gate |
| TTFF counters (M3) | one X round trip before map, one frame presented, on the shipped binaries under Xvfb | `tools/ttff-check`, gate |
| Later | a trapping diagnostic build; an outside-in harness (no files, network or processes); fixtures for every eliminated feature | |

Live malware (MalwareBazaar) is approved by the owner. `tools/malware-fetch` keeps samples as
the password-protected archives MalwareBazaar ships. `tools/hostile-check` unpacks each one
offline, inside the container's own filesystem; checks its sha256; judges it; and deletes it.
Samples are never committed: `corpus/malware.tsv` lists hashes only. The API key lives outside
the repository, mode 600, and reaches curl only as a header file.

## 6. Dependency policy

Every dependency is a review finding until it is justified in `docs/dependencies.md` (TC-7). The
expected runtime dependency set is `x11rb`, UI side only, plus whatever it pulls in, each item
justified. Error types are written by hand, with no `thiserror`, so the crates that touch document
bytes have no dependencies at all. Versions are pinned exactly (`=x.y.z`), every cargo command uses `--locked`, and
cargo-deny enforces advisories, licences, bans and sources. Crates that contain `unsafe` are
listed for review, and the gate diffs that list against what is actually linked.

## 7. Time-to-first-frame strategy

- Spawn the helper before connecting to X, so its start-up overlaps the connection.
- Parse lazily: read the trailer and xref, then page 1 only.
- Size the window from page 1's geometry, so there are no geometry changes after map.
- Present through MIT-SHM, with no extra copy.
- Measure memfd copy cost against reading the tail of the file first.
- Split a heavy first page into tiles across N helpers.
- **M0 baseline** (Xvfb with xfwm4, x11rb, plain PutImage, from spawn): exec 0.8 ms, connected
  1.0 ms, mapped by the WM 7 ms, a full Letter frame acknowledged 13 ms median (p90 22–25 ms).
  The 1.9 MB PutImage is about 6 ms, which MIT-SHM should remove. The confined helper is ready
  0.9 ms after spawn, in parallel.
- **Measurement.** From M3, a probe tool (after Cartouche's) grabs the screen and timestamps the first final
  frame. Wall-clock times are reported (median and p90, n ≥ 30, warm and cold). Deterministic
  counters are gated: round trips before map, frames before the final one, geometry changes after
  map, and bytes read before the first frame.

## 8. Accuracy strategy

- **Oracles.** PDFium and MuPDF run in an isolated oracle container: `--network none`,
  `--read-only`, `--cap-drop ALL`, a non-root user, pids and memory limits, the corpus mounted
  read-only, and only an output directory writable (verified from inside: network unreachable,
  CapEff 0, NoNewPrivs 1). MuPDF 1.27.0 and PDFium 159.0.8149.0 (pypdfium2 5.15.2). The container never sees the repo or any credentials.
- **Truth.** Where the two oracles agree, that is the truth. Where they disagree, a triage list
  settles each case against ISO 32000-2, with Acrobat screenshots kept as dated evidence.
- **Where the oracles differ systematically,** each feature has its own named truth source: stand-in
  fonts (PDFium, whose fonts we bundle), ICC colour and anti-aliasing. Page pixel size differs too: PDFium rounds
  float error up (792 pt at 150 dpi: 1651 px against 1650), so comparisons allow ±1 px per axis.
- **Metric.** Pages are compared at 72, 150 and 300 DPI, with edges dilated and masked. The scores
  are the fraction of differing pixels and the maximum CIEDE2000 ΔE. Per-page verdicts are
  committed. The README headline is the percentage of corpus pages that match.
- **Corpus.** It is fetched by sha256 into `.cache/corpus/` against a committed manifest. Malicious
  samples are never committed.
- **Structure check (M1).** `tools/corpus-check` judges our page count and every page's size
  (crop box, rotation, `/UserUnit`) against every oracle that rendered the document. The verdicts
  are `ok`, `ok-refused` (every reader refuses it), `triage` (the oracles disagree; we side with
  one), `no-verdict` and `FAIL`. `--record` commits them to `docs/accuracy/structure.txt`.
- **Raster check (M2).** `tools/raster-check` renders every page with both oracles and with
  `mainsheet-pdf-draw` at 72, 150 and 300 dpi, and compares pixels over the common area. Edges
  (a step of more than 16 in any channel between neighbours, in any of the three renders) are
  grown by a pixel and masked. Elsewhere a pixel differs when CIEDE2000 exceeds 3, and two
  renders match when at most 0.1% of the unmasked pixels differ. The mask hides small text whole,
  so nothing is masked in a second comparison (since 2026-12-24): the page is cut into boxes 8
  pixels a side, and at most 1% of those with any ink may differ in mean colour by more than 40
  of 255 (an edge moved by a pixel makes 32). A page that uses something
  not drawn yet (text and images of some kinds,
  annotations without an appearance) is `skip`, named with
  what it used. The other verdicts are as for the structure check; `--record` commits them to
  `docs/accuracy/raster.txt`, and a strip image is left beside each page that matches neither.
  The fixtures are `corpus/raster/`, generated from `crates/pdf-draw/src/fixtures.rs` (a test
  fails if they drift).
- **Validation.** Generating object validation from the Arlington PDF Model was planned for M1. It
  moves to M3–M4, where the interpreter reads typed dictionaries. The syntax layer is deliberately
  grammar-free and tolerant, so there is nothing for it to validate yet (decided 2026-12-18).

## 9. Testing and the gate

There is one command, `./check`, and it runs in Docker. The steps are:

- structure checks
- hidden-character scan
- shellcheck
- formatting
- clippy with `-D warnings`
- lint canary
- cargo-deny, run on the main workspace and the fuzz workspaces
- third-party notices
- tests (nextest, with a minimum test count)
- release build
- install test

The release-profile panic and overflow fixtures are also part of the gate.

**Docker hygiene.** Every Docker artifact the project produces is discarded once obsolete, and
nothing else is touched (owner, 2026-12-18). `tools/docker-clean` runs after every image build
(`./dev`, `tools/oracle-render`). It removes images labelled `org.odclcslkrpb5k.mainsheet.image`
that are not the current tag, stopped containers of them, and build-cache records that carry the
`: mainsheet-<image>` marker every RUN starts with and that no image uses any more, together with
their unused ancestors. It never runs a global prune.

A passing gate stamps the tree hash, and the pre-push hook refuses any tree without a stamp.
`prove-checks` (`tools/plants.txt`) plants one bug per control and asserts the gate fails at that step.

Fuzzing and mutation testing (cargo-mutants; its missed and timeout lists are read) are part of
each milestone's definition of done.

**The "laugh it off" gate (from M3).** For every malicious sample:

- the helper finishes, or is killed within its fuel and deadline;
- the viewer never crashes;
- poisoned pages show a placeholder;
- the fd and seccomp checks hold;
- no network is used.

## 10. Shipping

- **No CI.** Release binaries are built on the workstation inside the pinned Docker image.
- **Publishing.** `tools/publish` publishes a GitHub Release named by commit. It refuses a dirty
  tree, a missing gate stamp, a HEAD that is not on `origin/main`, or a release that already
  exists.
- **Signing.** `SHA256SUMS` is signed, and `install.sh` embeds the public key. This protects the
  release files on their own. Because `install.sh` is served from the same repository, it doesn't
  protect against a compromised repository or account.
- **Install.** `curl … | bash` installs into `~/.local`. The installer never makes Mainsheet the
  default viewer; it prints the `xdg-mime` command instead.

## 11. Milestones

| | Milestone | Done when |
|---|---|---|
| M0 | Tooling | **Done 2026-12-18.** Dev and oracle images; `./check` (18 steps), `prove-checks` (44 plants) and the pre-push stamp; signed-release tooling with its install test; `mainsheet-bytes`, `mainsheet-sandbox` and `lint-canary`; the sandbox proven (filter, not strict mode); the TTFF baseline; corpus fetch. The screen-grab probe moves to M3, where there is a viewer to measure |
| M1 | PDF syntax | **Done 2026-12-18.** Lexer, xref (tables, streams, hybrids, `/Prev`) with repair, object streams, the page tree; inflate and the filters written from scratch. 211 corpus documents: 0 failures against the oracles. Fuzzed, property-tested, mutation-tested |
| M2 | Raster core | **Done 2026-12-19.** `mainsheet-raster` (exact-area coverage, strokes, joins, caps, dashes, clip masks and mask-free rectangle clips) and `mainsheet-pdf-interp` (content streams, graphics state, device colour, Indexed, form `XObject`s), with a per-page budget proven honest. 21 vector fixtures: 19 match both oracles, 2 match one where the specification sides with us. 20 vector-only pages of the pdf.js corpus match both at 72, 150 and 300 dpi, 0 FAIL |
| M3 | First photons | **Done 2026-12-19.** The viewer (`mainsheet-pdf`, no parser linked), the confined helper (`mainsheet-pdf-render`, static musl), the `mainsheet` dispatcher, MIT-SHM presentation with no copies, supervision proven against a red helper (12 misbehaviours), the TTFF counters gated, the laugh-it-off gate (405 hostile documents, 1,422 pages, 0 failures), a per-render document allowance, headless rendering to PNG/PPM and an optional thumbnailer (owner request). A Letter page is on screen ~19 ms after launch under Xvfb. First signed release `8d1bece5355d` |
| M4 | Fonts | **Done 2026-12-19.** `mainsheet-font` (TrueType, CFF and OpenType CFF, Type 1 with `eexec` and PFB, encodings and the AGL), text in the interpreter (every text operator and render mode, text clips), composite fonts (CID fonts, embedded `CMap`s; predefined CJK `CMap`s are reported, not drawn), Type 3 glyph procedures, and Liberation substitutes for the base 14. Hostile fonts are bounded by depth limits, fuel and page-wide caches; an independent review found 6 high-severity resource bounds, all fixed with tests. Every font reader is tested against an encoder written from its specification (7 of 838 mutants survive, each judged equivalent). The pdf.js corpus: 90 pages match both oracles (20 at M2), 0 FAIL; all 26 fixtures judged |
| M5 | Images and colour | DCT, CCITT, JBIG2, JPX; ICC subset, Lab, Separation/DeviceN; function types 0, 2, 3 and 4; shading types 1–7 |
| M6 | Transparency | Groups, soft masks, blend modes, knockout, overprint simulation |
| M7 | Document features | Encryption (NIST test vectors), annotation appearances, links, outline, text selection and search |
| M8 | Accuracy and performance | Push the corpus match rate and the TTFF numbers |
| Next | Other formats | PS/EPS (`plan-postscript.md`), then XPS, then EPUB |
| Stretch | Deception warnings | Much later, if ever: flag shadow attacks (content changed by an incremental update), changes after a signature, hidden text. Out of scope for "bulletproof" (owner, 2026-12-19) |

## 12. Red-team record

Pass 1 (2026-12-18) was run by an independent reviewer. It produced 16 findings, and all of them
are folded into this plan. The main ones:

- inherited fds defeating seccomp
- isolating the oracle container
- strict-mode hazards with std (M0 found a worse one: strict mode cannot be entered under an existing filter)
- ambiguous SIGKILL
- out-of-memory spilling into other processes
- dispatcher TOCTOU
- link-scheme injection
- systematic disagreement between the oracles
- release authenticity
