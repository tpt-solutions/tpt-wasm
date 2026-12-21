# tpt-wasm-codegen

The baseline code generator for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The baseline favours **correctness, startup time, predictable output, and easy debugging** over
peak performance. Peak performance is the optimizing pipeline's job (`tpt-wasm-opt`), and native
machine code is the job of `tpt-wasm-jit`.

```
Wasm → TPT IR (tpt-wasm-ir) → baseline lowering → BaselineFunction → execution
```

> **Status.** The baseline lowers the straight-line MVP instruction set and the structured control
> flow the IR represents, and runs it through a host boundary, with shared memories, tables, and
> globals across instances, and runs tail calls and multi-value block types. **This crate does not emit machine code.** `TargetArch` names the
> planned targets (`X86_64`, `Aarch64`, `Riscv64`) for the code generation that `tpt-wasm-jit`
> provides in part. Use `EngineMode::Jit` in `tpt-wasm-runtime` for native code.

## Main items

| Item | Role |
|---|---|
| `lower_module(&IrModule)` | Lower every function of a module to a `BaselineFunction` |
| `lower_function(&IrFunction)` | Lower one function |
| `BaselineFunction`, `BaselineBlock`, `BaselineOp` | The lowered form: blocks of operations |
| `BaselineModule` | A lowered module, with its functions, memory, tables, and globals |
| `BaselineMemory`, `BaselineTable` | Linear memory and tables a lowered module runs against |
| `BaselineFunction::execute`, `execute_with` | Run a lowered function, alone or with a module's function table |
| `HostBoundary` (trait) | The embedder's implementation of host calls |
| `HostCallFailure` | A failed host call |
| `SharedMemory`, `SharedTable`, `SharedGlobal` | Shared state that several instances use together |
| `TargetArch` | The target names for native generation |
| `CodegenError`, `BaselineError` | Why lowering or execution failed |

## Execution limits

The baseline's contract includes limits:

- `set_max_call_depth` bounds the call stack, so runaway recursion becomes a trap instead of
  exhausting the host stack.
- `set_max_execution_steps` bounds the instruction budget. `call_counted` reports how many steps a
  call used, and `call_profiled` reports the steps per function.
- `set_max_memory_pages` bounds linear memory growth. `BaselineMemory::reserve_for_growth` reserves
  address space up to `MAX_RESERVED_PAGES` for in-place growth.

## Example

```rust
use tpt_wasm_codegen::lower_module;
use tpt_wasm_ir::IrModule;

fn lower(ir: &IrModule) {
    match lower_module(ir) {
        Ok(functions) => println!("lowered {} functions", functions.len()),
        Err(error) => println!("not lowered: {error:?}"),
    }
}
```

## Design rules

- **Simple lowering.** Each IR construct maps to a small number of baseline operations, so the
  output can be read and debugged by eye.
- **Shared state is explicit.** Memories, tables, and globals shared between instances are wrapped
  in `Shared*` types; nothing is shared by accident.
- **Traps are values.** A trap is returned as `BaselineError::Trap`, which the runtime maps to the
  same trap the interpreter reports.

## Testing

```sh
cargo test -p tpt-wasm-codegen
```

The baseline is checked against the Micro Interpreter by the core spec suite and by the
differential harness, which compares both backends on generated programs. Under Miri, the
generated-program comparison is skipped.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-ir`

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
