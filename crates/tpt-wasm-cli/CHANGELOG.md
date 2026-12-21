# Changelog

All notable changes to `tpt-wasm-cli` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The `tpt-wasm` binary. It prints its version (`48cb533`).
- The `validate`, `inspect`, `run` and `diff` subcommands (`e53fbca`).
- `inspect --capabilities` prints the minimal capability grants as TOML, and `replay` re-runs a recorded trace (`9d7d7ef`).
- `replay --policy` gates a replay on a TOML capability policy (`abd1408`).
- `.wat` text modules are accepted as input (`13c5ee9`).

### Changed

- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- The subcommands `run`, `validate`, `inspect`, and `diff` are planned for milestone M3. The source
  carries a `TODO(M3)` marker where they will go, and no subcommand is implemented yet.
- The crate is part of the workspace and is not published.
