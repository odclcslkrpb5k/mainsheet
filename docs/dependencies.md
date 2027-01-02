# Dependencies

Every dependency is a review finding until it is justified here (TC-7). The default answer is not to
add one. Each entry names:

- what it brings in transitively
- the features it uses
- any `unsafe` or C it carries
- the alternatives that were rejected

## Runtime crates

The crates that touch document bytes (`mainsheet-bytes`, `-filters`, `-pdf-syntax`,
`-pdf-interp`, `-raster`, `-ipc`, `-pdf-render`) depend on nothing outside the
workspace but the family's own crates, named below. The render helper links no third-party code at all. `tools/check-structure` rule 5
enforces this; rule 5b keeps x11rb inside `mainsheet-display` and out of every helper.

Raw syscalls are made with inline `asm!` in `paranoid-sandbox` (`crates/sandbox/src/sys.rs` there), not through `libc` or
`rustix`. That code covers the calls the helper and the viewer's supervision need: read, write,
exit, prctl, close_range, prlimit64, memfd_create, fcntl, ftruncate, lseek, mmap, poll and dup2.

**The family's shared codecs (owner, 2026-12-20).** `mainsheet-pdf-interp` decodes JPEG
(`DCTDecode`) data with `paranoid-jpeg`, and `mainsheet-filters` decodes `FlateDecode` and
`LZWDecode` with `paranoid-inflate` and `paranoid-lzw` (Mainsheet's own inflate and LZW, moved
there on 2026-12-20 so that Cartouche's PNG and GIF share them), all from the family's
`paranoid-codecs` repository
(github.com/odclcslkrpb5k/paranoid-codecs), pinned to one full commit in `Cargo.toml`. It is not
third-party code in the sense above: it is written to the same standard as this repository
(no `unsafe` at all, no dependencies but its sibling `paranoid-pixels`, the paranoid lint set,
a no-panic inventory, fuzzing, mutation testing, planted-bug proofs), its output matches
libjpeg-turbo exactly at every DCT scale, and every bound it has (side, pixels, block visits) is
set here from the page's budget. `tools/check-structure` rule 5 admits exactly
the codec crates at the one pinned commit and nothing else from that source (but for the toolkit's own, below); rule 5d refuses
the codecs' optional `threads` feature anywhere (the render helper may not create threads);
`deny.toml` allows that one git source. Moving the pin is a review: read the codecs diff
between the commits, then rerun the raster check and the hostile corpus. MIT, by the owner;
its IDCT is derived from the Independent JPEG Group's software, acknowledged in
THIRD-PARTY-NOTICES.

| Crate | Pinned commit | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `paranoid-jpeg` | `c4dd6b97` | `mainsheet-pdf-interp`, `mainsheet-picture`, `mainsheet-xps-page` | Baseline and progressive JPEG at 1/8, 1/4, 1/2 and full scale, exactly as libjpeg-turbo, for both oracles' pixels (both decode with libjpeg-turbo, measured 2026-12-20). Shared with Cartouche. | `jpeg-decoder` and `zune-jpeg`: third-party, with `unsafe` SIMD in their default builds, and not exact to libjpeg-turbo. Writing a second JPEG decoder here: duplicate work the family shares |
| `paranoid-pixels` | `c4dd6b97` | `mainsheet-picture`, and through the decoders | The pixel buffer type the decoders return. | — |
| `paranoid-svg`, and `-vector` through it | `c4dd6b97` | `mainsheet-epub-page` | The drawings of books, in chapters and files. It is held to resvg's own tests. Read by an adversary at `322af5f6` (2027-01-02): nothing to be had but time, of which three small drawings took a minute and more; measured, mended at our asking, the mending read, and measured again. It asks for fonts and pictures, and gets those of the book | `resvg`: third-party, without a meter; writing one: 11,000 lines that the family shares |
| `paranoid-webp` | `c4dd6b97` | `mainsheet-picture` | The WebP pictures of books: as for GIF, its output that of libwebp. Read by an adversary at `322af5f6` (2027-01-02): a picture with codes of its own in thousands of places took far more time than it paid for, which was mended at our asking, and the mending read | As for PNG |
| `paranoid-gif` | `c4dd6b97` | `mainsheet-picture` | The GIF pictures of books, the first image of each: sizes refused before memory is taken, work paid for before it is done, its output that of giflib. Its code was read by an adversary before it was taken (2027-01-02), and nothing found against it. | As for PNG; `gif`: third-party, and without a meter |
| `paranoid-png` | `c4dd6b97` | `mainsheet-picture` | The PNG pictures of XPS and EPUB: sizes refused before memory is taken, work paid for before it is done, its output that of libpng. It tells the picture's resolution, which places it on the page (asked for by Mainsheet). Its code was read before it was taken (2026-12-28), and no fault found. | Writing one here: duplicate work; `png`: third-party, and without a meter |
| `paranoid-tiff` | `c4dd6b97` | `mainsheet-xps-page` | The TIFF pictures of XPS, with fax, LZW, deflate and JPEG inside: the same rules, and read likewise; no fault found. XPS lets only the first picture of a file count, which `directory.rs` sees to. The opacity beside ink came at our asking. | As for PNG; `tiff`: third-party, without a meter |
| `paranoid-inflate` | `c4dd6b97` | `mainsheet-filters`, `mainsheet-pdf-syntax`, `mainsheet-zip` | Inflate, zlib and the checksum of zip, bounded and partial-result-keeping: Mainsheet's own `mainsheet-flate`, moved unchanged. | Keeping a second copy here |
| `paranoid-brotli` | `c4dd6b97` | `mainsheet-filters` | Brotli (RFC 7932), for `/BrotliDecode`, an extension of PDF in preparation, which MuPDF reads and PDFium does not: written here (e4bfb20) and given to the shared codecs (owner, 2026-12-26). It carries the format's dictionary, licence in its repository's notices. | Keeping a second copy here; `google/brotli`, in C |
| `paranoid-lzw` | `c4dd6b97` | `mainsheet-filters` | LZW, PDF's variant (`Variant::pdf(EarlyChange)`): Mainsheet's own, moved and generalised for GIF and TIFF. | Keeping a second copy here |
| `paranoid-ccitt` | `c4dd6b97` | `mainsheet-filters` | CCITT fax, Group 3 and Group 4 (`CCITTFaxDecode`), written there for Mainsheet and checked against libtiff; metered, and damaged data decoded as far as it goes. | A second fax decoder here; libtiff's, in C |
| `paranoid-unicode` | `c4dd6b97` | `mainsheet-epub-syntax` | Which characters are one written in two ways, for the names of a book's parts; later the direction and the joining of its text. Read before it was taken (2026-12-28): tables made from Unicode's own files and looked up without a way to panic. | `unicode-normalization`: third-party, and more than this needs |
| `paranoid-xml` | `c4dd6b97` | `mainsheet-xps-syntax`, `mainsheet-epub-syntax` | The markup of XPS, and later of EPUB: names, namespaces and values, with every limit before the memory it bounds and all work charged; nothing outside the document is ever read. Its code was read before it was taken (2026-12-28), and no fault found. | `quick-xml` and `roxmltree`: third-party, neither with a meter; the first leaves well-formedness to its user |
| `paranoid-font` | `c4dd6b97` | `mainsheet-epub-page` | The fonts of books: outlines, widths, and setting text as HarfBuzz does, each letter's work paid for. It began as Mainsheet's own font reader. Read for hostile input before it was taken (2027-01-02): eleven findings, five of them fonts that hung it or swelled, all mended at this commit, and the cases run again here. | `mainsheet-font`, which sets no text and stays what PDF needs; `rustybuzz`, `swash`: third-party, without a meter |
| `paranoid-woff` | `c4dd6b97` | `mainsheet-epub-page` | The packed fonts of the web, which books have: written here and given to the shared codecs (2026-12-28). | Keeping a second copy here; `woff2-patched`, in C++ |

**The family's sandbox (owner, 2026-12-28)**, `paranoid-sandbox`, is this project's own confinement in a repository of its own, so
that other programs of the family can use it; this project's session keeps it. It is pinned to one full commit, has no dependency, and
is held to the same gate: its `unsafe` counted, its panics listed, its proof run on glibc and on musl. `tools/sandbox-proof` runs that proof here
as well, with this project's compiler. Moving the pin is a review of the diff.

| Crate | Pinned commit | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `paranoid-sandbox` | `2303eb57` | the viewers, the confined programs, `mainsheet-ask` | The filter, the lockdown, the heap that needs no system call, sealed memory | A second copy in each program that needs one; `libc`, `rustix` and `seccompiler`: more code in the program that must not go wrong |

The viewer side has one dependency: the X11 protocol.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `x11rb` | =0.14.0 | `mainsheet-display` only (and the `mainsheet-probe` test tool) | The X11 protocol in pure Rust, with MIT-SHM: the family's display layer (Cartouche measured 70 ms to first frame against GTK4's 221 ms). `default-features = false`, `features = ["shm"]`. Its `unsafe` (the libxcb binding) is behind its `allow-unsafe-code` feature, which is off; it never sees a document byte. It brings x11rb-protocol (generated protocol code, no `unsafe`), rustix (sockets and fd passing), linux-raw-sys, bitflags and gethostname. Licence MIT OR Apache-2.0. | Writing the X11 protocol ourselves: the owner's scope excludes windowing, and the layer sees no document bytes. libxcb through FFI: C, and `unsafe` in our code. GTK: 221 ms and about 111 shared libraries |
| `x11rb-protocol` | =0.14.0 | through `x11rb` | Request and reply (de)serialisation, generated from the XML protocol descriptions. | — |
| `rustix` | =1.1.6 | through `x11rb` | The socket, `sendmsg` with descriptors (MIT-SHM `AttachFd`), and poll, with its `linux_raw` backend: raw syscalls, no libc. Widely reviewed (it underpins much of the ecosystem). A build script picks the backend from the target; it reads only Cargo's environment. Licence Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT. | — |
| `linux-raw-sys` | =0.12.1 | through `rustix` | Generated Linux kernel constants and structures. | — |
| `bitflags` | =2.13.2 | through `rustix` | Flag types. Its `unsafe` is only the optional `bytemuck` impls, not enabled. | — |
| `gethostname` | =1.1.0 | through `x11rb` | The host name for X authority lookup (through rustix on Linux). | — |

**The family's GUI toolkit (owner, 2026-12-24)**, `paranoid-ui`, and what it brings along, are linked by
`mainsheet-ask` alone: the program that asks for a password, started only when a document needs one. It
sees the desktop's fonts, the file's name and what is typed, and no byte of the document. The viewers
link none of it (`tools/check-structure` rules 5 and 5b), so what they can be made to do, and how fast
they start, is as before. Like the codecs it is written to this repository's standard (`unsafe`
forbidden, the paranoid lints, planted-bug proofs), and is pinned to one full commit; it takes its codecs
from the same commit as Mainsheet, so one copy ships. Moving either pin moves both.

