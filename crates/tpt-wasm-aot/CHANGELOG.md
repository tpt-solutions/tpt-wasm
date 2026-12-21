# Changelog

All notable changes to `tpt-wasm-aot` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- Portable function artifacts: a checksummed, versioned container for the machine code the JIT
  generates, with `compile_artifact`, `Artifact::to_bytes`, `Artifact::from_bytes`, and
  `Artifact::load` (`28ca30f`).
- Module artifacts, built from an already-compiled module with `compile_module_artifact` and
  `ModuleArtifact` (`9cf1868`). They carry the call-depth limit, the indirect-call table, globals,
  and memory growth (`cd3e53b`).
- Sealing: artifacts can be authenticated with HMAC-SHA256 under a key of at least 32 bytes,
  through the `seal` module (`8456762`).
- Target names that record the host, including the `+sse4.1` suffix on x86-64.

### Changed

- Module artifact format version 5 stores several results per function (`19f8ec5`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Fixed

- Module artifacts keep globals, memory growth, and imports across a round trip (`d44457d`).

### Notes

- The FNV-1a checksum detects corruption; it does not authenticate. Use sealing for that.
- Artifacts are target-specific. Loading one generated for another target is refused.
