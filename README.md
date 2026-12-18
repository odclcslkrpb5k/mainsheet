<p align="center"><img src="svg/mainsheet.svg" width="128" height="128" alt="Mainsheet logo"></p>

# Mainsheet

A paranoid, fast, accurate document viewer for Linux (X11), written from scratch in Rust. It reads
PDF first, with PostScript, XPS and EPUB to follow.

In priority order, it aims for:

1. **Bulletproof.** Open any known malicious PDF and laugh it off. By design, every document will be
   parsed by a helper process that can make no system calls except read, write and exit. A spike
   in M0 has to prove this works before it is built.
2. **Fast to first frame.** Keep the time from launch to the correct page on screen as short as it
   can reasonably be.
3. **Accurate.** Match the consensus of PDFium and MuPDF, measured page by page.

## Status

**Pre-alpha. Nothing to install yet.** The design is done and approved: see
[docs/plan.md](docs/plan.md). Tooling is next.

| Milestone | What | State |
|---|---|---|
| M0 | Tooling: Docker dev and oracle images, the `./check` gate, sandbox spike, startup probe | next |
| M1 | PDF syntax: lexer, xref and repair, object streams, filters | |
| M2 | Raster core: paths, anti-aliasing, strokes, clipping, device colour | |
| M3 | First photons: viewer, sandboxed helper, first release | |
| M4 | Fonts: TrueType, CFF, Type1, Type3 | |
| M5 | Images, colour and shadings: JPEG, CCITT, JBIG2, JPEG 2000, ICC | |
| M6 | Transparency and blend modes | |
| M7 | Encryption, annotations, links, outline, text selection and search | |
| M8 | Accuracy and performance | |
| Then | PostScript/EPS, then XPS, then EPUB | |

The accuracy score (the share of test-corpus pages that match the oracles) and the time to first
frame will be published here once M3 lands.

## Major choices

| Choice | Why |
|---|---|
| **We write everything except the X11 layer**: parser, decoders, fonts, colour, rasterizer and crypto | By design, every byte of a document passes only through code we hold to our own bar: no `unsafe`, no panics, and lints that check bounds and overflow. Third-party code is limited to the trusted UI side, which never touches document bytes. |
| **Rust**, current stable | It rules out the memory-safety bugs that most PDF exploits use, and it has no garbage collector or runtime to slow startup. C, C++ and Zig are not memory-safe. Go, Java and .NET add GC pauses and startup cost. Ada/SPARK came a close second. |
| **One pair of binaries per format** (`mainsheet-pdf`, `mainsheet-ps`, …) behind a `mainsheet` dispatcher script | Each binary loads only what its format needs: showing a PostScript file never loads an HTML engine. The viewer half contains no parser, and the renderer half contains no display code. |
| **A renderer helper in strict seccomp mode** (if the M0 spike shows that is impractical, the fallback is a minimal seccomp allowlist) | Exploits need system calls to do damage, and after setup this process may only read, write and exit. It can't open files, reach the network, map memory or start programs. If it crashes, that page shows a placeholder and the viewer carries on. |
| **Features removed on purpose**: JavaScript, XFA forms, launch, submit and import actions, embedded files, 3D and rich media, network access, saving | Most PDF exploits live in these features. Fillable forms are out too: use another viewer for those. |
| **No GUI toolkit** (x11rb directly) | A sibling app measured 70 ms to first frame without a toolkit, against 221 ms with GTK 4, and 3 shared libraries against 111. |
| **PDFium and MuPDF as the accuracy standard** | Both run headless in Docker. Where they agree, that is the truth; where they disagree, we decide case by case against the PDF specification. They are test tools only, never shipped. |
| **Formats in the order PDF, PS/EPS, XPS, EPUB** | This orders them by how much of the drawing code each one reuses. EPUB needs an HTML/CSS layout engine, the biggest attack surface, so it comes last and is limited to a strict subset with no scripting. |
| **No CI. A local gate and signed releases** | One command, `./check`, gates every push. Releases are built in a pinned container and published with signed checksums, which protect the release files from tampering. |

## Install

Not yet available. From M3 onward, installing will look like this:

```sh
curl -fsSL https://raw.githubusercontent.com/odclcslkrpb5k/mainsheet/main/install.sh | bash
```

This will install into `~/.local` without root, verify the signed checksums, and never make itself
your default viewer. Instead it prints the `xdg-mime` command for you to run if you choose.

## Use

```sh
mainsheet document.pdf
```

Configuration and key bindings will be documented here as they land.

## Development

You need only Docker. Everything else runs in a pinned container. Commands will be added as M0
lands:

```sh
./dev cargo build    # run any command in the dev container
./check              # the one gate: lints, deny, tests, build
```

The design is in [docs/plan.md](docs/plan.md), house-standard conformance in
[docs/conformance.md](docs/conformance.md), and dependency justifications in
[docs/dependencies.md](docs/dependencies.md).

## License

MIT. See [LICENSE](LICENSE).