**Moved 2027-01-02** to `8d1d5b90`, and the same day to `193d01bb` (embedding between programs of different age, and the codecs); its codecs are ours. In 28,000 lines since `b94851e4`, mostly an editor, tabs and documents, one thing matters here: a program of the toolkit
can now show its window within another program's. It was read by an adversary for what `mainsheet-ask` can reach of it, and the main claim checked: only a program that calls `serve` takes part, and no
environment variable, file, socket or X message makes one do so. Rule 5b of `tools/check-structure` refuses such a call in `crates/ask`, as a password is typed there. The entry for secrets, the clipboard and lists are unchanged.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `paranoid-ui`, `-base`, `-bytes`, `-guest`, `-image`, `-text`, `-x11` | `193d01bb` | `mainsheet-ask` only | An entry for a secret, with labels and buttons, on X11. 2.3 MB, on screen 26 to 47 ms after its start (Xvfb, 2026-12-24) | Typing blind, with dots in the title bar; text drawn by the viewer itself (a font reader in the process that holds the framebuffer); GTK (70 to 220 ms, and C) |
| `paranoid-png` (also above), `-gif`, `-svg`, `-webp`, `-xml` (also above), `-vector`, `-font`, `-unicode` | `c4dd6b97`, as the toolkit pins them | through `paranoid-ui` | Pictures and the list of recent files, which `mainsheet-ask` does not use | A toolkit without them: a feature to ask it for |
| `paranoid-dbus` | `db629363`, as the toolkit pins it | through `paranoid-ui` | D-Bus. The window that asks what to find speaks to the user's input method with it, if one is set up (Chinese, Japanese and more are typed so); the one that asks for a password never opens a bus, which `tools/ask-check` watches. The toolkit's file dialog mounts drives with it too, and is not used here. The crate is the family's, and forbids `unsafe` | A toolkit without it: a feature to ask it for |
| `unicode-segmentation`, `unicode-linebreak` | =1.14.0, =0.1.5 | through `paranoid-ui` | Where a caret may stand and a line may break | — |

