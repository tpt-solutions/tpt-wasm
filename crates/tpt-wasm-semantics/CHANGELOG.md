# Changelog

All notable changes to `tpt-wasm-semantics` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The executable abstract-machine model: `Configuration`, `Store`, frames, control frames, and the
  `step` transition (`d1d0e56`).
- The memory instruction set, modelled, with the machine-checked Lean 4 development in `formal/`
  (`722f2d4`).
- Stack operations (`push_value`, `pop_value`, the typed pops, and control and frame operations) and
  `check_invariants` (`d1d0e56`).

### Changed

- The README states the model's role: a verification artifact that is checked against the other
  implementations by `tpt-wasm-verify`, not a runtime (`1a44794`).
- The reference value model covers `exnref` (`62416f8`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- The model does not depend on the Micro interpreter or on compiler internals, by design.
