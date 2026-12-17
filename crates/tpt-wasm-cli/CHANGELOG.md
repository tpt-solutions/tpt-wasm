# Changelog

All notable changes to `tpt-wasm-cli` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

### Added

- The `tpt-wasm` binary. It prints its version (`48cb533`).

### Notes

- The subcommands `run`, `validate`, `inspect`, and `diff` are planned for milestone M3. The source
  carries a `TODO(M3)` marker where they will go, and no subcommand is implemented yet.
- The crate is part of the workspace and is not published.