## Crates containing `unsafe`, or running code at build time (reviewed)

Shipped crates only: what `mainsheet-pdf`, `mainsheet-ask` and `mainsheet-pdf-render` link, or run to
build. Reviewed means that somebody looked at what the `unsafe` or the build script is for and whether it
is ours to reach; none has been audited line by line.
`tools/check-structure` rule 5c compares these lists with the crates actually linked, so a new
one cannot slip in unreviewed.

<!-- reviewed-unsafe: begin -->
| `bitflags` | unsafe impls for `bytemuck`, behind a feature that is off |
| `gethostname` | Windows API calls, compiled out on Linux |
| `linux-raw-sys` | generated FFI type definitions (unions, raw pointers in structs) |
| `paranoid-sandbox` | ours: the syscall instruction, the allocator, and one promise asked of `main`; each block says why it is sound, and its gate counts them |
| `rustix` | the raw syscall layer itself (inline asm, pointer arguments); reviewed upstream, used by the X socket, and by the toolkit for embedding, which `mainsheet-ask` takes no part in |
| `x11rb` | the libxcb binding, behind `allow-unsafe-code`, which is off |
<!-- reviewed-unsafe: end -->

<!-- reviewed-build: begin -->
| `rustix` | `build.rs` reads Cargo's target variables to choose the backend; no network, no files beyond its own source |
<!-- reviewed-build: end -->

