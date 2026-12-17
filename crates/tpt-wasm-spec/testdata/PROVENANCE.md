# Vendored spec test data

These files are copied unmodified from the WebAssembly specification repository:

    https://github.com/WebAssembly/spec/tree/main/test/core

| File | Purpose |
| --- | --- |
| `binary.wast` | The binary format: valid encodings, and `assert_malformed` cases for encodings the spec requires a decoder to reject. |
| `binary-leb128.wast` | LEB128 encodings, in particular the non-minimal ones. |
| `i32.wast` | Core suite: the full `i32` instruction set, execution semantics. |
| `i64.wast` | Core suite: the full `i64` instruction set, execution semantics. |
| `f32.wast` | Core suite: the full `f32` instruction set, including NaN bit-pattern rules. |
| `f64.wast` | Core suite: the full `f64` instruction set, including NaN bit-pattern rules. |
| `const.wast` | Core suite: constant encodings across all four numeric types. |
| `local_get.wast`, `local_set.wast`, `local_tee.wast` | Core suite: local variable access. |
| `nop.wast`, `unreachable.wast`, `return.wast` | Core suite: `nop`, `unreachable`, and early `return`. |
| `forward.wast`, `call.wast` | Core suite: forward references and direct calls. |
| `br_if.wast`, `labels.wast`, `switch.wast` | Core suite: conditional branch and label/branch-table semantics. |
| `stack.wast` | Core suite: operand stack behavior across calls. |
| `int_exprs.wast`, `int_literals.wast` | Core suite: integer edge-case expressions and literal encodings. |
| `float_exprs.wast`, `float_literals.wast`, `float_misc.wast` | Core suite: floating-point edge-case expressions, literal encodings, and miscellaneous float behavior. |
| `traps.wast` | Core suite: trap conditions not covered by the per-type instruction files. |
| `comments.wast` | Core suite: comment syntax in the text format. |
| `address.wast` | Core suite: effective-address computation, the static offset, and the `i32` wrap at the 32-bit boundary. |
| `align.wast` | Core suite: the `memarg` alignment hint, which is advisory and must not change a result or reject an encoding. |
| `endianness.wast` | Core suite: the little-endian byte order of every load and store width. |
| `load.wast`, `store.wast` | Core suite: the full MVP load and store instruction set, including zero- and sign-extension. |
| `memory.wast` | Core suite: `memory.size`, `memory.grow`, and the active data segment forms, including the inline `(memory (data ...))` abbreviation. |
| `elem.wast` | Element segments: active, passive and declarative forms, `table.init`, `elem.drop`, and reference-typed tables. Vendored at the pinned revision and not registered as a suite: reference types, not yet implemented. |
| `table.wast` | Tables with typed and `externref` elements, multiple tables, and `table.get` and `table.set`. Vendored and not registered. |
| `ref_func.wast` | `ref.func`, `ref.is_null` and reference-typed globals. Vendored and not registered. |
| `table_grow.wast` | `table.grow`, with `externref` elements and named modules. Vendored and not registered. |
| `table_size.wast` | `table.size`. Vendored and not registered. |
| `data.wast` | Passive and active data segments, `memory.init`, data-segment bounds, and constant offsets. Vendored at the pinned revision and not yet registered as a suite: 54 directives fail on the interpreter, measured in the tracker. |
| `token.wast` | Text-format tokenization: `assert_malformed` on text modules, and modules that must decode. Vendored at the pinned revision and not yet registered as a suite. |
| `memory_size.wast` | Core suite: `memory.size` against declared minimum and maximum. |
| `memory_trap.wast` | Core suite: out-of-bounds loads and stores at and around the memory limit. |
| `memory_redundancy.wast` | Core suite: that a store is visible to the next load rather than to a stale copy. |
| `memory_grow.wast` | Core suite: `memory.grow` against the page limits, and a memory grown across three instances and re-imported twice, which is what exercises cross-instance memory sharing. |
| `f32_cmp.wast`, `f64_cmp.wast` | Core suite: every `f32`/`f64` relation operator over its full edge-case set. |
| `f32_bitwise.wast`, `f64_bitwise.wast` | Core suite: every `f32`/`f64` bit-level operator, including the `abs`/`neg`/`copysign` NaN rules. |
| `float_memory.wast` | Core suite: float loads and stores, and the NaN canonicalization the specification requires on store. |
| `type.wast` | Core suite: a module reaching a type index it does not define, and so cannot decode. |
| `custom.wast` | Core suite: custom-section placement and contents, and that a module carrying one decodes and runs unchanged. |
| `inline-module.wast` | Core suite: the bare `(module ...)` abbreviation, with no `$id` and nothing else in the file. |
| `unreached-invalid.wast` | Core suite: the validator's rules for instructions that are unreachable but still have to validate. The file contains no module and no invocation at all. |
| `start.wast` | Core suite: the start function, run at instantiation, including an *imported* start function and `(assert_trap (module ... (start ...)))`. |
| `func_ptrs.wast` | Core suite: `ref.func` and `call_indirect` over function references, with `spectest` host imports. |

All Core suite files above were vendored from revision
`608711107b7f1edb13efd57b7d79b49477462d36` of the spec repository, fetched as raw
bytes over HTTPS and checked against that revision rather than retyped, because
these files are the thing under test and a transcription error in them would
show up as a spurious failure. `binary.wast` and `binary-leb128.wast` predate
this note; their revision was not recorded when they were added.

They are vendored rather than fetched so that a test run needs no network and
always exercises exactly these bytes. Re-vendoring means copying the files again
and re-checking the assertion counts in `tests/binary_format.rs` and the
directive counts in `tests/core_spec.rs`, which are asserted so that a silent
change in coverage fails the build.

