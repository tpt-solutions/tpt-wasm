---
name: Bug report
about: Something behaves differently from the WebAssembly specification or from the documentation
labels: bug
---

## What happened

<!-- What you saw. -->

## What you expected

<!-- What the specification or the documentation says should happen. -->

## Reproduction

<!-- The smallest module and host code that shows the problem. A `.wat` or hex dump of the module, and
the `tpt-wasm` command or Rust snippet you ran. -->

```sh
tpt-wasm run --mode micro module.wasm <export> <args>
```

## Engine modes

<!-- If the result differs between modes, say which modes gave which results. `tpt-wasm diff` prints this. -->

- Mode:
- Result in each mode:

## Environment

- tpt-wasm version or commit:
- Rust version (`rustc --version`):
- OS and architecture:
