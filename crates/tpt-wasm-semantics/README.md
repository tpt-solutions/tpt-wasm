# tpt-wasm-semantics

An executable Rust model of the WebAssembly abstract machine, for
[TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The crate models the Core specification's configuration and transition boundary. A
`Configuration` holds the store, the frame stack, and the operand stack, and `step` moves the
configuration forward by one transition. It is written to be read against the specification, not
to run programs quickly.

It deliberately does **not** depend on the Micro Interpreter or on compiler internals. Its
correspondence with the other implementations is checked separately by `tpt-wasm-verify`, and by the
Lean 4 development in the repository's `formal/` directory.

> **Pre-1.0.** This is a verification artifact. To run modules, use
> [`tpt-wasm`](https://docs.rs/tpt-wasm).

## Main types

| Type | Role |
|---|---|
| `Configuration` | The machine state: the store, the frame stack, and the operand stack |
| `Store` | Functions, globals, memories, and tables as the model sees them |
| `MemoryState`, `TableState`, `GlobalState`, `FunctionState` | The state of each store entity |
| `Frame`, `ControlFrame`, `ControlKind` | Call frames and structured-control state |
| `Instruction` | The instructions the model steps through, with their operation enums (`LoadOperation`, `StoreOperation`, `IntegerConversion`, `FloatConversion`, `UnaryOperation`, `Comparison`, and others) |
| `MemArg` | The memory-access immediate: alignment and offset |
| `Transition` | The result of one step |
| `ModelError` | A transition the model refuses |

## Stack discipline

The configuration exposes the operand-stack and control-stack operations the specification
describes:

- values: `push_value`, `pop_value`, `pop_typed`, and the typed pops `pop_i32`, `pop_i64`,
  `pop_f32`, `pop_f64`;
- frames: `push_frame`, `pop_frame`;
- control: `push_control`, `pop_control`;
- `step`, which applies one instruction, and `value_type`, which reports the type of a value.

## Relationship to the proofs

- `check_invariants` checks the state invariants at run time.
- The `formal/` directory holds the Lean 4 model and its proofs.
- `tpt-wasm-verify` projects IR functions into this model, so that the IR can be checked against
  it.

## Design rules

- **Read against the specification.** Each transition is written to match a specification rule,
  so review compares the two directly.
- **No shortcuts.** The model does not share code with the interpreter it is compared against.

## Testing

```sh
cargo test -p tpt-wasm-semantics
```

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
