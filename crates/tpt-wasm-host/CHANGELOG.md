# Changelog

All notable changes to `tpt-wasm-host` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The capability host: `Host`, with grants, revocation, `invoke`, and an effect log (`d1d0e56`).
- Execution modes `HostDependent`, `Deterministic`, and `RecordReplay` (`d1d0e56`).
- `VirtualClock`, `DeterministicRng` (seeded), and `DeterministicScheduler` (lowest priority first,
  ties in the order scheduled) (`d1d0e56`).
- `ControlledFilesystem`, an in-memory filesystem reachable only through a grant (`d1d0e56`).
- `NetworkPolicy` (`Prohibited` by default), enforced by `check_network` (`d1d0e56`).
- `WasiAdapter`, the binding facade that `tpt-wasm-wasi` wraps (`d1d0e56`).
- A text trace format and `Host::replay_remaining` (`3b76ac6`).

### Changed

- The crate forbids `unsafe` code with `#![forbid(unsafe_code)]` (`8cf57d9`).
- The README describes the execution modes, the replay rules, and the network policy as the code
  implements them (`1a44794`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- Host functions go through `Host::invoke`, which checks the grant before anything runs.
