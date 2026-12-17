# tpt-wasm-decode

The WebAssembly binary format decoder and encoder for
[TPT-Wasm](https://github.com/tpt-solutions/tpt-wasm).

- `decode` turns bytes into a structural `Module` (from `tpt-wasm-format`).
- `encode` turns a `Module` back into bytes.
- `function_body_offsets` reports where each function body starts in the code section, for
  debugging and source maps.

Decoding is kept strictly separate from validation and execution. A module that decodes may
still fail validation. A module that fails to decode never reaches the validator.

> **Pre-1.0.** Most users should use the [`tpt-wasm`](https://docs.rs/tpt-wasm) facade, which
> re-exports `decode` and `encode`.

## Usage

```rust
use tpt_wasm_decode::{decode, encode};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let module = decode(&bytes)?;
    let round_trip = encode(&module)?;
    assert_eq!(round_trip, bytes);
    Ok(())
}
```

## Main items

| Item | Role |
|---|---|
| `decode(&[u8]) -> Result<Module, DecodeError>` | Decode a binary module |
| `encode(&Module) -> Result<Vec<u8>, EncodeError>` | Encode a module back to bytes |
| `function_body_offsets` | The byte offset of each function body in the code section |
| `DecodeError` | Why bytes are not a well-formed module, with the position of the failure |
| `EncodeError` | Why a module cannot be written in the binary format |
| `Module` | Re-exported from `tpt-wasm-format` |

## What it covers

- Every section of the MVP binary format, including custom sections, which are kept verbatim.
- The data-count section, which passive data segments need.
- All eight element-segment encodings.
- Data segments in each of their modes (`DataMode`).
- Constant expressions, including the extended forms that reference globals.
- Typed references and table instructions, as the feature set in `tpt-wasm-runtime` describes.
- Errors are returned as `DecodeError` and `EncodeError`. Decoding a hostile input does not panic.

`encode` does not yet write the exception-handling tag section. A module with tags is refused with
`EncodeError::UnsupportedFeature("tags")`, so a round trip is only guaranteed for modules without
tags.

## Testing

The crate has its own decoder and encoder tests, and it is checked against the upstream WebAssembly
binary-format test suite through the harness in `tpt-wasm-spec`. Malformed-module cases must fail to
decode. Invalid-module cases must decode and then fail validation.

```sh
cargo test -p tpt-wasm-decode
cargo test -p tpt-wasm-spec
```

## Dependencies

- `tpt-wasm-types`
- `tpt-wasm-format`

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
