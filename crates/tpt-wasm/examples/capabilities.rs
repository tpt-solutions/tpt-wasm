// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Grant a capability to a guest module, and show that a guest without the grant is refused.
//!
//! A module has no authority of its own. It can reach the outside world only through imports the
//! embedder defines, and each of those imports is backed by a capability the embedder has granted.
//! Here the guest imports `env.call`, the host backs that import with a `sensor` capability, and
//! the call is refused until the host grants the capability.
//!
//! Run with: `cargo run -p tpt-wasm --example capabilities`

use std::sync::{Arc, Mutex};

use tpt_wasm::{
    Capability, CapabilityDescriptor, CapabilityGrant, CapabilityHostFunction, CapabilityId,
    Config, Engine, ExecutionMode, Host, Operation, Permissions, RuntimeError, Value,
};
use tpt_wasm_capability::HostError as CapabilityHostError;
use tpt_wasm_types::{FunctionType, ResultType, ValueType};

/// `(import "env" "call" (func (result i32)))` and `(func (export "run") (result i32) call 0)`.
/// Hand-encoded; the section sizes are the byte counts of their contents.
const GUEST_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f, // type: () -> i32
    0x02, 0x0c, 0x01, 0x03, 0x65, 0x6e, 0x76, 0x04, 0x63, 0x61, 0x6c, 0x6c, 0x00,
    0x00, // env.call
    0x03, 0x02, 0x01, 0x00, // one function, of type 0
    0x07, 0x07, 0x01, 0x03, 0x72, 0x75, 0x6e, 0x00, 0x01, // export "run"
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b, // body: call 0
];

/// The host side of the sensor: a capability that returns one reading.
struct Sensor {
    id: CapabilityId,
    reading: i32,
}

impl Capability for Sensor {
    fn id(&self) -> &CapabilityId {
        &self.id
    }

    fn invoke(
        &mut self,
        _operation: &Operation,
        _args: &[Value],
    ) -> Result<Vec<Value>, CapabilityHostError> {
        Ok(vec![Value::I32(self.reading)])
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sensor = CapabilityId::new("sensor");
    let read = Operation::execute("read");

    // The host registers the implementation. Registering is not granting.
    let host = Arc::new(Mutex::new(Host::new(ExecutionMode::Deterministic)));
    host.lock()
        .expect("host lock")
        .register(
            Box::new(Sensor {
                id: sensor.clone(),
                reading: 42,
            }),
            CapabilityDescriptor {
                id: sensor.clone(),
                operations: vec![read.clone()],
            },
        )
        .expect("register the sensor");

    // The engine's `env.call` import is backed by the sensor's `read` operation.
    let mut engine = Engine::new(Config::default())?;
    engine.linker_mut().define_function(
        "env",
        "call",
        CapabilityHostFunction::new(
            Arc::clone(&host),
            sensor.clone(),
            read,
            FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![ValueType::I32]),
            },
        ),
    );

    // Without a grant, the guest's call is refused and nothing reaches the sensor.
    let mut ungranted = engine.instantiate_bytes(GUEST_WASM)?;
    match ungranted.call("run", Vec::new()) {
        Err(RuntimeError::HostFunction { .. }) => {
            println!("without a grant: refused, as it should be");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    // The host grants the capability, and the same guest now gets the reading.
    host.lock()
        .expect("host lock")
        .grant(CapabilityGrant {
            capability: sensor,
            permissions: Permissions {
                read: false,
                write: false,
                execute: true,
            },
        })
        .expect("grant the sensor");

    let mut granted = engine.instantiate_bytes(GUEST_WASM)?;
    let out = granted.call("run", Vec::new())?;
    println!("with a grant: run() = {out:?}");
    assert_eq!(out, vec![Value::I32(42)]);
    Ok(())
}
