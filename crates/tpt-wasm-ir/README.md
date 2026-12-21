# tpt-wasm-ir

The TPT intermediate representation for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The IR is deliberately independent of the Micro Interpreter. It is the form that the optimizer, the
baseline compiler, the native code generator, and the verification layer all work on.

```
Wasm → ValidatedModule → lower_module → IrModule → verify_module → VerifiedIrModule
                                                         │
                              ┌──────────────────────────┼──────────────────────────┐
                              ▼                          ▼                          ▼
                    tpt-wasm-opt (passes)      tpt-wasm-codegen (baseline)  tpt-wasm-verify
```

Lowering is conservative. It accepts the instruction subset this IR version represents and
**rejects** every other construct with `LoweringError`, rather than producing IR that might not
mean the same thing.

> **Pre-1.0.** Applications normally reach the IR through the runtime's `Baseline`, `Optimizing`,
> and `Jit` engine modes.

## Main types

| Type | Role |
|---|---|
| `IrModule` | A lowered module: functions, imports, globals, memories, tables, element and data segments |
| `IrFunction`, `BasicBlock`, `BlockId` | A function as a control-flow graph of basic blocks |
| `ValueId` | A name for a value defined by an instruction or a block parameter |
| `IrInstr` | An instruction; each result is a value |
| `Terminator` | How a block ends: branch, conditional branch, return, trap, or unreachable. `successors` lists the targets |
| `IrImport`, `IrImportSource` | Imports, and where they come from |
| `IrGlobal`, `IrMemory`, `IrTable`, `IrDataSegment`, `IrElementSegment`, `IrElementInit` | Module-level entities |
| `MemoryLoad`, `MemoryStore`, `BoundsCheck` | Memory accesses, with their width and the check each needs |
| `IrValue` | A constant value |
| `LoweringError` | Why a construct was refused |
| `VerificationError` | Why a lowered module failed IR verification |
| `IrVerificationCertificate`, `VerifiedIrModule` | The proof that a module verified, and the verified module itself |
| `ConstExprError` | Why a constant expression cannot be evaluated |

## Main functions

- `lower_module(&ValidatedModule) -> Result<IrModule, LoweringError>` lowers a validated module.
- `lower_and_verify` lowers and then verifies, returning a `VerifiedIrModule`.
- `verify_module(&IrModule)` checks an existing module and returns its certificate.
  `verify_module_within` does the same under a work budget, and `DEFAULT_VERIFICATION_WORK` is the
  default budget.
- `eval_const` and `const_expr_i32` evaluate constant expressions; `reads_globals` reports whether an
  expression reads a global.
- `instruction_operands`, `instruction_results`, and `terminator_operands` describe the values each
  instruction and terminator uses and defines. The optimizer relies on them.

## Example

```rust
use tpt_wasm_ir::lower_module;
use tpt_wasm_validate::ValidatedModule;

fn lower(validated: &ValidatedModule) {
    match lower_module(validated) {
        Ok(ir) => println!("{} functions", ir.functions.len()),
        Err(error) => println!("not in the supported subset: {error:?}"),
    }
}
```

## Design rules

- **A local is storage, not an SSA name.** A local can be assigned again, so a value's definition
  does not fix its contents for the whole function. Passes must account for re-assignment.
- **Instruction order is observable.** Traps are events, and the position of a trap is part of the
  behaviour. No pass may move a trapping operation across a store that could change its outcome.
- **A dead result is not a dead instruction.** An unused `i32.div_s` still traps, and a call to an
  imported function still reaches the host.
- **The verifier is the gate.** A module that fails `verify_module` is not handed to a backend.

The optimization passes in `tpt-wasm-opt` are written against these rules.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-format`
- `tpt-wasm-validate`

## Testing

```sh
cargo test -p tpt-wasm-ir
```

Lowering also covers multi-value block types, typed function references, and tail calls, which are the `TailCall` and `TailCallIndirect` terminators.

Lowering is exercised by the core spec suite through the baseline backend, and by the differential
harness, which compares the backends on generated programs. The verifier has its own tests for the
rules above.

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
