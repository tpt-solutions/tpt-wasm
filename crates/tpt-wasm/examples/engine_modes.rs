// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Run one module on every engine mode and check that the results agree.
//!
//! Every mode must give the same observable results; the Micro interpreter is the
//! reference. This example is the smallest version of that check. It is also a
//! template for putting the same check in your own tests.
//!
//! Run with: `cargo run -p tpt-wasm --example engine_modes`

use tpt_wasm::{Config, Engine, EngineMode, Value};

/// Sums 1..=n with a loop: `(func (export "sum") (param i32) (result i32) ...)`.
/// Hand-encoded; the body is a block, a loop, a conditional branch back to the top,
/// and a return of the accumulator.
const SUM_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01,
    0x7f, // type: (i32) -> i32
    0x03, 0x02, 0x01, 0x00, // one function of type 0
    0x07, 0x07, 0x01, 0x03, 0x73, 0x75, 0x6d, 0x00, 0x00, // export "sum"
    0x0a, 0x1b, 0x01, 0x19, 0x01, 0x02, 0x7f, // code: one body (25 bytes), two i32 locals
    0x03, 0x40, // loop
    0x20, 0x01, 0x20, 0x00, 0x6a, 0x21, 0x01, // acc += n  (acc = local 1)
    0x20, 0x00, 0x41, 0x01, 0x6b, 0x22, 0x00, // n -= 1, keep it on the stack
    0x0d, 0x00, // br_if 0: loop while n != 0
    0x0b, // end loop
    0x20, 0x01, // push acc
    0x0b, // end function
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let modes = [
        EngineMode::Micro,
        EngineMode::Baseline,
        EngineMode::Optimizing,
        EngineMode::Jit,
    ];

    let mut reference: Option<Vec<Value>> = None;
    for mode in modes {
        let config = Config {
            engine_mode: mode,
            ..Config::default()
        };
        let engine = Engine::new(config)?;
        let mut instance = engine.instantiate_bytes(SUM_WASM)?;
        let out = instance.call("sum", vec![Value::I32(100)])?;
        println!("{mode:?}: sum(100) = {out:?}");

        match &reference {
            None => reference = Some(out),
            Some(expected) => assert_eq!(&out, expected, "{mode:?} disagrees with Micro"),
        }
    }
    println!("all {} modes agree", modes.len());
    Ok(())
}
