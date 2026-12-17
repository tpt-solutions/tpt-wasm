//! A host application: one guest module, one granted capability.
//!
//! The guest has no authority of its own. It reaches the outside world only through the
//! `env.read` import, which this host backs with the `sensor` capability. The guest's call is
//! refused until the host grants the capability.

use std::sync::{Arc, Mutex};

use tpt_wasm::{
    Capability, CapabilityDescriptor, CapabilityGrant, CapabilityHostFunction, CapabilityId,
    Config, Engine, ExecutionMode, Host, Operation, Permissions, RuntimeError, Value,
};
use tpt_wasm_capability::HostError;
use tpt_wasm_types::{FunctionType, ResultType, ValueType};

/// The guest: `(import "env" "read" (func (result i32)))` and
/// `(func (export "run") (result i32) call 0)`, hand-encoded.
/// Replace it with your own module, read with `Engine::instantiate_file`.
const GUEST_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f, // type: () -> i32
    0x02, 0x0c, 0x01, 0x03, 0x65, 0x6e, 0x76, 0x04, 0x72, 0x65, 0x61, 0x64, 0x00,
    0x00, // env.read
    0x03, 0x02, 0x01, 0x00, // one function, of type 0
    0x07, 0x07, 0x01, 0x03, 0x72, 0x75, 0x6e, 0x00, 0x01, // export "run"
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b, // body: call 0
];

/// The host-side implementation of the capability.
struct Sensor {
    id: CapabilityId,
    reading: i32,
}

impl Capability for Sensor {
    fn id(&self) -> &CapabilityId {
        &self.id
    }

    fn invoke(&mut self, _operation: &Operation, _args: &[Value]) -> Result<Vec<Value>, HostError> {
        Ok(vec![Value::I32(self.reading)])
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sensor = CapabilityId::new("sensor");
    let read = Operation::execute("read");

    // Registering makes the implementation available. It grants nothing.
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

    // The guest's `env.read` import is backed by the sensor's `read` operation.
    let mut engine = Engine::new(Config::default())?;
    engine.linker_mut().define_function(
        "env",
        "read",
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

    // Without a grant, the call is refused.
    let mut ungranted = engine.instantiate_bytes(GUEST_WASM)?;
    match ungranted.call("run", Vec::new()) {
        Err(RuntimeError::HostFunction { .. }) => println!("without a grant: refused"),
        other => return Err(format!("expected a refusal, got {other:?}").into()),
    }

    // Granting the capability lets the same guest read the sensor.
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
    println!("with a grant: run() = {:?}", granted.call("run", Vec::new())?);
    Ok(())
}
