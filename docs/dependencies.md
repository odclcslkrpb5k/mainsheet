# Dependencies

Every dependency is a review finding until it is justified here (TC-7). The default answer is not to
add one. Each entry names:

- what it brings in transitively
- the features it uses
- any `unsafe` or C it carries
- the alternatives that were rejected

## Runtime crates

**None.** The product crates (`mainsheet-bytes`, `mainsheet-sandbox`, `mainsheet-flate`,
`mainsheet-filters`, `mainsheet-pdf-syntax`) depend on nothing outside the workspace. `tools/check-structure` rule 5 enforces this on their normal dependency tree.

Raw syscalls are made with inline `asm!` in `crates/sandbox/src/sys.rs`, not through `libc` or
`rustix`. That code covers the handful of calls the helper needs: read, write, exit, prctl,
close_range, prlimit64, memfd_create, fcntl, ftruncate, lseek, mmap.

The display layer (x11rb, from M3) will be the first runtime crate and will be justified here
before it lands.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|

## Crates containing `unsafe`, or running code at build time (reviewed)

Shipped crates only. There are none yet. From M3, `tools/check-structure` compares these lists
with what is linked.

<!-- reviewed-unsafe: begin -->
<!-- reviewed-unsafe: end -->

<!-- reviewed-build: begin -->
<!-- reviewed-build: end -->

## Test-only crates

These are never linked into a program.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|
| `proptest` | =1.12.0 | `mainsheet-bytes` tests | Property tests for every parser (TS-16). The family already uses and vets it (Cartouche, Jackstay). `default-features = false`, `std` only. It brings rand, rand_chacha, rand_xorshift, regex-syntax, unarray, bitflags, num-traits and others, plus libc through getrandom, test side only. | quickcheck: less control over shrinking and strategies |
| `miniz_oxide` | =0.9.1 | `mainsheet-flate`, `mainsheet-filters` and `mainsheet-pdf-syntax` tests; the `inflate` fuzz target | The reference deflate, for differential tests of our inflate: everything it compresses, at every level, must inflate back exactly, and wherever both decode arbitrary input cleanly they must agree. It also writes the compressed streams the PDF tests build. Pure Rust, `default-features = false` with `with-alloc`, which brings only `adler2`. Licence MIT OR Zlib OR Apache-2.0. | Committed test vectors only: they cannot cover every compression level and random input |
| `libfuzzer-sys` | =0.4.13 | `fuzz/` (own workspace and lockfile) | cargo-fuzz's libFuzzer binding (TS-16). It builds libFuzzer (C++) with `cc` at build time and is licensed NCSA, a reviewed exception in `deny.toml`. Never shipped. | honggfuzz, afl.rs: no simpler, and the family standardised on cargo-fuzz |

## Spike-only crates

These live under `spikes/`, each with its own workspace and lockfile. They are not gated and
never shipped.

| Crate | Version | Spike | Note |
|---|---|---|---|
| `x11rb` | =0.14.0 | `spikes/ttff-x11` | The candidate display crate (Cartouche's choice). It pulls in x11rb-protocol, rustix 1.1.6 (+ linux-raw-sys, bitflags) and gethostname. Re-justified in full when it enters the product at M3. |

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
