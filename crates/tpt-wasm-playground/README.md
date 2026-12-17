# tpt-wasm-playground

A browser page that runs a WebAssembly module on tpt-wasm's interpreters, and checks that they
agree. It is the project's central invariant, made visible: the Micro, Baseline and Optimizing
modes must return the same result for the same call.

The playground is not published. It is built from this repository.

## Build

```sh
rustup target add wasm32-unknown-unknown
cargo build -p tpt-wasm-playground --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/tpt_wasm_playground.wasm crates/tpt-wasm-playground/www/
```

## Run

Serve the `www/` directory over HTTP, because the page loads the `.wasm` file with `fetch`.
`WebAssembly.instantiateStreaming` needs the server to send `application/wasm`. Any static server
does this, for example:

```sh
cd crates/tpt-wasm-playground/www
python -m http.server 8000
```

Then open `http://localhost:8000`. Choose a `.wasm` file, or use the sample, enter an export and
typed arguments, and run it on one mode, or on every mode to compare them.

## Check the build

The check runs the wasm build through the same JavaScript wrapper the page uses:

```sh
node crates/tpt-wasm-playground/www/check.mjs target/wasm32-unknown-unknown/release/tpt_wasm_playground.wasm
```

## What it does not do

- It does not offer the JIT, which generates native code that a browser does not run.
- It provides no host functions, so a module that imports one is refused. This matches the command
  line's `run`.
- It does not record or replay. Those are for embedding applications.

## Boundary

The playground's C ABI is the only `unsafe` code in this crate. It turns pointers from the page into
slices, and it frees buffers the page has finished with. Each `unsafe` function documents what the
page must guarantee. The engine crates it calls are not changed by it; `scripts/unsafe-count.sh`
still governs them.

## License

MIT OR Apache-2.0.
