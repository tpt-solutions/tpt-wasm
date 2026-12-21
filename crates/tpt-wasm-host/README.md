# tpt-wasm-host

The capability-oriented host for [TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The core principle is **no ambient authority**. A WebAssembly program can touch host resources
only through capabilities the embedder has explicitly granted. By default the host exposes no
filesystem, no sockets, no clock, no random source, and no POSIX interface.

> **Pre-1.0.** Most users should use the [`tpt-wasm`](https://docs.rs/tpt-wasm) facade, which
> re-exports the host types.

## What it provides

| Item | Role |
|---|---|
| `Host` | The registry of capabilities, their grants, the resource table, the filesystem, the clock, the random source, the scheduler, and the effect log |
| `CapabilityHostFunction` | A host function backed by a capability operation |
| `ExecutionMode` | `HostDependent` (default), `Deterministic`, or `RecordReplay` |
| `VirtualClock` | Time that advances only when the embedder advances it |
| `DeterministicRng` | A seeded generator; the same seed gives the same stream |
| `DeterministicScheduler` | A priority queue of tasks |
| `NetworkPolicy` | `Prohibited` (default), `Recorded`, or `HostDependent` |
| `ControlledFilesystem` | An in-memory filesystem reachable only through a grant |
| `EffectRecord` | One entry in the effect log |
| `HostError` | Why an operation was refused |
| `WasiAdapter`, `WasiBinding`, `WasiAdapterError` | Binding WASI imports to capability operations (see `tpt-wasm-wasi`) |
| `tpt_system_adapter` | An adapter module with an `is_available` check |

## Execution modes

- **`HostDependent`** (default). Host time, host randomness, and network access are available.
  `set_network_policy(NetworkPolicy::HostDependent)` is allowed only in this mode.
- **`Deterministic`**. Time is the `VirtualClock`, randomness is the seeded `DeterministicRng`,
  and the `DeterministicScheduler` is available. Anything that needs the host clock or the host
  network is refused with `HostError::DeterministicServiceUnavailable`.
- **`RecordReplay`**. Each invocation returns the result recorded in a log supplied with
  `install_replay`, in order, and never calls the capability implementation. A request that does
  not match the next recorded entry is refused with `HostError::ReplayMismatch`. A request after the
  end of the log is `HostError::ReplayExhausted`. `Host::replay_remaining` reports how many recorded entries a replay did not use.

## Example

```rust
use tpt_wasm_host::{ExecutionMode, Host};

let mut host = Host::new_with_seed(ExecutionMode::Deterministic, 42);
assert_eq!(host.mode(), ExecutionMode::Deterministic);

// The clock advances only on request, and randomness is reproducible.
assert_eq!(host.virtual_time(), 0);
host.advance_virtual_time(10).unwrap();
assert_eq!(host.virtual_time(), 10);

// Network access is prohibited by default.
assert!(host.check_network().is_err());
```

## Calling a capability

Every operation goes through `Host::invoke(id, operation, args)`, which:

1. checks that the capability is registered and that the grant covers the operation
   (`Host::grant`, `Host::revoke`);
2. in `RecordReplay` mode, takes the result from the replay log;
3. otherwise runs the registered implementation and appends an `EffectRecord` to the effect log
   (`Host::effects`), which is the audit trail of the run.

A capability that has not been granted cannot be reached, and a refused call does not run the
implementation.

## Design rules

- **Authorization comes first.** Nothing runs before its grant is checked.
- **Errors are values.** `HostError` is returned for bad input from a module. The host does not
  panic on it.
- **Effects are recorded.** The effect log is what `RecordReplay` replays and what an audit reads.
- **Resources are handles.** Resources held by the host are reached through `Host::resources` and
  `Host::resources_mut`, and a module only ever sees an opaque handle from `tpt-wasm-resource`.

## Relationship to other crates

- `tpt-wasm-capability` defines the capability types and the grant model.
- `tpt-wasm-resource` provides the opaque handle table the host uses for resources.
- `tpt-wasm-runtime` is where a `Host` is linked into an instance, through `CapabilityHostFunction`.
- `tpt-wasm-wasi` binds WASI Preview 1 imports to capability operations of a shared host.

## Safety

No `unsafe` code. The crate is marked `#![forbid(unsafe_code)]`.

## Testing

```sh
cargo test -p tpt-wasm-host
```

## Minimum supported Rust version

Rust 1.88.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
