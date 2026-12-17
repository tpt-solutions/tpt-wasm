// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! The smallest useful program: load a module, call one export.
//!
//! Run with: `cargo run -p tpt-wasm --example add`

use tpt_wasm::{Config, Engine, Value};

/// The module below is hand-encoded. It is equivalent to this WAT:
///
/// ```wat
/// (module
///   (func (export "add") (param i32 i32) (result i32)
///     local.get 0
///     local.get 1
///     i32.add))
/// ```
const ADD_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // type section
    0x03, 0x02, 0x01, 0x00, // function section
    0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00, // export "add"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b, // code
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(Config::default())?;
    let mut instance = engine.instantiate_bytes(ADD_WASM)?;

    let out = instance.call("add", vec![Value::I32(2), Value::I32(3)])?;
    println!("add(2, 3) = {:?}", out);
    assert_eq!(out, vec![Value::I32(5)]);
    Ok(())
}
