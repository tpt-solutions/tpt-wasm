# tpt-wasm-micro

The **Micro Interpreter**, the golden machine of [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

Micro is the canonical, minimal, executable definition of WebAssembly behaviour in this project.
It is deliberately not optimized: it steps through one instruction at a time so that the code
can be read against the specification. Every other execution backend is judged against it. An
optimization is accepted only if the optimized module is indistinguishable from the one this
interpreter runs, in values, traps, memory effects, global effects, and the order of all of them.

> **Pre-1.0.** Applications normally reach this crate through the `Micro` engine mode of
> [`tpt-wasm`](https://docs.rs/tpt-wasm). Use it directly only if you are building tooling
> against the reference semantics.

## Design invariants

- **No `unsafe` code.** The crate is marked `#![forbid(unsafe_code)]`, so the compiler enforces the
  rule.
- **Traps are values, not panics.** A WebAssembly trap is returned as a `Trap` through ordinary
  control flow. A Rust panic in this crate is a bug.
- **Simple over fast.** The machine executes one instruction per step. The code is the
  specification, so readability takes priority over speed.
- **Budgets are explicit.** Step budgets and the deterministic-mode flags come from
  `ExecutionConfig`, so a run has a defined upper bound on work.

## What it provides

| Item | Role |
|---|---|
| `Machine` | The interpreter state. `Machine::run` executes until it produces a `Step` |
| `Step` | The outcome of a run: `Continue` (keep going), `Return(values)` (the call finished), `Trap(trap)`, or `HostCall(call)` (a pending host call the embedder must service before resuming) |
| `HostCall` | A pending host function call, with the function name and its arguments. `Machine::resume_host_call` supplies the results |
| `Frame`, `ControlFrame`, `ControlKind`, `ControlTarget` | Call frames and structured-control state |
| `Store` | The module-level state: functions, instances, memories, tables, globals, data and element segments |
| `MemoryInstance`, `TableInstance`, `GlobalInstance` | The runtime state of each store entity, with `grow`, `read`, `write`, `get`, and `set` |
| `FuncInstance`, `WasmFuncInstance`, `HostFuncInstance` | Functions in the store, either WebAssembly or host |
| `Instance` | An instantiated module |
| `StoreError` | A store operation that was refused |
| `ExecutionConfig`, `ExecutionMode` | Step budgets and the determinism setting. `ExecutionConfig::deterministic()` and `host_dependent()` are the two presets |
| `DeterministicRng` | The seeded random source used in deterministic mode |
| `Instr`, `BlockType`, `BrTable`, `MemArg` | The decoded instruction set the machine executes |
| `decode_body`, `decode_body_with_offsets` | Decode a function body into `Instr` values, optionally with each instruction's byte offset |
| `WASM_PAGE_SIZE` | The size of a linear-memory page, in bytes |

The `execution`, `instr`, `machine`, and `store` modules hold the types above in full.
Profiling is switched on with `Machine::enable_profiling`.

The interpreter also runs multi-value block types, tail calls, typed function references, and rec groups. Exception handling runs here too, when the runtime enables it.

## Where it fits

```
tpt-wasm-decode ──▶ tpt-wasm-validate ──▶ tpt-wasm-micro ◀── tpt-wasm-runtime
                                              ▲
                                              │ reference for every other backend
                          tpt-wasm-codegen / tpt-wasm-opt / tpt-wasm-jit / tpt-wasm-oracle
```

The runtime chooses Micro for `EngineMode::Micro` and for debugging. The differential oracle
(`tpt-wasm-oracle`) runs a module on Micro and on each other backend and compares the results.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-validate`

## Testing

```sh
cargo test -p tpt-wasm-micro
cargo test -p tpt-wasm-spec
```

The core spec-test suite runs against this interpreter, and the differential oracle uses it as
the reference result.

## Minimum supported Rust version

Rust 1.88.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
