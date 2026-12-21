# Changelog

All notable changes to `tpt-wasm-playground` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

### Added

- A browser page that runs a module on every mode and checks that the results agree (`ed69ee5`).

### Notes

- The crate is not published. It builds the facade for `wasm32` without the JIT.
