# tpt-wasm-wasi

A capability-backed WASI Preview 1 adapter for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

WASI imports reach a module through the `wasi_snapshot_preview1` module name. This crate offers
two ways to satisfy them, and both are explicit: the embedder chooses what each import can do.

1. **A binding facade** (`WasiAdapter`). Each import is bound to a capability operation on a
   shared `Host`, with a function type the embedder supplies.
2. **An in-process Preview 1 implementation** (`Preview1`). It implements a large part of the
   Preview 1 ABI against an explicit `Preview1Config`: arguments, environment, standard streams,
   a virtual clock, a seeded random source, and in-memory directory trees.

Neither option grants ambient authority. There is no host filesystem, socket, process, or clock
access unless the embedder supplies it.

> **Pre-1.0.** Applications normally use this crate through the
> [`tpt-wasm`](https://docs.rs/tpt-wasm) facade.
>
> This is **not** a complete WASI ABI. Sockets, polling beyond clock subscriptions, the
> WASI Preview 2 interfaces, and host-directory access are out of scope. See
> [Limits](#limits).

## Choosing an option

| You want | Use |
|---|---|
| To bind an import to one of your own capabilities | `WasiAdapter` |
| To run a command-style program with arguments, environment, stdio, and files | `Preview1` |

The two can be combined, but a name that both provide will be replaced by whichever is installed
last, so install each name once.

## Binding facade

`WasiAdapter` wraps a shared `Arc<Mutex<Host>>`:

- `bind(import, capability, operation, function_type)` attaches an import to a capability
  operation, with an explicit `FunctionType`.
- `bind_function` binds a Preview 1 function label (see `Preview1Function`) in the same way.
- `define_guarded` defines the imports with a `CallGuard`, which decides each call before it runs.
- `define(&mut linker)` adds every binding to a `tpt_wasm_runtime::Linker`.
- `binding(import)` and `bindings()` report what has been bound.

`WasiBinding` describes one binding, and `WasiAdapterError` says why a binding was refused.
`Preview1Function` is a list of the Preview 1 import names. A label names an import, and it does
not grant anything.

## Preview 1 implementation

`Preview1::new(Preview1Config)` builds the implementation, and `Preview1::define(&mut linker)`
installs it. After a run, `Preview1::exit_code` returns the code the module passed to `proc_exit`,
and `Preview1::read_file` returns the contents of a granted file.

`Preview1Config` holds:

- `args` and `env` — the arguments and environment, laid out as the ABI specifies;
- `stdin`, `stdout`, `stderr` — optional streams for descriptors 0–2. When one is absent, its
  descriptor is `EBADF`;
- `clock_start_ns` — the virtual clock's first reading, so runs are reproducible;
- the preopened directories, built from `Directory` trees with `Directory::with_file` and
  `Directory::with_directory`, each wrapped in a `Preopen` that sets whether it is writable.

### Functions implemented

- **Arguments and environment:** `args_sizes_get`, `args_get`, `environ_sizes_get`, `environ_get`.
- **Clocks and randomness:** `clock_time_get` and `clock_res_get` on the virtual clock; `random_get`
  from the configured seed; `poll_oneoff` for clock subscriptions; `sched_yield`.
- **Standard streams and files:** `fd_read`, `fd_write`, `fd_pread`, `fd_pwrite`, `fd_close`,
  `fd_seek`, `fd_tell`, `fd_sync`, `fd_datasync`, `fd_advise`, `fd_allocate`, `fd_renumber`,
  `fd_fdstat_get`, `fd_fdstat_set_flags` (only the empty flag set), `fd_fdstat_set_rights`,
  `fd_filestat_get`, `fd_filestat_set_size`.
- **Opening and directories:** `path_open` (create and truncate as requested), `fd_readdir`
  (`.`, `..`, then the children in name order), `fd_prestat_get`, `fd_prestat_dir_name`.
- **Changing the tree:** `path_create_directory`, `path_remove_directory`, `path_unlink_file`,
  `path_rename` (within one grant), `path_filestat_get`.
- **Unsupported, answered with `ENOTSUP`:** `path_link`, `path_symlink`, `path_readlink`,
  `path_filestat_set_times`, `fd_filestat_set_times` (the tree has no links and keeps no times),
  and `proc_raise`.
- **Exit:** `proc_exit` records the code and ends the run.

### Access rules

- **Grants.** A preopened directory is read-only or writable, as the embedder chooses.
- **Containment.** A path that is absolute, or that climbs above its descriptor's directory, is
  `ENOTCAPABLE`.
- **Size.** A file cannot grow past `MAX_FILE_BYTES` (64 MiB).
- **Pointers.** Every pointer is checked against the module's memory. A bad pointer is an errno
  (`EFAULT`), not a trap.
- **Storage.** Files live in the in-memory `Directory` trees the embedder builds. Nothing reaches
  the host filesystem.

## Example

```rust
use tpt_wasm_wasi::PREVIEW1_MODULE;

assert_eq!(PREVIEW1_MODULE, "wasi_snapshot_preview1");
```

## Design rules

- **Explicit, not ambient.** An import does nothing until the embedder binds it, and an unbound
  import is an error, not a silent no-op.
- **The embedder owns the signature.** The adapter does not infer types from WASI definitions.
- **Authority comes from the host.** Capability-backed calls go through `Host::invoke`, so a
  binding cannot reach beyond what the host has granted.

## Limits

- Sockets, `sock_*` functions, and the Preview 2 interfaces are not provided.
- Host-directory grants are not provided. To grant a host tree, copy it into a `Directory`.
- Links, symbolic links, and file times are not supported.
- The `poll_oneoff` implementation handles clock subscriptions only.

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-capability`
- `tpt-wasm-runtime`
- `tpt-wasm-host`

## Testing

```sh
cargo test -p tpt-wasm-wasi
```

The Preview 1 tests cover the functions above against the in-memory tree, including the
containment, grant, and size rules.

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
