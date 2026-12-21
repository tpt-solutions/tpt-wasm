# Changelog

All notable changes to `tpt-wasm-wasi` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The WASI Preview 1 core against explicit grants: arguments, environment, clocks, random, the
  standard streams, and files in granted directory trees (`5b00b7f`).
- An in-memory filesystem and virtual-clock polling (`228fa37`).
- `path_rename`, within one granted tree (`dbaef25`), and `fd_readdir` for granted directories
  (`07a446a`).
- `fd_sync`, `fd_datasync`, `fd_advise`, and `fd_allocate` (`b8f6e39`), and `fd_renumber`, which refuses
  to move the grants or the stdio numbers (`1485b59`).
- `fd_pread`, `fd_pwrite`, `fd_filestat_set_size`, and `fd_fdstat_set_rights` (`b79b34f`).
- Usage of the granted trees reported as the allocation statistic beyond linear memory (`00959cf`).
- The binding facade, `WasiAdapter`, which `tpt-wasm-wasi` wraps from `tpt-wasm-host` (`d1d0e56`).
- Embedders can gate Preview 1 calls with a per-call guard (`6bc239f`).

### Changed

- Links and file timestamps are refused with `ENOTSUP`, and only empty descriptor flags are accepted
  (`8bdbd26`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- This is not a complete WASI ABI. Sockets, the Preview 2 interfaces, and host-directory grants are
  not provided.