## Bundled data (shipped, not code)

Data the renderer carries, read by our own code under the same limits as document bytes. None of
it is executed.

| Data | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| PDFium's stand-in fonts (`fonts/foxit/`) | PDFium 6688c576, each file hashed in `PROVENANCE`, checked by structure rule 9 | `mainsheet-pdf-interp` (`standin.rs`): the 14 standard fonts, Symbol and ZapfDingbats included, and two multiple-master fonts, sans and serif, for any other font a document names without embedding | They are what PDFium draws such text with, so pages that use them can be judged against it pixel by pixel; the multiple-master fonts take each character's declared width, so text laid out for a font we lack still fits. BSD 3-Clause; 445 KB in all | URW base-35 (AGPL with font exception; heavier); Liberation alone (no Symbol or ZapfDingbats, one width a character, and nothing to judge it against); a fontconfig lookup at run time (the helper cannot open files, and the result would vary by machine) |
| Liberation fonts (`fonts/liberation/`) | 2.1.5, upstream tarball pinned by sha256 in `PROVENANCE`; each file hashed, checked by structure rule 9 | `mainsheet-pdf-interp` (`standin.rs`): the characters PDFium's fonts lack (Greek, Cyrillic, Central European and more), in three families and four styles | Metric-compatible with the standard fonts. SIL OFL 1.1. Distribution packages rebuild the fonts (Debian's differ), so upstream's files are trusted on first use | Leaving such characters out, as PDFium does |
| Droid Sans Fallback, full (`fonts/droid/`) | MuPDF 1b9ef91b's copy, hashed in `PROVENANCE`, checked by structure rule 9 | `mainsheet-pdf-interp` (`standin.rs`): the characters Liberation lacks too, Chinese, Japanese and Korean ones above all (owner, 2026-12-26) | One file of 5 MB for all of them, 40,600 characters; TrueType, so that a glyph is read by itself and nothing of it is in memory until a document needs one (`tests/lazy.rs`). Apache 2.0. One style, and Han characters in one region's shapes | Noto Sans CJK: about 4.5 MB for each of its languages, better drawn, and CFF, whose index of 65,535 glyphs is read whole |
| Glyph names and encodings (`crates/font/src/tables.rs`) | generated by `tools/gen-font-tables` from the AGL glyph list and pdf.js's encodings and CFF standard strings, each source pinned by sha256 | `mainsheet-font` | The PDF encodings (Annex D), the AGL name-to-Unicode list, and CFF's 391 standard strings, as tables rather than hand-typed. Licences in `crates/font/licenses/` (AGL BSD-3, pdf.js Apache-2.0) | Typing the tables by hand from the specification: thousands of entries, unreviewable |

