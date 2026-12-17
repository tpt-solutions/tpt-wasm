// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Exception handling is off by default: a module with a tag is refused, and with the feature on the
//! interpreter instantiates it and exports the tag.

use tpt_wasm_runtime::{Config, Engine, EngineMode, RuntimeError};

/// A module with one tag of type `(i32) -> ()`, exported as `t`.
fn module_with_exported_tag() -> Vec<u8> {
    vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
        0x01, 0x05, 0x01, 0x60, 0x01, 0x7f,
        0x00, // type section: one function type (i32) -> ()
        0x0d, 0x03, 0x01, 0x00, 0x00, // tag section: one tag of type 0
        0x07, 0x05, 0x01, 0x01, b't', 0x04, 0x00, // export section: "t" is tag 0
    ]
}

#[test]
fn a_module_with_a_tag_is_refused_while_the_feature_is_off() {
    let engine = Engine::new(Config {
        engine_mode: EngineMode::Micro,
        ..Config::default()
    })
    .expect("engine");
    let error = engine
        .instantiate_bytes(&module_with_exported_tag())
        .expect_err("the default config refuses exception handling");
    assert!(
        matches!(
            error,
            RuntimeError::UnsupportedFeature("exception handling")
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn a_module_with_a_tag_instantiates_when_the_feature_is_on() {
    let mut config = Config {
        engine_mode: EngineMode::Micro,
        ..Config::default()
    };
    config.features.exception_handling = true;
    let engine = Engine::new(config).expect("engine");
    engine
        .instantiate_bytes(&module_with_exported_tag())
        .expect("the tag module instantiates with exception handling on");
}

#[test]
fn a_module_that_only_declares_a_tag_instantiates_on_the_baseline() {
    // The tag is never thrown or caught, so the compiled tier has nothing it cannot run. A function
    // that does throw or catch is refused by the lowering instead.
    let mut config = Config {
        engine_mode: EngineMode::Baseline,
        ..Config::default()
    };
    config.features.exception_handling = true;
    let engine = Engine::new(config).expect("engine");
    engine
        .instantiate_bytes(&module_with_exported_tag())
        .expect("a tag-only module instantiates on the baseline");
}
