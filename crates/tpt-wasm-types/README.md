# tpt-wasm-types

Semantic value and type definitions for WebAssembly, used by every other crate in
[TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

This crate is the shared vocabulary. It defines what a WebAssembly value, type, limit, and trap
*is*. It has no dependencies on other tpt-wasm crates, and it does not depend on any
machine-register representation, so every layer above it can agree on meaning without sharing
implementation details.

> **Pre-1.0.** Part of the TPT-Wasm workspace. Most users should use the
> [`tpt-wasm`](https://docs.rs/tpt-wasm) facade, which re-exports these types.

## What it provides

| Item | Description |
|---|---|
| `Value` | A runtime value: `I32(i32)`, `I64(i64)`, `F32(u32)`, `F64(u64)`, `V128(u128)`, and `Ref(RefValue)` |
| `RefValue` | A reference value (a function, host, or null reference) |
| `ValueType` | The value types: `I32`, `I64`, `F32`, `F64`, `V128`, and the reference types |
| `ReferenceType`, `RefType` | Reference types, such as `funcref` and `externref` |
| `FunctionType` | A function signature: parameter and result types |
| `ResultType` | A sequence of value types, used for results and block types |
| `MemoryType`, `TableType`, `GlobalType`, `TagType` | The types of the module-level entities |
| `Limits` | Minimum and optional maximum sizes |
| `ResourceLimits` | Bounds an embedder can impose on a module: memory pages, table elements, instances, stack and call depth, and execution steps |
| `Trap` | Every WebAssembly trap condition, as data |
| `GuestMemory` (trait) | Read and write access to a module's linear memory, for callers that need it without the runtime |

Floating-point values are stored as their raw bits, so NaN payloads survive round trips and
comparisons can be exact.

## Classification

- `ValueType::is_mvp_numeric` reports whether a type belongs to the MVP numeric set.
- `ValueType::is_supported` reports whether this implementation supports the type.

## Example

```rust
use tpt_wasm_types::{Value, ValueType};

let v = Value::I32(7);
assert!(ValueType::I32.is_mvp_numeric());
assert!(matches!(v, Value::I32(7)));
```

## Design rules

- **Traps are data.** A trap is a `Trap` value returned through ordinary control flow. It is never
  a Rust panic.
- **No machine details.** Nothing here refers to registers, calling conventions, or memory
  addresses of the host.
- **Changes ripple outward.** Every crate uses these types. Treat a change to a public variant or
  field as a breaking change, and expect it to be noticed everywhere.

## Dependencies

None on other tpt-wasm crates.

## Testing

```sh
cargo test -p tpt-wasm-types
```

## Safety

No `unsafe` code.

## Minimum supported Rust version

Rust 1.80.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
