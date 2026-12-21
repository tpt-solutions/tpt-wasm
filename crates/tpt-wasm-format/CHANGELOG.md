# Changelog

All notable changes to `tpt-wasm-format` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The structural `Module` and its parts: functions, imports, exports, tables, memories, globals,
  elements, data segments, tags, constant expressions, and custom sections (`d1d0e56`).
- All eight element-segment forms (`0932bfb`).
- The data count section and passive data segments (`2ea6a32`).
- `debug_line`: a parser for DWARF line tables with `LineTable::lookup`, which maps an address to a
  source position (`d01d034`).
- Rec group identity is carried by each module type (`ea57c83`).

### Changed

- The README describes the format's role between the decoder and the validator (`1a44794`).
- The minimum supported Rust version is 1.88 (`2d0180b`).
