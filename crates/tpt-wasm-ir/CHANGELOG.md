# Changelog

All notable changes to `tpt-wasm-ir` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- The TPT IR, with `IrModule`, `IrFunction`, basic blocks, `IrInstr`, and `Terminator`, and
  lowering from a validated module through `lower_module` (`d1d0e56`).
- Multi-block IR with dominance verification (`bb9c476`).
- Structured control flow, memory, globals, calls, and tables (`b3216ac`).
- Reference instructions (`74bc07f`), and host-boundary support for calls (`8546b73`).
- Table and global imports on both backends (`0481815`).
- `table.get` and `table.set` (`aefc6b3`), table instructions with passive element segments
  (`63f1cc9`), and deferred element offsets with host function references (`b075ac6`).
- Bulk memory instructions (`8300d50`), data segments whose offset is an imported global
  (`f516885`), and globals initialized from other globals (`8e3045f`).
- Cross-instance calls (`2119813`) and modules with more than one memory (`808f5e3`).
- `lower_and_verify` and `verify_module`, with `VerifiedIrModule` and an `IrVerificationCertificate`.
- `verify_module_within`, with the `DEFAULT_VERIFICATION_WORK` budget (`e96ef83`).
- Multi-value block types are lowered, and a block's parameters are handed to its body (`be759b1`).
- Tail calls are lowered as terminators; a host callee lowers as a host call and a return (`982870a`).
- Typed function references and rec groups are carried through lowering (`4141f7d`, `ea57c83`).

### Changed

- Verification work is bounded, and the dominance walk follows defined values (`e96ef83`).
- Predecessor lists are built once and branch targets are indexed (`498a709`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- Lowering is conservative. It refuses any construct this IR version does not represent.
- The IR is independent of the Micro interpreter. The optimizer and the backends are written against
  the rules in the README.
