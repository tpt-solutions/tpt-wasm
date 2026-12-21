# Changelog

All notable changes to `tpt-wasm-resource` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- `ResourceId`, an opaque `u64` handle, and `ResourceTable`, which stores resources of any
  `Send + Sync + 'static` type and retrieves them by type (`d1d0e56`).
- `ResourceTable::insert`, `get`, `get_mut`, `remove`, `contains`, `len`, and `is_empty`.

### Changed

- Forbids `unsafe` code with `#![forbid(unsafe_code)]` (`8cf57d9`).
- The README states the handle rules: no pointers cross the boundary (`1a44794`).
- The minimum supported Rust version is 1.88 (`2d0180b`).
