# Changelog

All notable changes to `tpt-wasm-spec` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The spec harness, which parses `.wast` files and runs their `(module binary ...)` directives, with
  `assert_malformed` and `assert_invalid` checked by the stage that rejects them (`876b293`,
  `3804018`).
- The binary-format suite, which closed the gaps it found in the decoder (`95c728d`) and the
  element-segment forms (`0932bfb`).
- The core control-flow and numeric-operation suite (`52d82a5`), and the core memory suite, 981
  directives run on both backends (`dbf1205`).
- `register` directives for linking instances, and the spectest table (`f15df05`, `1320aa1`).
- Vendored upstream files at the pinned revision: the core suite (`609de6a`), `data.wast` and
  `token.wast` (`5dbe052`), and the reference-type files (`24c9fd7`).
- The core suite runs through the baseline (`c774db8`) and on the native tier (`0a65940`).
- A differential harness over 2,000 generated modules, comparing both backends (`e598072`).
- Extended constant expressions and passive data segments (`4770329`, `2ea6a32`).
- Externref tables and segments on the interpreter (`e165275`).
- The six multi-value spec files run in the all-engine Core suite (`9fd57b0`).
- The tail-call spec files, vendored and run on every engine, including the native tier on x86-64, AArch64 and RISC-V (`db7c297`, `abfc7d3`, `f16eae9`).
- `return_call`, `return_call_indirect` and `try_table` run on the interpreter (`20e70b0`).
- `tag.wast`, `throw.wast` and `throw_ref.wast` run on the interpreter (`10a277b`, `58fc20b`).
- Exception-handling snippet tests through the Core harness, with `assert_exception` and `assert_unlinkable` (`62416f8`).

### Changed

- Global and memory spectest definitions allow `global.get` and trap on bad segments (`eab5fdc`).
- The `wast` parser the harness depends on is version 264 (`9efe232`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- The `reason` strings in the upstream tests are not matched. A test that checks wording would not
  test the behaviour.
- Directives the harness does not interpret are skipped, not failed.
