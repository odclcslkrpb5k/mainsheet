# House-standard conformance

This project follows **Paranoid TypeScript**, the house standard, in its language-neutral core
and its Rust appendix:
https://github.com/odclcslkrpb5k/paranoid-typescript

- **Last conformed to:** commit `75d570293cfc7d8f8085e6d7da69307ab7dbc2c0` (2026-12-19; CD-9
  added since `c88777f`).
- **Chapters that apply:** 01–09, 10 (shipping), 11 (data protection) and 17 (agents), plus
  `appendices/rust.md`.

Rules are linked, not copied (RP-6).

## How the core maps to Rust here

| Rule | Mechanism | Status |
|---|---|---|
| [TC-3, TC-9](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/01-toolchain.md) | Exact `=` pins, `Cargo.lock` committed, `--locked` everywhere; Docker image pinned by digest, apt snapshot. The workstation needs only Docker | M0 |
| [TC-5](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/01-toolchain.md) | `./check` is the one gate | M0 |
| [TC-6](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/01-toolchain.md) | `rustfmt`, max width 100 | M0 |
| [TC-7](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/01-toolchain.md) | `docs/dependencies.md`; gate lists every added crate | M0 |
| [TC-10, TC-11](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/01-toolchain.md) | `cargo-deny`: advisories, licence allow-list, bans, sources; waivers last at most 90 days | M0 |
| [ER-1..3](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/04-errors.md) | `Result` everywhere. Error types are written by hand, with no `thiserror`, so the document-side crates have no dependencies. `anyhow` is banned. `unsafe` appears only in `paranoid-sandbox`, and in the one call by which each confined program starts with it | M0 |
| [BD-1](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/05-boundaries.md) | Document bytes are parsed once, in the render helper; the viewer only parses fixed-size IPC frames | M3 |
| [CD-7](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/06-code.md) | Gate scans for hidden and bidi characters | M0 |
| [CD-9](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/75d570293cfc7d8f8085e6d7da69307ab7dbc2c0/standards/06-code.md) | Engineer, beyond the rule's own Administer: `tools/check-structure` rule 8 fails the gate on any Rust constant initialised from a literal with no comment above it (or above its run of constants); whether the comment explains stays review's. Plant `constant_unexplained` | M2 |
| [TS-16](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/07-testing.md) | proptest for every parser; cargo-fuzz for every decoder | M1 onward |
| [TS-5](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/07-testing.md) | cargo-mutants on decoder crates (`missed.txt` and `timeout.txt` are read) | M1 onward |
| [DP-7](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/11-data-protection.md) | The render helper's seccomp filter has no socket syscall; the sandbox proof's `socket` case attempts a connection and is killed (gate step) | M0 (proof); M3 (the real helper) |
| [SH-10](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/10-shipping.md) | Gate stamps the tree hash; pre-push and `tools/publish` require the stamp | M0 |
| [SH-12](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/10-shipping.md) | Gate step "secrets" scans every tracked file for shaped secrets; the pre-push hook requires the gate | M0 |

## Deviations

- **[RP-3](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/08-repository.md) (one notes file).** Agent notes are a folder, `claude-notes/`, with topic files and an
  index, and they are gitignored. Reason: owner's instruction (2026-12-18).
- **[RP-6](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/08-repository.md) (agent instructions name the standard).** `CLAUDE.md` only points to the notes, by owner's
  instruction (2026-12-18). This file carries the standard, the commit and the deviations, and the
  notes index links here. The notes are gitignored, so an agent in a fresh clone starts with no
  context. It should start from this file and `docs/plan.md`.
- **[RP-7](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/08-repository.md) (shared layout).** Rust code lives in a Cargo workspace under `crates/` instead of `src/`.
  Reason: one crate per concern, so that the structural separation in `docs/plan.md` §4 is
  enforceable.
- **[SH-1](https://github.com/odclcslkrpb5k/paranoid-typescript/blob/c88777f5bac3fb8ffba71b3bc28bdacbde1cd53d/standards/10-shipping.md) (one authorization per cycle).** The owner granted standing authorization (2026-12-18) to
  commit, push and publish releases whenever the agent judges it appropriate. Every push still
  goes through a full SH-2 cycle, the gate stamp and the pre-push hook.
- **CI.** There is none, by owner's choice, as across the family. Instead the local gate,
  pre-push stamp and `tools/publish` refusals hold the line.
