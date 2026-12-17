# Getting started

This page gets you from nothing to a running WebAssembly module in a few minutes. For the
design behind it, read [docs/architecture/overview.md](architecture/overview.md).

## 1. Add the crate

TPT-Wasm is not yet on crates.io, so depend on it from git:

```toml
[dependencies]
tpt-wasm = { git = "https://github.com/tpt-solutions/tpt-wasm" }
```

You need Rust 1.88 or newer.

## 2. Run the examples

Clone the repository and run the examples in the `tpt-wasm` crate:

```sh
git clone https://github.com/tpt-solutions/tpt-wasm
cd tpt-wasm
cargo run -p tpt-wasm --example add           # one export, one call
cargo run -p tpt-wasm --example engine_modes  # one module, every engine mode, results compared
cargo run -p tpt-wasm --example capabilities # a guest is refused until its capability is granted
cargo run -p tpt-wasm --example two_instances  # one module calls an export of another
```

| Example | Shows |
|---|---|
| `add` | Building an engine, instantiating bytes, calling an export |
| `engine_modes` | Running the same module on `Micro`, `Baseline`, `Optimizing` and `Jit`, and asserting that they agree |
| `capabilities` | Registering a capability, backing a guest import with it, and the refusal before the grant |
| `two_instances` | Defining one instance in the linker, and importing its export into a second instance |

## 3. Call your own module

`Engine::instantiate_bytes` takes the bytes of a binary module, and `Engine::instantiate_file`
reads one from disk:

```rust
use tpt_wasm::{Config, Engine, Value};

let engine = Engine::new(Config::default())?;
let mut instance = engine.instantiate_file("my_module.wasm")?;
let out = instance.call("my_export", vec![Value::I32(7)])?;
```

The library takes binary modules. The examples hand-encode a few bytes so that they need no
extra tools. The `tpt-wasm` command line also accepts text: a `.wat` file is compiled first.

```sh
cargo run -p tpt-wasm-cli -- run add.wat add i32:2 i32:3
```

Text is compiled by the `wat` crate, which is a dependency of the command line only. The library
itself stays binary-only, so an embedding application that wants text input adds that crate
itself.

## 4. Choose an engine mode

`Config::default()` uses `EngineMode::Micro`, the reference interpreter. It is the slowest mode
and the one every other mode is checked against. For speed, select a compiled mode:

```rust
use tpt_wasm::{Config, EngineMode};

let config = Config {
    engine_mode: EngineMode::Jit, // or Baseline / Optimizing
    ..Config::default()
};
```

`Jit` needs the `jit` feature. It is on by default in the `tpt-wasm` crate. Build with
`default-features = false` to leave the native tier out.

## 5. Grant capabilities, not ambient access

A module has no filesystem, network, clock or randomness unless you grant it. See
[docs/host/capabilities.md](host/capabilities.md) for the capability model and
`tpt-wasm-host` for the host implementations.

## Where to next

- [README](../README.md): what the project is and how its layers fit together
- [crates/tpt-wasm/README.md](../crates/tpt-wasm/README.md): the full embedding API and its configuration table
- [docs/standards/compat.md](standards/compat.md): which WebAssembly proposals are implemented, and how well they are tested
- [todo.md](../todo.md): the milestone tracker, including what is not done yet
