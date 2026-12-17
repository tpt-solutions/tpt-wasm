# tpt-wasm-capability

Capability types, the `Capability` trait, and the grant model for
[TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

The host has no ambient authority. Every interaction between a WebAssembly instance and the host
goes through an explicit capability grant. This crate defines the vocabulary for those grants:
what a capability is, which operations it supports, which permission each operation needs, and
which grants an instance holds.

The rule the model enforces is

```
Authority(instance) ⊆ GrantedCapabilities(instance)
```

so an operation runs only if a grant covers it.

> **Pre-1.0.** Applications normally use these types through the
> [`tpt-wasm`](https://docs.rs/tpt-wasm) facade, and through `tpt-wasm-host`, which owns the
> capability set for a running host.

## Main types

| Type | Role |
|---|---|
| `CapabilityId` | The identifier of a capability. `CapabilityId::new` and `as_str` |
| `Operation` | A named operation on a capability, with the `Permission` it needs. Constructed with `Operation::read`, `Operation::write`, `Operation::execute`, or `Operation::new` with `with_permission` |
| `Permission` | `Read`, `Write`, or `Execute` |
| `Permissions` | The set of permissions a grant allows |
| `CapabilityDescriptor` | What a capability is, and which operations it supports (`supports`) |
| `CapabilityGrant` | A grant of one capability, with the permissions it carries |
| `CapabilitySet` | The registered capabilities and the grants held, with `register`, `grant`, `revoke`, `has`, `descriptor`, and `authorize` |
| `Capability` (trait) | The implementation a host provides for a capability (`Send + Sync`) |
| `Effect` | The observable effect of an operation, recorded for audit and replay. `Effect::for_operation` builds one |
| `CapabilityError` | Why a registration, grant, or authorization was refused |
| `HostError` | The host-level error that wraps a capability refusal |

## Example

```rust
use tpt_wasm_capability::{Operation, Permission};

let read = Operation::read("file.read");
assert_eq!(read.permission(), Permission::Read);
```

## How a grant is checked

`CapabilitySet` enforces the order of operations:

1. `register` adds a `CapabilityDescriptor`. Registering the same id twice is refused with
   `CapabilityError::DuplicateCapability`.
2. `grant` attaches a `CapabilityGrant`. A grant for an id that was never registered is refused
   with `CapabilityError::UnknownCapability`.
3. `authorize` checks an operation against the descriptor and the grant before it runs. An
   operation the descriptor does not define is refused with `UnknownOperation`, and one the grant
   does not permit with `PermissionDenied`.
4. `revoke` removes the grant, so later calls are refused.

The check runs before the implementation on every call, not once at registration, so a revoked
grant stops working at the next call.

## Design rules

- **Permission is part of the operation.** An operation names the permission it needs, so a
  grant of `Read` does not allow a `Write`.
- **Grants are explicit.** There is no default grant and no wildcard.
- **Effects are data.** An `Effect` records what happened, so a run can be audited or replayed.

## Relationship to other crates

- `tpt-wasm-host` owns a `CapabilitySet` for a running host and calls `authorize` in `Host::invoke`.
- `tpt-wasm-wasi` binds WASI imports to capability operations.
- `tpt-wasm-component` checks each component import as a capability, before and during each call.
- `tpt-wasm-types` supplies the `Value` type that operations take and return.

## Safety

No `unsafe` code. The crate is marked `#![forbid(unsafe_code)]`.

## Testing

```sh
cargo test -p tpt-wasm-capability
```

## Minimum supported Rust version

Rust 1.88.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
Copyright (c) 2026 TPT Solutions. See the
[repository](https://github.com/tpt-solutions/tpt-wasm) for the license texts.
