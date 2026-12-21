# tpt-wasm-validate

The WebAssembly validation pass for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

Validation takes the structural `Module` produced by the decoder and checks it against the typing
rules of WebAssembly Core. A module that validates is safe to instantiate. A module that does not
validate is rejected before anything runs.

Validation performs no decoding, and it does not instantiate or execute the module. The result is
a `ValidatedModule`, which is the input the rest of the pipeline accepts.

> **Pre-1.0.** Most users should use the [`tpt-wasm`](https://docs.rs/tpt-wasm) facade, which
> re-exports `validate`.

## Usage

```rust
use tpt_wasm_format::Module;
use tpt_wasm_validate::{validate, ValidatedModule, ValidationError};

fn check(module: Module) -> Result<ValidatedModule, ValidationError> {
    validate(module)
}
```

`Validator::new()` followed by `Validator::validate(&self, module)` does the same thing through a
reusable object. The free function `validate` is the common entry point.

## Main types

| Type | Role |
|---|---|
| `validate(Module)` | Validates a module (free function) |
| `Validator` | A validator object, with `validate` as its method |
| `ValidatedModule` | A successfully validated module: the `module` and its `certificate` |
| `ValidationCertificate` | A record of what was checked |
| `ValidationError` | Why a module was rejected, with the location of the failure |

`ValidatedModule` is the boundary for the rest of the pipeline. Code that needs a validated module
asks for this type, so an unvalidated module cannot be passed to the compilers.

## What it checks

- Types of every instruction in every function body, including the operand stack and control
  frames of structured control flow.
- Index spaces: functions, types, tables, memories, globals, tags, elements, and data segments.
- Rec groups, typed function references with subtyping, tail calls, multi-value block types, and the exception-handling rules, which the runtime refuses unless it enables them.
- Constant expressions in initializers.
- Imports and exports, and the start function.
- Reference types, table instructions, bulk memory, and element and data segment rules, as the
  enabled features allow.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-format`

## Testing

```sh
cargo test -p tpt-wasm-validate
```

The crate is also exercised by the upstream test suites through `tpt-wasm-spec`, including the
`assert_invalid` cases.

## Safety

No `unsafe` code.

## Minimum supported Rust version

Rust 1.88.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
