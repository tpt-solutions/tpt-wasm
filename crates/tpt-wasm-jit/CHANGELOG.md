# Changelog

All notable changes to `tpt-wasm-jit` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- A machine IR between the verified IR and native code (`f8b2699`), which every target's encoder
  reads (`cdc90d8`).
- Native code for the integer subset of the IR on x86-64, AArch64, and RISC-V 64 (`38d72d8`, `abafd1d`).
- Native floats, calls, indirect calls, and module artifacts (`d1dbc4e`).
- Float operations: `sqrt`, `min`, `max`, and `copysign` on all three targets (`d24bb38`); the
  rounding functions, gated on SSE4.1 for x86-64 (`df3e2a6`); float conversions, reinterpretations,
  and truncations (`84bcbd0`).
- Memory: `memory.size` (`f99df5a`), in-place `memory.grow` for memories with a small maximum
  (`e95fe09`), and loads and stores of every width.
- Globals, through `CompiledModule::call_with_globals` (`3c0343f`).
- Functions with no result, and `unreachable` (`2640278`); count and rotate operations (`a30e65d`).
- Calls to imported functions through `HostCalls`, on x86-64, AArch64, and RISC-V (`a6db45a`,
  `0b1f8d2`).
- Block parameters and locals kept in registers, and callee-saved registers on x86-64 (`db7c1cb`,
  `490108a`, `fb4b8d0`, `cd2178c`, `27d4981`).
- Leaf functions save and restore callee-saved registers, with a test (`7b4373b`).
- Native tail calls on x86-64: a tail call replaces the caller's frame, so a chain runs at the depth of one call (`f16eae9`).
- Native tail calls on AArch64 and RISC-V, with the same sequence as x86-64.
- The machine IR's interpreter runs tail calls (`982870a`).

### Changed

- Native stack is bounded per caller, not per module (`b7380bb`).
- Native code for the function set is documented and reviewed against the code (`c0c288a`).
- The README now describes the supported subset, the refusals, and the safety boundary.
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Removed

- The xmm helpers that no code called (`6b49644`).

### Notes

- Targets: x86-64 Windows and Unix, AArch64 Unix, and RISC-V 64 Unix. Other targets refuse with
  `JitError::UnsupportedTarget`.
- The crate denies `unsafe` code. The only uses are the executable-memory installer and the host
  trampoline, and each block states its invariant.