The `register` directive wires a module's exports into the engine's `Linker` via
`Linker::define_instance`, which is what makes a later module's cross-instance
import resolve and share the same store memory, table, and globals. That wiring
works on both backends. It needed a real design change on the compiled one: a
compiled module cannot own a memory privately and still let another instance
import it, so `BaselineModule` holds a `SharedMemory` handle and the runtime
keeps a registry of those handles keyed by store address. A module that defines
a memory publishes its handle; a module that imports one looks it up and
installs the same handle, so a store through either is visible to both. Tables
and globals are not yet shared this way, and the IR still refuses to import
them.

`spectest` is not a vendored file: it is the host module the reference
interpreter's own test runner provides, and the Core suite's
`(import "spectest" "print_i32")` directives resolve against the no-op
functions `tests/core_spec.rs` installs. Its globals, table, and memory are
*not* installed, because every remaining file that needs them also needs a
post-MVP proposal — installing them would buy no coverage while letting a
fabricated global stand in for a real one.

Every file in the Core suite whose *only* requirement is MVP is vendored here.
Each file that is not has its blocker listed in `tests/core_spec.rs`, measured by
running it rather than remembered.

## License and provenance

The WebAssembly specification and its test suite are licensed under the
Apache License 2.0, Copyright The WebAssembly Authors. That is compatible with
this project's `MIT OR Apache-2.0`; the files keep their original content and are
not relicensed.

## How each suite is run

`binary_format.rs` reads only the `(module binary ...)` form: modules written in
the text format are reported as skipped rather than being run, because this
harness has no text assembler and reading one would be a second implementation
of the format whose bugs could mask a decoder bug.

`core_spec.rs` runs the Core suite's execution semantics (`module`, `invoke`,
`assert_return`, `assert_trap`, `assert_exhaustion`, `register`), which are
written almost entirely in the text format. Turning that text into bytes is
delegated to the `wast` crate (from `bytecodealliance/wasm-tools`, used as a
regular dependency of `tpt-wasm-spec`) for the text encoding step only; decode,
validate, instantiate, and call remain tpt-wasm's own code, so the thing
actually under test stays independent of the text encoder. `assert_invalid` and
`assert_malformed` directives in these files are reported as skipped, the same
reasoning as `binary_format.rs`: they are written in the text format, and this
harness does not re-derive a decode/validate outcome for text-format modules the
way it does for `(module binary ...)`.

The suite runs twice, once per execution backend, and both runs are held to the
same asserted directive counts:

- `core_spec_suite` decodes, validates, instantiates, and executes through
  `EngineMode::Micro` — the interpreter.
- `core_spec_suite_on_baseline` runs the identical directives through
  `EngineMode::Baseline`, so every module is lowered to the TPT IR, verified,
  code-generated into the portable baseline, and executed by it, and is held to
  upstream's own expected values, NaN patterns, and traps rather than to
  fixtures written beside the code under test.

The two share everything between the decoded bytes and the compared result, so
a directive that passes on one backend and fails on the other is a difference in
execution rather than in the harness. Running the suite on the baseline is what
surfaced the lowering defects recorded in `todo.md`; several of them — a loop's
result being dropped, an `else` arm being lowered into a terminated block, dead
code desynchronizing the body reader — were invisible to the hand-written
fixtures and to the seeded differential generator.

## Multi-memory suite

The 41 files in `multi-memory/` are copied unmodified from `test/core/multi-memory` in the spec repository at revision `608711107b7f1edb13efd57b7d79b49477462d36`, the same revision as the Core files above. They were fetched as raw bytes over HTTPS and checked against that revision. `tests/multi_memory.rs` runs them and pins the directive count of every file. The interpreter runs every directive. The baseline, optimizing engine and native tier run the same directives and must match the interpreter on each one.

## Multi-value

The six files in `multi-value/` (`block.wast`, `br.wast`, `fac.wast`, `func.wast`, `if.wast`, `loop.wast`) are copied unmodified from `test/core` in the spec repository at revision `608711107b7f1edb13efd57b7d79b49477462d36`, fetched as raw bytes over HTTPS. `tests/multi_value.rs` runs them on the interpreter and the baseline, and pins every directive kind. The optimizing tier refuses `block`, `if` and `loop` at instantiation, because its contract check does not account for block parameters yet. The test allows only that refusal there, never a wrong value. The `assert_invalid` directives are skipped, as in every suite.

## Tail calls (not yet a suite)

`tail-call/return_call.wast` and `tail-call/return_call_indirect.wast` are copied unmodified from `test/core` in the spec repository at revision `608711107b7f1edb13efd57b7d79b49477462d36`, fetched as raw bytes over HTTPS. They are vendored but not registered. Both need typed function references: their signatures use `(ref null $t)`, which the decoder does not read yet. `tests/tail_call.rs` covers the same instructions with plain function types, and the tail-call modules inside `try_table.wast` (vendored with the exception files) already run on the interpreter.

## Exception handling (not yet a suite)

The four files in `exceptions/` are copied unmodified from `test/core/exceptions` in the spec repository at revision `608711107b7f1edb13efd57b7d79b49477462d36`, the same revision as the Core files above. They were fetched as raw bytes over HTTPS and checked against that revision. `throw.wast` and `throw_ref.wast` are registered on the interpreter in `tests/exception_files.rs`. `tag.wast` and `try_table.wast` are vendored but not registered. Measured by directive count (`assert_*`, `module`, `invoke`, `register`): `try_table.wast` 129, `throw_ref.wast` 29, `throw.wast` 25, `tag.wast` 14. The interpreter now implements `exnref`, `throw`, `throw_ref`, `try_table` and the tag section (see `todo.md`), and the two that remain are blocked by proposals outside that slice: typed function references and `rec` groups (`tag.wast`), and typed function references (`try_table.wast`).
