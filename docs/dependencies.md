# Dependencies

Every dependency is a review finding until it is justified here (TC-7). The default answer is not to
add one. Each entry names:

- what it brings in transitively
- the features it uses
- any `unsafe` or C it carries
- the alternatives that were rejected

## Runtime crates

None yet.

| Crate | Version | Used by | Why | Alternatives rejected |
|---|---|---|---|---|

## Crates containing `unsafe` (reviewed)

The gate compares this list against the crates actually linked.

<!-- reviewed-unsafe -->
<!-- /reviewed-unsafe -->

## Tools in the dev image

None yet. They are added in M0.

| Tool | Version | Why |
|---|---|---|

## Test oracles

These live in the isolated oracle image only, and are never linked or distributed.

| Tool | Version | Licence | Why |
|---|---|---|---|
