# Changelog

All notable changes to `tpt-wasm-capability` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- Capability identifiers, operations, and permissions: `CapabilityId`, `Operation` (with
  `Operation::read`, `write`, and `execute`), `Permission`, and `Permissions` (`d1d0e56`).
- `CapabilityDescriptor`, `CapabilityGrant`, and the `Capability` trait (`d1d0e56`).
- `CapabilitySet` with `register`, `grant`, `revoke`, `has`, `descriptor`, and `authorize`, which
  refuses duplicate registrations, unknown capabilities, unknown operations, and denied
  permissions (`d1d0e56`).
- `Effect`, the record of an operation's observable effect, with `Effect::for_operation`.
- `CapabilityError` and `HostError` describing each refusal.

### Changed

- The crate forbids `unsafe` code with `#![forbid(unsafe_code)]` (`8cf57d9`).
- The README describes the grant model and the check order (`1a44794`).
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- Grants are explicit. There is no default grant and no wildcard.
