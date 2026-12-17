# tpt-wasm-aot

Ahead-of-time compilation of the JIT subset into portable, target-specific artifacts, for
[TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

Compiling a function to native code takes time. This crate lets you do that once, write the result
to a file, and load it later on the same kind of machine. It has two artifact kinds:

- **`Artifact`** holds the machine code for one function, with its signature.
- **`ModuleArtifact`** holds a whole module: its functions, its call-depth limit, its globals and
  memory growth, and its indirect-call table.

> **Status: partial.** Artifacts hold the machine code the JIT generates for the functions in its
> subset, for the host that generated them. Nothing here lowers other code, and nothing connects an
> artifact to `Engine` yet.

## Use

```rust,ignore
// Generate once, from a verified IR function.
let artifact = tpt_wasm_aot::compile_artifact(function)?;
std::fs::write("add.tptaot", artifact.to_bytes())?;

// Later, on the same kind of machine.
let bytes = std::fs::read("add.tptaot")?;
let loaded = tpt_wasm_aot::Artifact::from_bytes(&bytes)?.load()?;
let result = loaded.call(&[2, 3])?;
```

A whole module is stored and loaded with `compile_module_artifact`, `ModuleArtifact::to_bytes`,
`ModuleArtifact::from_bytes`, and `ModuleArtifact::load`.

## Main items

| Item | Role |
|---|---|
| `compile_artifact`, `compile_module_artifact` | Generate the machine code for a function or a module |
| `Artifact`, `ModuleArtifact` | The stored forms. `to_bytes` writes them; `from_bytes` reads them; `load` installs them |
| `Artifact::target`, `arity`, `params`, `result`, `code` | Inspect a function artifact |
| `ModuleArtifact::target`, `functions`, `table`, `indirect`, `max_call_depth` | Inspect a module artifact |
| `AotError` | Why an artifact could not be made, read, or loaded |
| `seal` | Authenticates artifacts with HMAC-SHA256 under a key |

## Format

Every artifact starts with a magic string and a format version, and ends with an FNV-1a 64-bit
checksum over the bytes before it. All integers are little-endian. The complete layout is in the
crate's module documentation. Module artifacts have their own magic and version, which is separate
from the function artifact format.

## Targets

An artifact is target-specific. The target names are:

| Target | Host |
|---|---|
| `x86_64-windows` | x86-64 Windows |
| `x86_64-unix` | x86-64 Unix |
| `aarch64-unix` | AArch64 Unix |
| `riscv64-unix` | RISC-V 64 Unix |

On x86-64, a host with SSE4.1 adds a `+sse4.1` suffix, such as `x86_64-unix+sse4.1`. The suffix is
recorded because the rounding functions need that instruction set. `load` refuses an artifact
generated for another target, so an artifact from an SSE4.1 host does not load on an older one,
even when it uses no rounding instruction.

## What an artifact is, and is not

An artifact is executable code. `load` runs it, so loading is a trust decision: load only artifacts
from a store you trust.

- The **checksum** detects corruption in storage or transit. It is not a signature. A deliberate
  forgery can carry a matching checksum.
- **Sealing** authenticates an artifact. `seal::seal` tags the bytes under a key of at least
  `MIN_KEY_LEN` bytes, and `seal::open` returns the bytes only if the HMAC-SHA256 tag verifies. The
  tag is `TAG_LEN` bytes, and `SEAL_MAGIC` marks a sealed artifact.
- An **unsealed** artifact is safe only when it comes from a trusted store. Signing with a public
  key is not implemented.

The runtime's native cache uses the same sealing when `Config::native_cache_key` is set.

## Dependencies

- `tpt-wasm-jit`
- `tpt-wasm-ir`
- `tpt-wasm-opt`
- `tpt-wasm-codegen`
- `tpt-wasm-types`
- `hmac`, `sha2` (sealing)

## Testing

```sh
cargo test -p tpt-wasm-aot
```

The tests cover round trips of function and module artifacts, globals and memory growth, several
results per function, and sealing and its refusals.

## Safety

No `unsafe` code in this crate. Loading an artifact runs native code that the JIT generated, so the
safety boundary of that code is the one described in `tpt-wasm-jit`.

## Minimum supported Rust version

Rust 1.80.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
