# Changelog

All notable changes to `tpt-wasm-runtime` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The engine modes: `Micro`, `Baseline`, `Optimizing`, and `Jit`, with the native tier behind the
  default `jit` feature (`d1d0e56`, `f6c5a21`, `2119813`).
- `Engine`, `Linker`, `Instance`, and `Store`, with `instantiate_bytes`, `instantiate_file`,
  `instantiate`, `instantiate_validated`, and `instantiate_bytes_with_linker` (`d1d0e56`).
- `Features`, with switches for the proposals the engine supports (`d1d0e56`).
- Host functions through the `HostFunction` trait, and calls back into the caller from an
  interpreter host function (`d1ef051`).
- `MemoryView`, which reads and writes an instance's memory (`4befc6e`).
- Table instructions and element segments on every mode (`d0d33e0`, `e165275`, `f20f7c3`), bulk
  memory on the interpreter (`19f6ed5`), and extended constant expressions (`4770329`).
- Several tables, externref tables, and table instructions on the baseline (`e573fc5`, `6683fbc`,
  `63f1cc9`).
- Cross-instance calls, deferred element offsets, and host function references on the baseline
  (`2119813`, `b075ac6`).
- Modules with more than one memory on the compiled engines (`808f5e3`).
- Spectest memory and globals for the suite (`eab5fdc`, `1320aa1`).
- A compilation cache (`CompilationCache`, `CacheStats`) keyed by module digest, mode, and features.
- Debug sessions on the Micro engine (`DebugSession`, `StopReason`, `FrameInfo`), with breakpoints,
  stepping, and frame inspection.
- Source locations from DWARF line tables, using the code-section address base (`a17e829`).
- Execution provenance with `Reproduction` and `ExecutionArtifact`.
- A native code cache, optionally sealed under an embedder key (`7d4d640`), with
  `default_native_cache_dir`.
- A wall-clock deadline for one call, enforced by the Micro interpreter (`462811d`).
- Work budgets for verification and optimization, `max_verification_work` and
  `max_optimization_work` (`33ae36a`, `3b720b4`), and a host-stack check in `Engine::new`
  (`3b720b4`).
- Tail calls on the interpreter, gated by `Features::tail_call`, which is off by default (`4655844`).
- Exception handling, gated by `Features::exception_handling`, which is off by default (`62416f8`).
- Rec groups and typed function references (`ea57c83`).

### Changed

- Refusal messages are owned strings, so they do not leak (`a50d65e`).
- A registry of baseline copies is freed with its engine (`a1a7d8d`).
- The minimum supported Rust version is 1.88 (`2d0180b`).
- The optional `jit` feature depends on `windows-sys` 0.101 (`0f2e890`).

### Fixed

- A 100,000-level nesting test is gated under Miri (`04a1fa8`).
- Baseline traps match the interpreter and the spec suite (`2ea6a32`).
- Arguments are checked before baseline code runs (`23214da`).
- Refusal messages from codegen and the runtime are consistent, with `baseline:` and `optimizing:` prefixes (`0e688ac`).

### Notes

- The default configuration is deterministic (`Config::deterministic`).
- The native tier is off for an instance with a step limit, profiling, or debugging.
- `unsafe` code appears in `native_cache/windows.rs`, the Windows ACL checks, and in the `jit`
  dependency.
