# tpt-wasm-cli

The command-line interface for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm). It builds a
binary named `tpt-wasm`, a thin layer over the [`tpt-wasm`](../tpt-wasm) embedding API.

## Commands

| Command | Purpose |
|---|---|
| `tpt-wasm validate <module.wasm>` | Decode and validate a module. Reports the first error. |
| `tpt-wasm inspect [--capabilities] <module.wasm>` | Print a module's counts, imports and exports. Decodes only. With `--capabilities`, print the grants the module needs, as TOML: one `[[import]]` per import. |
| `tpt-wasm run [--mode <mode>] <module.wasm> <export> [args...]` | Instantiate a module and call an export. Prints the results, one per line. |
| `tpt-wasm diff <module.wasm> <export> [args...]` | Run the call on every engine mode and report any that disagree with Micro. |
| `tpt-wasm replay <trace> <module.wasm> [--policy <file>]` | Re-run a recorded call, feeding the recorded host effects back instead of calling any capability. Checks the result and that every recorded effect was used. With `--policy`, a TOML file of granted capabilities is checked first: every recorded effect must be granted with the permission its operation needs, or the replay is refused before anything runs. |
| `tpt-wasm --version` | Print the version. |

Engine modes are `micro` (the default and reference), `baseline`, `optimizing` and `jit`.

Arguments are typed with a prefix: `i32:5`, `i64:-3`, `f32:1.5`, `f64:2.0`. A bare `5` is refused,
so the type is never guessed.

## Examples

```console
$ tpt-wasm validate add.wasm
add.wasm: valid

$ tpt-wasm inspect add.wasm
add.wasm
  types 1  functions 1  tables 0  memories 0  globals 0  start none
imports (0)
exports (1)
  add  func 0

$ tpt-wasm run add.wasm add i32:2 i32:3
i32:5

$ tpt-wasm run --mode jit sum.wasm sum i32:100
i32:5050

$ tpt-wasm diff sum.wasm sum i32:100
Micro: i32:5050
Baseline: i32:5050
Optimizing: i32:5050
Jit: i32:5050
all 4 modes agree
```

`diff` exits with status 1 and names the disagreeing modes if any of them returns a different
result, including a different error. That is the check the project's central invariant asks for:
every mode must agree with the Micro interpreter.

`inspect --capabilities` lists what a module needs from its host. A module reaches the outside
world only through its imports, so each import is a grant the host must back:

```
$ tpt-wasm inspect --capabilities guest.wasm
# Grants needed by guest.wasm. Each import must be backed by a granted capability.
# A module with no imports needs no grants.

[[import]]
module = "env"
name = "call"
kind = "func"
signature = "() -> (i32)"
```

`replay` takes a trace in the text format described in `tpt_wasm::trace`. A trace is written
from a host's recorded effects (`Host::effects`), together with the export, its arguments and
its result. The replay uses the module's imports, takes each call's result from the trace in
order, and refuses a call the trace does not record. It exits with status 1 if the result
differs, if the trace records a module with a different SHA-256, or if effects are left over.
The module is needed as well as the trace, because a trace does not embed code.

```
$ tpt-wasm replay run.trace guest.wasm
replayed run: [i32:42]; 1 effects matched the trace
```

## Exit status

| Status | Meaning |
|---|---|
| 0 | Success. For `diff`, every mode agreed. |
| 1 | The module could not be read, decoded or validated, the export failed, or `diff` found a disagreement. |
| 2 | The command line is wrong. The usage text is printed to standard error. |

## Limits

- `run` and `diff` take numeric arguments only. Reference-typed and `v128` arguments are not yet
  accepted.
- `run` uses the default configuration. It gives no capabilities to the module, so a module that
  imports host functions is refused at instantiation.
- `replay` runs on the Micro interpreter only, and it does not record: a trace is produced by an
  embedding application, not by this command.
- Text-format `.wat` input is compiled with the `wat` crate. The library takes binary modules only.

## Building

```sh
cargo build -p tpt-wasm-cli --release
```

The binary is at `target/release/tpt-wasm`.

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
