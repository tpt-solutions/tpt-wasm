// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! One module calls a function that another module exports.
//!
//! The `math` instance is defined in the engine's linker, under the module name `math`. The
//! `caller` instance imports `math.double` and resolves it to that instance's export. The two
//! instances are separate: each has its own state, and the call crosses between them.
//!
//! Run with: `cargo run -p tpt-wasm --example two_instances`

use tpt_wasm::{Config, Engine, Value};

/// `(func (export "double") (param i32) (result i32) local.get 0 i32.const 2 i32.mul)`.
const MATH_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01,
    0x7f, // type: (i32) -> i32
    0x03, 0x02, 0x01, 0x00, // one function, of type 0
    0x07, 0x0a, 0x01, 0x06, 0x64, 0x6f, 0x75, 0x62, 0x6c, 0x65, 0x00, 0x00, // export "double"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x41, 0x02, 0x6c, 0x0b, // body
];

/// `(import "math" "double" (func (param i32) (result i32)))` and
/// `(func (export "run") (param i32) (result i32) local.get 0 call 0)`.
const CALLER_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01,
    0x7f, // type: (i32) -> i32
    0x02, 0x0f, 0x01, 0x04, 0x6d, 0x61, 0x74, 0x68, 0x06, 0x64, 0x6f, 0x75, 0x62, 0x6c, 0x65, 0x00,
    0x00, // math.double
    0x03, 0x02, 0x01, 0x00, // one function, of type 0
    0x07, 0x07, 0x01, 0x03, 0x72, 0x75, 0x6e, 0x00, 0x01, // export "run"
    0x0a, 0x08, 0x01, 0x06, 0x00, 0x20, 0x00, 0x10, 0x00, 0x0b, // body: call 0
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = Engine::new(Config::default())?;

    // Instantiate the exporter, and make its exports importable under the name `math`.
    let math = engine.instantiate_bytes(MATH_WASM)?;
    engine.linker_mut().define_instance("math", &math)?;

    // Instantiate the importer. Its import resolves to `math`'s `double`.
    let mut caller = engine.instantiate_bytes(CALLER_WASM)?;
    let out = caller.call("run", vec![Value::I32(21)])?;
    println!("run(21) = {out:?}");
    assert_eq!(out, vec![Value::I32(42)]);
    Ok(())
}
