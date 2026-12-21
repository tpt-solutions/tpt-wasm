# Changelog

All notable changes to `tpt-wasm-validate` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- Validation of a decoded `Module`, with `validate`, `Validator`, `ValidatedModule`,
  `ValidationCertificate`, and `ValidationError` (`d1d0e56`).
- Structured control flow, memory, globals, calls, and tables (`b3216ac`), and reference
  instructions (`74bc07f`).
- Element segments in all their forms (`0932bfb`), passive data segments and the data count
  section (`2ea6a32`), and bulk memory instructions (`19f6ed5`).
- Table instructions and typed references (`d0d33e0`, `aefc6b3`), externref tables and segments
  (`e165275`), and several tables (`f20f7c3`).
- Extended constant expressions (`4770329`).
- Spectest memory and globals, with `global.get` allowed in constant expressions (`eab5fdc`).
- Rec groups (`ea57c83`).
- Typed function references, with subtyping (`4141f7d`).
- Tail calls, whose callee's results must equal the caller's (`4655844`).
- Multi-value block types (`2723912`).
- Exception handling and tag validation (`62416f8`, `755b0dc`).

### Changed

- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- Core-suite validation bugs, found by the control-flow and numeric suite (`52d82a5`).
- A `ref.func` must name a declared function, and memory indices are checked (`d083783`).

### Notes

- Validation performs no decoding and does not execute the module.
