# Changelog

All notable changes to `tpt-wasm-oracle` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

### Added

- The differential oracle, which runs a module that decodes, validates, and imports nothing on the
  Micro Interpreter, the baseline, and the optimizing engine, and requires the same answers
  (`d4dc3bb`).
- A fuzz target over the oracle, in the repository's `fuzz/` directory (`d4dc3bb`).
- `check` (which reports what was compared), `differential_check`, `agree`, `Verdict`, and
  `CallOutcome`.

### Changed

- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- Memory is capped, so fuzzed declarations cannot exhaust the host (`fcaf3a9`).

### Notes

- The crate is `publish = false`. It is development infrastructure.
- Modules that import, bytes that do not validate, and non-numeric exports are out of scope, as the
  README describes.
