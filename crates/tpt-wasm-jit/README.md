# tpt-wasm-jit

The JIT compiler for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

> **Status: partial.** The crate compiles a subset of the IR to x86-64, AArch64, and RISC-V 64
> machine code, and that subset is checked against the Micro interpreter. The `Engine` reaches it
> through `EngineMode::Jit` in `tpt-wasm-runtime`, which needs that crate's `jit` feature: each
> function the compiler accepts runs natively, and the rest run on the baseline.

## Public API

| Item | Role |
|---|---|
| `compile(&IrFunction)` | Compile one function on its own. It cannot call anything, since a call needs its module |
| `compile_module(&IrModule)` | Compile every function of a module together, so they can call each other |
| `CompiledFunction` | A compiled function. `call`, `call_i64`, `call_with_memory`, and `call_raw` run it; `code_bytes`, `params`, and `result` describe it |
| `CompiledModule` | A compiled module. `call`, `call_with_globals`, `call_with_memory`, `call_with_host`, and `call_with_host_results` run its functions |
| `HostCalls` (trait) | The host side of calls to imported functions |
| `LinearMemory` | Linear memory that the caller lends to compiled code |
| `JitError` | Why a function was refused (`Unsupported`), trapped (`Trap`), or could not run on this target (`UnsupportedTarget`) |
| `target_id()` | The name of the current target, with `+sse4.1` where it applies. `tpt-wasm-aot` records it |
| `mir` | The machine-level IR that every target's encoder reads |

Compilation has three steps. The verified IR is lowered to the machine IR in `mir`, the encoder for
the target turns that into machine code, and the code is installed as executable memory. The
installation step and the host trampoline are the only places this crate uses `unsafe` code.

## What it compiles

A function whose parameters and result are `i32`, `i64`, `f32`, or `f64`, and whose body is:

- `i32`, `i64`, `f32`, and `f64` constants; reads and writes of parameters and declared locals
  (`local.get`, `local.set`, `local.tee`);
- the integer operations `add`, `sub`, `mul`, `and`, `or`, `xor`, the shifts `shl`, `shr_s`,
  and `shr_u`, the comparisons, `eqz`, and `select`, at both widths;
- the float operations `add`, `sub`, `mul`, `div`, `min`, `max`, `copysign`, `sqrt`, the rounding
  functions `ceil`, `floor`, `trunc`, and `nearest`, the comparisons (with NaN handled as Wasm
  requires), and `neg` and `abs`. On x86-64 the rounding functions need SSE4.1, so the target name
  records it, and they are refused on a host without it;
- integer loads and stores of every width, `f32` and `f64` loads and stores, and `memory.size`, which is fixed during a call;
- direct calls to other functions of the same module, when they are compiled together with
  `compile_module`; a call is made through a table of entry points in the call context, and
  a call past the call-depth limit traps as it does on Micro;
- the conversions between integers and floats (signed and unsigned, including the 64-bit
  unsigned sources), between `f32` and `f64`, and the bit reinterpretations. The float-to-integer
  truncations trap as Micro does, on a NaN, an infinity, or a value out of range; on x86-64 they
  need SSE4.1, as the rounding functions do;
- indirect calls through the module's table, when that table is defined in the module and not
  exported (so no other instance can write it). The index and the slot's signature are checked
  in the order Micro checks them, and each slot must hold a function compiled in the same module;
- unconditional and conditional branches, including loops, and a return.
- **Tail calls** replace the caller's frame. A tail call hands its callee and arguments to the caller, which runs the callee in its own place before it returns, so a chain of tail calls runs at the depth of one call. This is compiled on x86-64, AArch64, and RISC-V 64.

Everything else is refused with `JitError::Unsupported`. That includes calls through an imported or exported table, a `memory.grow` of a memory that is not reserved
(a memory whose maximum is above 256 pages, or none), and frames larger than the encoder's limit. A
function that calls one of those is refused too. A single function compiled with `compile` on its own
cannot call anything, since a call needs the module it belongs to.

The rest of the subset is compiled with the module it belongs to:

