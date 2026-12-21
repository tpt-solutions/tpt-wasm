# Changelog

All notable changes to `tpt-wasm-decode` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- Binary decoder (`decode`) and encoder (`encode`), with the error types `DecodeError` and
  `EncodeError` (`d1d0e56`).
- Reading all eight element-segment encodings (`0932bfb`).
- Passive data segments and the data count section (`2ea6a32`).
- Extended constant expressions (`4770329`).
- Table instructions, element segments, and typed references on the interpreter (`d0d33e0`).
- `function_body_offsets`, which locates each function body for debugging (`d01d034`).
- Rec groups, with each type's position in its group as its identity (`ea57c83`).
- Typed function references in value, block and `ref.null` positions (`4141f7d`).
- The tag section, decoded and encoded (`755b0dc`).
- The exception-handling opcodes `throw`, `throw_ref` and `try_table`, and the `exnref` type (`62416f8`).

### Changed

- The README covers the decode and encode contract and the tags limitation of `encode`.
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- Closing the binary-format spec suite fixed four decoder bugs (`95c728d`), and the first harness
  run fixed two more (`876b293`).

### Notes

- `encode` refuses a module with tags, with `EncodeError::UnsupportedFeature("tags")`.
