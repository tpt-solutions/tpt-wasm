# Changelog

All notable changes to `tpt-wasm-verify` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The verification ladder, `VerificationLevel`, with levels V0 (type invariants) through V6 (machine-code
  refinement) (`d1d0e56`).
- `check_v0`, the executable type and configuration checker (`d1d0e56`).
- `project_function_to_model` and `IrProjectionError`, which project an IR function into the
  `tpt-wasm-semantics` model (`d1d0e56`, `bb9c476`).
- Host-boundary and reference coverage for the IR projection (`8546b73`, `74bc07f`), and lowering of
  structured control flow, memory, globals, calls, and tables (`b3216ac`).
- Projection of table instructions (`63f1cc9`), bulk memory (`8300d50`), and `table.get` and
  `table.set` (`aefc6b3`).
- The formal-model projection refuses tail-call terminators as unsupported (`982870a`).

### Changed

- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- Core-suite bugs found and fixed while the projection was tested (`52d82a5`).

### Notes

- Status: the V0 checker and the initial V4 projection are executable. The full V1 to V4
  properties and the proof work are pending. V6 needs native code generation to be checked.
- The Lean 4 proofs are in the repository's `formal/` directory and are not part of the Cargo build.
