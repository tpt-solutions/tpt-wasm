# Changelog

All notable changes to `tpt-wasm-micro` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The Micro Interpreter, as the reference machine for the implemented MVP core (`d1d0e56`).
- Reference instructions (`74bc07f`), bulk memory instructions (`19f6ed5`), and table instructions
  with element segments and typed references (`d0d33e0`).
- `table.get` and `table.set` (`aefc6b3`).
- Multi-memory execution (`808f5e3`).
- The instance limit, with a test that refuses the instance past it (`ee09849`).
- A wall-clock deadline for one call, enforced by the interpreter and reported as
  `Trap::DeadlineExceeded` (`462811d`).
- Profiling of each call, and host memory lent to host functions (`5260cc0`).
- Instruction byte offsets and DWARF line tables for source positions (`d01d034`).
- Multi-value block types on the interpreter (`2723912`).
- Tail calls on the interpreter, which replace the frame (`4655844`).
- Exception handling on the interpreter: `exnref`, `throw`, `throw_ref`, `try_table` and tags, off by default (`62416f8`).
- Typed function references, checked by the validator and run by the interpreter (`4141f7d`).
- Rec group identity in the store (`ea57c83`).

### Changed

- Forbids `unsafe` code with `#![forbid(unsafe_code)]` (`8cf57d9`).
- The README describes the design invariants and the step-by-step execution model.
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- The core control-flow and numeric-operation suite found and fixed interpreter bugs (`52d82a5`).
- Linking checks each import's kind against the export it resolves to; a table import previously accepted a memory (`62416f8`).

### Notes

- Traps are values. A Rust panic in this crate is a bug.
- Micro is the reference every other backend is compared with.