- **Globals** are read and written through an array the caller provides, with
  `CompiledModule::call_with_globals`.
- **`memory.grow`** is compiled in place for a memory whose maximum is at most 256 pages (16 MiB).
  The caller reserves that maximum, with `CompiledModule::call_with_memory`, and the code grows into
  it. A grow past the reservation returns -1, as a grow past the maximum does.
- **Calls to imported functions** go through a `HostCalls` the caller provides, with
  `CompiledModule::call_with_host`. Arguments and results are words, a failed host call ends the
  native call with a failed status, and the host records its own failure. This is compiled on
  x86-64, AArch64, and RISC-V.

Registers: in a function that makes no call, values within a block, and locals and block parameters
across blocks, are kept in registers where one is free. On x86-64 a leaf function saves the callee-saved
registers it uses and restores them on every return.

Division and remainder, signed and unsigned, are compiled with Wasm's traps. A zero divisor
and `i32::MIN / -1` return `JitError::Trap`, the same trap Micro reports. The return value
is 64 bits: the low half is the result and the high half carries a trap status, so a trap
needs no separate channel.

## Use

```rust,ignore
let function: &tpt_wasm_ir::IrFunction = /* a verified, lowered function */;
let compiled = tpt_wasm_jit::compile(function)?;
let result = compiled.call(&[7, 35])?;
```

A compiled function takes any number of `i32` arguments. Memory is passed as a slice, and a call
without memory traps on any access.

```rust,ignore
let mut memory = vec![0u8; 65536];
let result = compiled.call_with_memory(&[16, 7], &mut memory)?;
```

## Safety boundary

The crate denies `unsafe` code. Two places use it. The `exec` module maps executable memory: it writes
the code to a read-write page, then changes the page to read-execute, and never has a page that is both
writable and executable. The host trampoline is the one function through which compiled code calls a
host import: it rebuilds the slices of the call's words and memory, catches any panic from the host so the
panic does not unwind through compiled frames, and reports a failure through the context status. Each
`unsafe` block states the invariant it relies on. The encoders are safe code and are tested on every
target.

See [`docs/security/threat-model.md`](../../docs/security/threat-model.md) for what this
boundary does and does not guard against.

## Testing

- Each native encoder has a few golden tests (the context layout, the constant loads, and the
  prologue and return words), which run on every host. Behaviour is checked by the differential
  suites below, which run each target's generated code where that target can run.
- `tests/differential.rs` generates straight-line functions, runs each through Micro and
  through the compiled code, and requires equal results.
- `tests/control_flow.rs` does the same for loops, conditional branches, `select`,
  `local.tee`, shifts past the operand width, and comparisons. A guard requires the results
  to vary, so agreement cannot pass vacuously.
- `tests/memory.rs` compares loads, stores, traps, and the full memory contents with Micro over
  random widths, signedness and offsets, with addresses near the page end.
- `tests/division.rs` compares results and traps for all four division operations over
  operands that include zero, `-1`, and the ends of the `i32` range. Each outcome must occur.
- Both test files run on x86-64 Windows and, under WSL, on x86-64 Linux, so both calling
  conventions are exercised. Under QEMU user mode the same tests run the AArch64 and RISC-V
  code generators against Micro.

## Targets

| Target | Calling convention | Code generator | Tested |
|---|---|---|---|
| x86-64 Windows | Win64 | `mir_x86.rs` | natively |
| x86-64 Unix | System V | `mir_x86.rs` | natively under WSL |
| AArch64 Unix | AAPCS64 | `mir_aarch64.rs` | under `qemu-aarch64` |
| RISC-V 64 Unix | LP64 | `mir_riscv64.rs` | under `qemu-riscv64` |

Every encoder is compiled on every host, so its golden tests run everywhere. Installing code
needs the target.
- On other targets the compiler refuses with `JitError::UnsupportedTarget`, after the encoder
  has accepted or refused the function.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-ir`
- `tpt-wasm-opt`
- `tpt-wasm-codegen`

## Minimum supported Rust version

Rust 1.88.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
