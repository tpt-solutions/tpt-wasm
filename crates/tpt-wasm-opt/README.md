# tpt-wasm-opt

Optimizing compiler passes over the TPT IR, for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The Micro Interpreter is the golden machine. An optimization is correct only if the optimized
module is indistinguishable from the unoptimized one in every observable respect: values, control
flow, traps, memory effects, global effects, table effects, host effects, and the order of all of
them. The contract the passes must keep is written down in `spec.txt` (section 67), and the
`contract` module is where it is checked.

The pipeline takes an `IrModule` and returns a **new** `IrModule`. It never mutates its input, so a
caller can keep the original and compare the two. That comparison is how the contract is tested.

> **Pre-1.0.** Applications reach these passes through the runtime's `Optimizing` engine mode.

## Entry points

| Function | Role |
|---|---|
| `optimize(&IrModule, OptimizationLevel)` | Run the passes for a level, with the default work budget |
| `optimize_within(&IrModule, OptimizationLevel, limit)` | The same, under an explicit work budget |
| `DEFAULT_OPTIMIZATION_WORK` | The default budget, in optimizer units, that bounds the time a hostile module can take |

Both return an `OptimizationOutcome`, which holds the optimized module (`module`), a report
(`report`), and the parts of both (`into_parts`). The report lists what each pass did in a
`PassReport`, with `instructions_removed` and `blocks_removed` as totals. A module that would exceed
its budget is refused with `OptimizationError`.

## Optimization levels

`OptimizationLevel` selects the passes:

| Level | Passes |
|---|---|
| `None` | No passes. The module is returned unchanged, which keeps the unoptimized path available for differential comparison |
| `Fast` (default) | Local, cheap, and always profitable: constant folding and propagation, control-flow cleanup, dead-code elimination, redundancy elimination (value numbering), memory forwarding, and scheduling |
| `Full` | Everything in `Fast`, plus the passes whose cost grows with the function, including register allocation, which runs last because it needs the final liveness |

Each pass can also be called on its own from its module, which is how the passes are tested.

## Modules

| Module | Contents |
|---|---|
| `analysis` | Reachability, dominators, and the removability checks (`may_trap`, `has_side_effects`, `is_removable`) |
| `graph` | The control-flow graph (`Cfg`) and control-flow simplification |
| `const_fold`, `const_prop` | Constant folding (`fold_function`) and propagation (`propagate`) |
| `dce` | Dead-code elimination (`eliminate`) |
| `lvn`, `memory` | Local value numbering, and memory-access optimization, including bounds-check removal |
| `numeric` | Numeric rules shared by the folding passes |
| `sched` | Instruction scheduling (`schedule_function`) |
| `regalloc` | Register allocation (`Full` only) |
| `contract` | The observable-behaviour contract, and `verify_contract`, which every pass must keep |

`COMPILER_VERSION` identifies the optimizer. It is part of the compilation cache key, so a change to
the passes invalidates cached output.

## Example

```rust
use tpt_wasm_opt::{optimize, OptimizationLevel};
use tpt_wasm_ir::IrModule;

fn optimize_module(ir: &IrModule) -> Result<IrModule, Box<dyn std::error::Error>> {
    let outcome = optimize(ir, OptimizationLevel::Fast)?;
    let (module, report) = outcome.into_parts();
    println!("removed {} instructions", report.instructions_removed());
    Ok(module)
}
```

## Rules every pass follows

- **A local is storage, not an SSA name.** Re-assigning a local kills what the optimizer knew about
  it. A pass that forwards a value across a store must account for that store.
- **A dead result is not a dead instruction.** `i32.div_s` with an unused result still traps, and a
  call to an imported function still reaches the host. `analysis::is_removable` is the one place that
  decides what may go.
- **Instruction order is observable.** A pass may not move a faulting access past a store that could
  change its result, or hoist it above a store that could fault first.
- **Work is bounded.** Every pass that can take time against a large function counts its work, so
  the budget in `optimize_within` applies.

## Testing

```sh
cargo test -p tpt-wasm-opt
```

Each pass is tested on its own. The whole pipeline is compared against the unoptimized module, and
the passes are checked against the Lean model on generated functions. Under Miri, the generated
programs are sampled down to a handful of cases so the run stays practical.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-ir`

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
