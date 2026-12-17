# {{project-name}}

A host application that runs one guest module and grants it one capability. The guest cannot do
anything the host has not granted: its only import, `env.read`, is refused until the `sensor`
capability is granted.

```sh
cargo run
```

Expected output:

```text
without a grant: refused
with a grant: run() = [I32(42)]
```

## Adapting it

1. Replace `GUEST_WASM` with your own module, or load a file with
   `engine.instantiate_file("my_module.wasm")`.
2. Implement `Capability` for the host-side behavior your guest needs, and register it.
3. Define each import the guest uses with `CapabilityHostFunction`, and grant only the
   capabilities that module needs.

The TPT-Wasm dependencies are git dependencies for now. See `Cargo.toml` for how to pin a revision.
