# tpt-wasm-component

The WebAssembly Component Model for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm), as a
layer above Core Wasm.

A component is decoded into its sections, its nested core modules are instantiated on a runtime
`Engine`, and its exported functions are lifted from the Canonical ABI into Rust values. Its
imported functions are lowered back to core functions, and each import is granted as a capability.
The Micro interpreter knows nothing about components. This crate depends on the runtime to run the
core modules a component nests.

> **Pre-1.0 and partial.** The supported scope, and what is still refused, is described in
> [`docs/standards/component-model.md`](../../docs/standards/component-model.md).

## Contents of the crate

| Module | Contents |
|---|---|
| root | `Component`, `ComponentInstance`, `ComponentValue`, `ComponentType`, `Imports`, `ComponentError`, and the Canonical ABI |
| `wit` | WIT parsing: `WitDocument`, `PackageName`, `WitInterface`, `WitWorld`, `WitFunction`, `WitImport`, `WitTypeDef`, and `WitError` |

## What it does

- **Decodes a component.** The preamble, the sections, the nested core modules, and the type,
  core-instance, alias, import, canon, and export sections.
- **Instantiates core instances** on an `Engine`, binding each import to an earlier instance or to
  an inline export. Instance imports and instance aliases work, so a componentized guest can run.
- **Lifts exported functions** over:
  - scalars: `bool`, the small integers, `char`, and the 32- and 64-bit numbers;
  - strings in UTF-8, UTF-16, and `latin1+utf16`;
  - records, tuples, lists, options, enums, flags, results, and variants.
  - Parameters beyond 16 flat values are passed indirectly. A lifted result is read, and its
    post-return function runs afterwards.
- **Lowers imported functions** to core functions. Each import is a capability, granted in a
  `CapabilitySet` and checked at instantiation and on every call. On the interpreter, a lowered
  import can return a string or a list, which is written through linear memory.
- **Checks signatures.** `Imports::define_typed_function` checks an embedder import against the
  type the component declares, and `same_function_type` compares two function types structurally.
- **Reads WIT.** `wit::parse` reads one WIT document, `wit::load_directory` reads a package
  directory, and `wit::capability_ids_across` maps a world's imports to capability ids across
  several documents. Scalar, record, enum, list, option, tuple, and result signatures map to
  component types.

## What it does not do yet

- Resources (`own` and `borrow`), futures and streams, and async functions.
- Fetching packages that a WIT document names. Only the documents you supply are read, and
  resource types are not part of the capability mapping.

## Example

```rust,ignore
use tpt_wasm_component::{Component, ComponentValue, Imports};
use tpt_wasm_runtime::{Config, Engine};

fn greet(bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(Config::default())?;
    let component = Component::decode(bytes)?;
    let mut instance = component.instantiate(&engine)?;
    let result = instance.call_export("greet", vec![ComponentValue::String("hi".into())])?;
    println!("{result:?}");
    Ok(())
}
```

A component that imports host functions is instantiated with `Component::instantiate_with(&engine,
&imports)`, where `Imports` holds each import's function, defined with `Imports::define_function` or
`Imports::define_typed_function`, and a `CapabilitySet` if the imports are to be granted.
`ComponentValue` covers the lifted value types, including `String`, `Bool`, `Char`, `Record`,
`List`, `Option`, and `Enum`.

## Testing

```sh
cargo test -p tpt-wasm-component
```

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-format`
- `tpt-wasm-decode`
- `tpt-wasm-runtime`
- `tpt-wasm-capability`

## Safety

No `unsafe` code. The crate is marked `#![forbid(unsafe_code)]`.

## Minimum supported Rust version

Rust 1.80.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
