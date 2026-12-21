# Changelog

All notable changes to `tpt-wasm-component` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from 1.0; before that, breaking
changes can appear in any `0.x` release.

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- WIT reading: `wit::parse` reads one document, `wit::load_directory` reads a package directory
  (`6689ea8`), and `wit::capability_ids_across` maps a world's imports to capability ids across
  several documents (`50b8689`, `ac56033`).
- WIT signatures map to component types: scalar functions (`c17647c`), and record, enum, list,
  option, tuple, and result types (`4e01cc2`). A WIT signature is compared structurally with a
  component's import (`3f20f9e`).
- Component decoding, including the nested core modules, the type, core-instance, alias, import,
  canon, and export sections, and instantiation of core instances on an `Engine`.
- Instance imports and instance aliases, so a componentized guest runs (`fe37149`).
- Lifting exported functions over `bool`, the small integers, and `char` (`89ae683`), UTF-8 strings
  through linear memory (`ecd7638`), UTF-16 and `latin1+utf16` strings (`5ceaab0`), records,
  tuples, lists, options, enums, flags, results, and variants (`13d4d33` to `8481c9e`).
- Parameters past 16 flat values passed indirectly (`ea7a8b2`), and post-return functions run after
  a lifted result is read (`af4b56a`).
- One recursive Canonical ABI engine for every value type (`412d12f`).
- Lowering imported functions to core functions, each granted as a capability and checked before
  and during each call (`eb9a9f7`), with embedder functions checked against the declared import type
  (`bee8d3a`). Lowered imports pass compound values directly (`ee51d4b`) and return strings and
  lists through linear memory on the interpreter (`5f5e893`).
- `Imports`, `ComponentValue`, `ComponentType`, and `ComponentError`.
- Type aliases of scalar-only instance types, with dispatch tests (`1db9d28`).

### Changed

- A consumer that does not share the lowered import's memory is refused (`2b4f4ee`).
- `b7986b5`: an inline export can name a memory, so consumers share it.
- The minimum supported Rust version is 1.88 (`2d0180b`).

### Notes

- Not yet supported: resources (`own` and `borrow`), futures and streams, and async functions.
- The crate depends on `tpt-wasm-runtime` to run the core modules a component nests. The Micro
  interpreter knows nothing about components.
