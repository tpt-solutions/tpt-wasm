# Changelog

All notable changes to `tpt-wasm-opt` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The optimization pipeline, with `OptimizationLevel` (`None`, `Fast`, and `Full`) and `optimize`,
  which returns a new module and a report (`f6c5a21`).
- The optimization contract, checked by `contract::verify_contract`, and the rule that a dead result
  is not a dead instruction (`f6c5a21`).
- `COMPILER_VERSION`, which is part of the compilation cache key, and tests of each pass on its own
  (`7c44d0e`).
- Host effects and host traps survive every backend, including the optimizer (`0bb3225`, `0822a1c`).
- Checks of the CFG pass and of the constant-folding pass against the Lean model, on generated
  functions (`6f42295`, `60e7ac2`).
- Translation validation of nested programs against the Micro engine, and of loops, with fuel
  (`784e8a4`, `8dded6d`), and a proof of the diamond shape (`e045fe5`).
- `optimize_within`, with a per-module work budget (`6c2345b`).
- Tail calls are optimized and kept as terminators, and the contract checker records them as exits (`35420dc`, `982870a`).

### Changed

- Under Miri, the generated programs are sampled down to a handful of cases (`395f7ab`,
  `f8fa7c8`, `e677866`, `3eefe42`, `785b92d`, `cc8be5b`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- A merged block keeps the parameters another block reads (`53c35bc`).
- The contract walk runs without host-stack recursion and merges blocks in linear time (`e412516`).
- The contract checker follows block parameters and constant branches; optimized functions with multi-value blocks were refused before (`c0d9a2c`).

### Notes

- Passes never mutate their input, so a caller can compare the two modules.
- A local is storage, not an SSA name, and instruction order is observable.