## Test-only crates

These are never linked into a program.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `proptest` | =1.12.0 | `mainsheet-bytes` tests | Property tests for every parser (TS-16). The family already uses and vets it (Cartouche, Jackstay). `default-features = false`, `std` only. It brings rand, rand_chacha, rand_xorshift, regex-syntax, unarray, bitflags, num-traits and others, plus libc through getrandom, test side only. | quickcheck: less control over shrinking and strategies |
| `miniz_oxide` | =0.9.1 | `mainsheet-filters`, `mainsheet-pdf-syntax`, `mainsheet-pdf` and `mainsheet-pdf-render` tests | Writes the compressed streams the PDF tests build (the differential tests of inflate itself moved to paranoid-codecs with it). Pure Rust, `default-features = false` with `with-alloc`, which brings only `adler2`. Licence MIT OR Zlib OR Apache-2.0. | Committed test vectors only: they cannot cover every compression level and random input |
| `libfuzzer-sys` | =0.4.13 | `fuzz/` (own workspace and lockfile) | cargo-fuzz's libFuzzer binding (TS-16). It builds libFuzzer (C++) with `cc` at build time and is licensed NCSA, a reviewed exception in `deny.toml`. Never shipped. | honggfuzz, afl.rs: no simpler, and the family standardised on cargo-fuzz |

## Spike-only crates

These live under `spikes/`, each with its own workspace and lockfile. They are not gated and
never shipped.

| Crate | Version | Spike | Note |
|---|---|---|---|
| `x11rb` | =0.14.0 | `spikes/ttff-x11` | The candidate display crate, now in the product (above). |

## Tools in the dev image (`Dockerfile`)

| Tool | Version | Why |
|---|---|---|
| Ubuntu base | 26.04 @ `sha256:c098726d…` | The release platform. Pinned by digest, and apt by snapshot `20261020T000000Z` |
| Rust | 1.100.1 (+ `x86_64-unknown-linux-musl`) | Current stable (owner, 2026-12-18). musl builds the static render helper |
| rustup | 1.29.2 (sha256-verified) | Installs the pinned toolchain |
| cargo-deny | 0.20.2 (prebuilt, sha256) | Advisories, licences, bans, sources (TC-10, TC-11) |
| cargo-nextest | 0.9.146 (prebuilt, sha256) | Test runner, with per-binary counts for the test floor |
| cargo-mutants | 27.1.0 (prebuilt, sha256) | Mutation testing (TS-5), part of each milestone's definition of done |
| cargo-fuzz | 0.13.2 (`--locked`) + nightly-2026-12-15 | Fuzzing (TS-16). The nightly is used for fuzzing only |
| shellcheck, jq, git, curl, build-essential | apt snapshot | The gate's own scripts |
| desktop-file-utils, openssh-client | apt snapshot | The install test: validating the desktop file, and release signatures (`ssh-keygen -Y`) |
| Xvfb, xauth, x11-utils, xdotool, xfwm4 | apt snapshot | The X spike now, and display tests from M3 |

## Test oracles (`docker/oracle.Dockerfile`)

These live only in the isolated oracle image (docs/plan.md §8). They are never linked or
distributed.

| Tool | Version | Licence | Why |
|---|---|---|---|
| MuPDF (`mutool draw`) | 1.27.0 (apt snapshot) | AGPL-3.0 | Accuracy oracle, half of the consensus |
| PDFium, via pypdfium2 | PDFium 159.0.8149.0, pypdfium2 5.15.2 (wheel sha256 `dc31aea5…`) | BSD-3-Clause / Apache-2.0 | Accuracy oracle, the other half. The wheel bundles PDFium's own build, so there is no C toolchain in the image |
| Python 3 | apt snapshot | PSF | Runs `docker/oracle-render.py`, which writes PPM with no image library |
