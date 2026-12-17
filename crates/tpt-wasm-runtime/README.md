# tpt-wasm-runtime

The WebAssembly runtime for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm): the `Engine`,
`Linker`, `Instance`, and `Store` that take a module, check it, and run calls on the backend an
embedder chose.

The runtime is the execution boundary. It validates a module, builds explicit store state, and
drives one of four backends:

| Backend | What runs the code |
|---|---|
| Micro Interpreter (`tpt-wasm-micro`) | The reference semantics, one instruction at a time |
| Baseline (`tpt-wasm-codegen`) | The lowered IR, run by the baseline engine |
| Optimizing (`tpt-wasm-opt` then the baseline) | The IR after the optimization passes |
| Native (`tpt-wasm-jit`, the `jit` feature) | Machine code for the functions the JIT accepts, falling back to the baseline |

> **Pre-1.0.** Most users should depend on the [`tpt-wasm`](https://docs.rs/tpt-wasm) facade,
> which re-exports the types in this crate.

## Main types

| Type | Role |
|---|---|
| `Engine` | Owns a `Config`, validates and compiles modules, and creates instances |
| `Config` | Engine mode, features, resource limits, determinism, debugging, profiling, cache, and budgets |
| `EngineMode` | `Micro` (default), `Baseline`, `Optimizing`, or `Jit` |
| `Features` | Proposal switches such as `reference_types`, `bulk_memory`, `multi_value`, and `tail_call` |
| `Instance` | An instantiated module. `Instance::call(name, args)` runs an exported function |
| `Linker` | Resolves imports to host functions (`HostFunction`) and to other instances |
| `Caller` | The view of the calling instance that a host function receives |
| `Store` | Module-level state: memories, tables, globals, functions, and instances |
| `MemoryView` | Read and write access to an instance's linear memory from the host |
| `CompilationCache`, `CacheStats` | An in-process cache of compiled modules, with hit and miss counts |
| `DebugSession`, `StopReason`, `FrameInfo` | Breakpoints, stepping, and frame inspection (Micro mode) |
| `SourceLocation` | A source position for a program counter, from DWARF line tables |
| `Reproduction`, `ExecutionArtifact` | A record of a run that can be checked against the same configuration |
| `RuntimeError`, `StoreError` | Failures from instantiation, linking, and calls |

## Usage

```rust
use tpt_wasm_runtime::{Config, Engine, EngineMode, Value};

fn run(bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config { engine_mode: EngineMode::Baseline, ..Config::default() };
    let engine = Engine::new(config)?;
    let mut instance = engine.instantiate_bytes(bytes)?;
    let results = instance.call("run", vec![Value::I32(7)])?;
    println!("{results:?}");
    Ok(())
}
```

`Engine::instantiate_bytes` decodes, validates, and instantiates raw bytes.
`Engine::instantiate_file` does the same for a file, `Engine::instantiate` takes a decoded
`Module`, and `Engine::instantiate_validated` takes a module that has already been validated.
`Engine::instantiate_bytes_with_linker` resolves imports through a `Linker` you have filled.

### Importing host functions

Build a `Linker`, register each import the module needs with `Linker::define_function`
(a host function), `Linker::define_instance` (a whole instance), or `Linker::define_export`,
and then instantiate through it with `Linker::instantiate` or
`Engine::instantiate_bytes_with_linker`. A host function implements the `HostFunction` trait and
receives a `Caller`.

Imports that are not defined fail with `RuntimeError::MissingImport`. A definition whose
signature does not match fails with `RuntimeError::IncompatibleImport`, and defining the same name
twice fails with `RuntimeError::DuplicateDefinition`.

## Engine modes in detail

| Mode | Pipeline | Status |
|---|---|---|
| `Micro` | Decode, validate, Micro Interpreter | Complete for the implemented feature set. Supports step limits, profiling, debugging, and `max_call_time` |
| `Baseline` | Validate, IR, baseline engine | Runs the implemented IR subset |
| `Optimizing` | Validate, IR, optimization passes, baseline engine | Runs the passes implemented in `tpt-wasm-opt` |
| `Jit` | Baseline, with accepted functions as native code | Native code for the JIT subset on x86-64, AArch64, and RISC-V 64; needs the `jit` feature |

Two rules govern the compiled modes:

- A module the engine cannot run in a mode is refused with `RuntimeError::Refused` or
  `RuntimeError::UnsupportedFeature`, not run incorrectly.
- Each mode is required to match Micro's results, traps, and host effects. The differential
  tests in the workspace check this.

## Configuration highlights

- **Determinism.** `Config::deterministic` is `true` by default. The engine then takes time and
  randomness from deterministic sources. Turn it off only for a module that needs host time or
  randomness.
- **Limits and budgets.** `limits` bounds memories, tables, and instances. `max_verification_work`
  and `max_optimization_work` bound how much work one module may cost, so a hostile module cannot
  take unbounded time to verify or optimize.
- **Host stack.** The recursive tiers use host stack for each level of Wasm call. Setting
  `host_stack_bytes` lets `Engine::new` refuse a call depth that would not fit on the stack.
- **Deadlines.** `max_call_time` traps a call that runs past a wall-clock limit with
  `Trap::DeadlineExceeded`. It is enforced by the Micro interpreter only, so `Engine::new` refuses it in
  any other mode. A deadline makes a trap depend on the clock, so it is off by default.
- **Native cache.** `native_cache_dir` keeps compiled native code between processes. The
  directory must belong to the current user and be writable by no one else; use
  `default_native_cache_dir` for a suitable location. `native_cache_key` seals every entry under a
  key, so a cache written without the key is recompiled rather than loaded. The native cache works
  on Unix and Windows.

## Debugging and profiling

- `Config::debugging` allows a `DebugSession` on the Micro engine. A session supports breakpoints by
  function and program counter, `step`, `run`, and inspection of the stack, the operand stack, and
  globals. A session that has returned or trapped refuses further steps with
  `DebugSessionFinished`, and an open session blocks direct use of the store with
  `DebugSessionActive`.
- `Config::profiling` records per-function step counts and host-call counts for each call. Read
  them with `Instance::last_call_profile`, `last_call_host_calls`, and `last_call_steps`.
- `Instance::last_call_host_trace` returns the host calls of the last call, in order.

## Where it fits

```
tpt-wasm-host ─┐
tpt-wasm-wasi ─┼──▶ tpt-wasm-runtime ──▶ tpt-wasm-micro
               │          │
               │          ├──▶ tpt-wasm-ir ──▶ tpt-wasm-opt ──▶ tpt-wasm-codegen
               │          ├──▶ tpt-wasm-jit / tpt-wasm-aot   (feature `jit`)
               │          └──▶ tpt-wasm-decode / tpt-wasm-validate
               │
               └── tpt-wasm-capability (capability grants for host functions)
```

The host and WASI crates depend on the runtime to link their functions into an instance. The
runtime does not depend on them.

## Safety

The runtime's own code contains no `unsafe` code, except for the Windows native-cache access
checks in `native_cache/windows.rs`, which call the Windows security API. Each block there is
annotated with the invariant it relies on. The `jit` feature pulls in `tpt-wasm-jit`, which has
its own `unsafe` code; see that crate's README for its safety boundary.

## Testing

```sh
cargo test -p tpt-wasm-runtime
cargo test -p tpt-wasm-spec
```

The core spec suite runs through the runtime on the Micro engine and the baseline compiler, and
on the native tier with `cargo test -p tpt-wasm-spec --features native`. A test that recurses
100,000 levels deep is skipped under Miri.

## Minimum supported Rust version

Rust 1.80.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
