# tpt-wasm

The public embedding API for **TPT-Wasm**, an independent Rust implementation of
WebAssembly Core 3.0.

`tpt-wasm` is the crate most applications should depend on. It re-exports the types needed to
decode, validate, instantiate, and call WebAssembly modules, and the capability types used to
grant a module access to host resources. It contains no execution logic of its own: every call
is routed to one of the engine backends in [`tpt-wasm-runtime`](https://docs.rs/tpt-wasm-runtime).

> **Pre-1.0.** The API is stabilised per release and may change between `0.x` versions.
> Read the [CHANGELOG](CHANGELOG.md) before upgrading.

## Contents

- [Why TPT-Wasm](#why-tpt-wasm)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Choosing an engine mode](#choosing-an-engine-mode)
- [Configuration](#configuration)
- [What the crate re-exports](#what-the-crate-re-exports)
- [Feature status](#feature-status)
- [Safety](#safety)
- [Crate layout](#crate-layout)
- [Testing](#testing)
- [Minimum supported Rust version](#minimum-supported-rust-version)
- [Changelog](#changelog)
- [License](#license)

## Why TPT-Wasm

- **One definition of meaning.** The Micro Interpreter (`tpt-wasm-micro`) is the golden machine.
  Every other execution mode is required to produce the same observable results: values,
  traps, memory and global effects, and the order of all of them.
- **No ambient authority.** A module reaches the outside world only through capabilities the
  embedder explicitly grants. There is no default filesystem, network, clock, or random source.
- **Deterministic when you ask for it.** Virtual time, a seeded random generator, a
  deterministic scheduler, and record/replay of host effects are available through the host.
  Determinism is on by default in `Config`.
- **Checked against the official tests.** The vendored WebAssembly spec suite runs on the
  interpreter and on the compiled backends.

## Installation

Until the first release is published to crates.io, depend on the crate by path or by git:

```toml
[dependencies]
tpt-wasm = { git = "https://github.com/tpt-solutions/tpt-wasm" }
```

The crate requires Rust 1.88 or newer.

## Quick start

The module below is hand-encoded. It is equivalent to

```wat
(module
  (func (export "add") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    i32.add))
```

```rust
use tpt_wasm::{Config, Engine, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let wasm: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
        0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // type section
        0x03, 0x02, 0x01, 0x00, // function section
        0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00, // export "add"
        0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b, // code
    ];

    let engine = Engine::new(Config::default())?;
    let mut instance = engine.instantiate_bytes(wasm)?;
    let out = instance.call("add", vec![Value::I32(2), Value::I32(3)])?;
    assert_eq!(out, vec![Value::I32(5)]);
    Ok(())
}
```

The same flow applies to a module on disk: `Engine::instantiate_file` reads and instantiates
it in one call.

## Choosing an engine mode

`Config::engine_mode` selects the backend. The default is `EngineMode::Micro`.

| Mode | Backend | Use it for |
|---|---|---|
| `Micro` | Micro Interpreter | Reference behaviour, debugging, debug sessions, and per-call deadlines |
| `Baseline` | Baseline compiler (IR, interpreted by the baseline engine) | Predictable execution and differential comparison |
| `Optimizing` | Optimization passes, then the baseline engine | Running with the optimizer's passes enabled |
| `Jit` | Baseline, with each function the JIT accepts running as native machine code | Speed on x86-64, AArch64, and RISC-V 64 |

Every mode is required to give the same results. `Jit` needs the `jit` feature of
`tpt-wasm-runtime`, which is on by default; a function the native compiler refuses runs on the
baseline. The native tier is off for an instance with a step limit, profiling, or debugging,
because native code does not charge steps. The differential oracle (`tpt-wasm-oracle`) exists to
check the requirement that the modes agree.

## Configuration

`Config` is a plain struct with public fields. `Config::default()` gives:

| Field | Default | Meaning |
|---|---|---|
| `engine_mode` | `Micro` | The backend, as above |
| `features` | `Features::default()` | Proposal switches (`reference_types`, `bulk_memory`, `multi_value`, and others) |
| `limits` | `ResourceLimits::default()` | Bounds on a module's memories, tables, and instances |
| `deterministic` | `true` | Time and randomness come from deterministic sources |
| `debugging` / `profiling` | `false` | Enable debug sessions, or per-call profiles |
| `native_cache_dir` | `None` | Directory for cached native code (`jit` feature, Unix and Windows) |
| `native_cache_key` | `None` | Seals cached native code under an embedder key (at least 32 bytes) |
| `max_verification_work` | bounded | Work budget for verifying one module |
| `max_optimization_work` | bounded | Work budget for optimizing one module |
| `host_stack_bytes` | `None` | Host stack size, so `Engine::new` can refuse a call depth that would not fit |
| `max_call_time` | `None` | Wall-clock deadline for one call; Micro mode only |

Set only the fields you change:

```rust
use tpt_wasm::{Config, EngineMode};

let config = Config {
    engine_mode: EngineMode::Baseline,
    ..Config::default()
};
```

## What the crate re-exports

The facade re-exports the public items of these crates:

| Area | Crate | Examples |
|---|---|---|
| Decoding | `tpt-wasm-decode` | `decode`, `encode`, `Module`, `DecodeError`, `EncodeError` |
| Validation | `tpt-wasm-validate` | `validate`, `Validator`, `ValidatedModule`, `ValidationCertificate`, `ValidationError` |
| Runtime | `tpt-wasm-runtime` | `Engine`, `Config`, `EngineMode`, `Features`, `Instance`, `Linker`, `Store`, `RuntimeError` |
| Values | `tpt-wasm-types` | `Value`, `ValueType`, `Trap`, `ResourceLimits` |
| Host | `tpt-wasm-host` | `Host`, `ExecutionMode`, `NetworkPolicy`, `HostError`, `EffectRecord`, `DeterministicRng`, `DeterministicScheduler`, `VirtualClock`, `ControlledFilesystem`, `CapabilityHostFunction` |
| Capabilities | `tpt-wasm-capability` | `Capability`, `CapabilityId`, `CapabilityGrant`, `CapabilityDescriptor`, `CapabilityError`, `Operation`, `Permission`, `Permissions`, `Effect` |
| Resources | `tpt-wasm-resource` | `ResourceId`, `ResourceTable` |
| WASI adapter | `tpt-wasm-wasi` | `WasiAdapter`, `Preview1Function`, `PREVIEW1_MODULE` |

The facade does not re-export the compiler crates, the formal model, or the verification crates.

## Feature status

| Area | Status |
|---|---|
| Binary decoding, validation, instantiation, calls | Implemented for the MVP core and the proposals listed in `Features`: reference types, typed function references, bulk memory, multi-value, multi-memory, tail calls, rec groups, and exception handling (off by default) |
| Core spec suite | The vendored upstream suite runs on the interpreter and the compiled backends |
| Baseline and optimizing modes | Run the implemented IR subset |
| Native code (`Jit` mode) | A subset of the IR compiles to x86-64, AArch64, and RISC-V 64 machine code; everything else runs on the baseline |
| WASI | A capability-backed Preview 1 core with an in-memory filesystem. It is **not** a complete WASI ABI |
| Component Model | Partial, in `tpt-wasm-component`: scalar, string, record, list, option, variant, and result types on the interpreter |
| Command-line tool | `tpt-wasm validate`, `inspect`, `run` and `diff` over the embedding API; numeric arguments only |

## Safety

The facade has no `unsafe` code. The execution path does contain `unsafe` code, and you should
know where it is:

- **`tpt-wasm-jit`** (native code generation, the `jit` feature) maps executable memory and calls
  into it. Its safety boundary is described in that crate's README.
- **`tpt-wasm-runtime`** has `unsafe` code in its Windows native-cache access checks, which call
  the Windows security API.

The native tier is included by default. It is the facade's `jit` feature, so to build without it:

```toml
[dependencies]
tpt-wasm = { git = "https://github.com/tpt-solutions/tpt-wasm", default-features = false }
```

With the feature off, `EngineMode::Jit` is refused and the JIT and AOT crates are not compiled.

The rest of the execution path, the decoder, validator, interpreter, host, capability, and
resource crates, contains no `unsafe` code. The workspace checks this with
`scripts/unsafe-count.sh` in CI.

## Crate layout

`tpt-wasm` sits at the top of the dependency graph. Each crate has its own README.

| Crate | Role |
|---|---|
| [`tpt-wasm-types`](https://docs.rs/tpt-wasm-types) | Values, types, limits, and traps |
| [`tpt-wasm-format`](https://docs.rs/tpt-wasm-format) | Structural representation of a module |
| [`tpt-wasm-decode`](https://docs.rs/tpt-wasm-decode) | Binary decoder and encoder |
| [`tpt-wasm-validate`](https://docs.rs/tpt-wasm-validate) | Validation of decoded modules |
| [`tpt-wasm-micro`](https://docs.rs/tpt-wasm-micro) | Micro Interpreter, the reference semantics |
| [`tpt-wasm-runtime`](https://docs.rs/tpt-wasm-runtime) | Store, instance, linker, and engine |
| [`tpt-wasm-host`](https://docs.rs/tpt-wasm-host) | Capability-oriented host, deterministic time, random, and effects |
| [`tpt-wasm-capability`](https://docs.rs/tpt-wasm-capability) | Capability types and grant checks |
| [`tpt-wasm-resource`](https://docs.rs/tpt-wasm-resource) | Opaque handles to host resources |
| [`tpt-wasm-wasi`](https://docs.rs/tpt-wasm-wasi) | WASI Preview 1 adapter |
| [`tpt-wasm-component`](https://docs.rs/tpt-wasm-component) | Component Model and WIT (partial) |
| [`tpt-wasm-ir`](https://docs.rs/tpt-wasm-ir) | The TPT intermediate representation |
| [`tpt-wasm-opt`](https://docs.rs/tpt-wasm-opt) | Optimization passes over the IR |
| [`tpt-wasm-codegen`](https://docs.rs/tpt-wasm-codegen) | Baseline lowering and engine |
| [`tpt-wasm-jit`](https://docs.rs/tpt-wasm-jit) | Native code for a subset of the IR |
| [`tpt-wasm-aot`](https://docs.rs/tpt-wasm-aot) | Portable, sealed native artifacts |
| [`tpt-wasm-semantics`](https://docs.rs/tpt-wasm-semantics) | Executable formal model of the abstract machine |
| [`tpt-wasm-verify`](https://docs.rs/tpt-wasm-verify) | Verification ladder and projections |
| [`tpt-wasm-spec`](https://docs.rs/tpt-wasm-spec) | Official spec test harness (test only) |
| [`tpt-wasm-oracle`](https://docs.rs/tpt-wasm-oracle) | Differential oracle for fuzzing (not published) |
| [`tpt-wasm-cli`](https://docs.rs/tpt-wasm-cli) | Command-line tool: validate, inspect, run, diff |

The embedding API does not depend on compiler internals or on the formal verification crates.

## Testing

```sh
cargo test --workspace
cargo test -p tpt-wasm-spec      # official spec suites
```

Several tests are reduced or skipped under Miri to keep runs practical.

## Minimum supported Rust version

Rust 1.88, as declared by `rust-version` in the workspace manifest.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/tpt-solutions/tpt-wasm/blob/master/LICENSE-APACHE))
- MIT license ([LICENSE-MIT](https://github.com/tpt-solutions/tpt-wasm/blob/master/LICENSE-MIT))

at your option. Copyright (c) 2026 TPT Solutions.

Contributions are managed through GitHub Issues; see
[CONTRIBUTING.md](https://github.com/tpt-solutions/tpt-wasm/blob/master/CONTRIBUTING.md).
