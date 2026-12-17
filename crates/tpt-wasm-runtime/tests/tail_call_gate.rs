// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Tail calls are off by default: a module with a `return_call` is refused until the feature is on.

use tpt_wasm_runtime::{Config, Engine, EngineMode, RuntimeError};

/// One function of type `() -> ()` whose body is `return_call 0`, so it calls itself in tail position.
fn self_tail_call_module() -> Vec<u8> {
    vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
        0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type section: () -> ()
        0x03, 0x02, 0x01, 0x00, // function section: one function of type 0
        0x0a, 0x06, 0x01, 0x04, 0x00, 0x12, 0x00, 0x0b, // code: no locals, return_call 0, end
    ]
}

#[test]
fn a_module_with_a_tail_call_is_refused_while_the_feature_is_off() {
    let engine = Engine::new(Config {
        engine_mode: EngineMode::Micro,
        ..Config::default()
    })
    .expect("engine");
    let error = engine
        .instantiate_bytes(&self_tail_call_module())
        .expect_err("the default config refuses tail calls");
    assert!(
        matches!(error, RuntimeError::UnsupportedFeature("tail calls")),
        "unexpected error: {error:?}"
    );
}

#[test]
fn a_module_with_a_tail_call_instantiates_when_the_feature_is_on() {
    let mut config = Config {
        engine_mode: EngineMode::Micro,
        ..Config::default()
    };
    config.features.tail_call = true;
    let engine = Engine::new(config).expect("engine");
    engine
        .instantiate_bytes(&self_tail_call_module())
        .expect("the tail-call module instantiates with the feature on");
}
