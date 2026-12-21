# Changelog

All notable changes to `tpt-wasm` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The public embedding API, re-exporting the decoder, validator, runtime, host, capability,
  resource, and WASI-adapter types. The facade contains no execution logic of its own
  (`d1d0e56`).
- Crate scaffold with the public API layout (`48cb533`).
- Four engine modes in the re-exported `EngineMode`: `Micro`, `Baseline`, `Optimizing`, and `Jit`.
- `Engine::instantiate_file` and a quick-start example (hand-encoded, checked against the runtime).
- Runnable examples `capabilities` and `two_instances` (`fc0f3bc`).
- A text trace format in `tpt_wasm::trace` for recording and replaying host effects (`3b76ac6`).
- The `jit` feature is forwarded from the facade and on by default (`78ddac6`).

### Changed

- Manifest metadata: readme, documentation URL, keywords, and categories (`fb1061d`).
- The README describes the engine modes, the configuration defaults, the crate layout, the feature
  status, and the `unsafe` code on the execution path (the native tier and the Windows native cache).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- Pre-1.0. The API may change between `0.x` releases; each release lists its breaking changes here.
- The facade builds the runtime with its default features, so the native tier is included.
