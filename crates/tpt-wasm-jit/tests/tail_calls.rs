// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Tail calls in compiled code. A tail call replaces its caller's frame, so a chain of them runs at the
//! depth of one call, and the compiled code must return the same values and traps as the call it
//! stands for. These run on the native tier, so they need an x86-64, AArch64 or RISC-V host; the other targets refuse
//! tail calls and run them on the baseline.
#![cfg_attr(
    not(all(
        any(windows, unix),
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    )),
    allow(dead_code, unused_imports)
)]

use tpt_wasm_format::{Export, ExportDesc, Function, Module};
use tpt_wasm_jit::{compile_module, CompiledModule, JitError};
use tpt_wasm_types::{FunctionType, ResultType, Trap, ValueType};

/// One `i32 -> i32` function per body, all exported as `f<index>`.
fn module(bodies: Vec<Vec<u8>>) -> Module {
    let count = bodies.len();
    let types = vec![
        FunctionType {
            params: ResultType(vec![ValueType::I32]),
            results: ResultType(vec![ValueType::I32]),
        };
        count
    ];
    let functions: Vec<Function> = bodies
        .into_iter()
        .enumerate()
        .map(|(index, body)| Function {
            type_index: index as u32,
            locals: Vec::new(),
            body,
        })
        .collect();
    let exports: Vec<Export> = (0..count)
        .map(|index| Export {
            name: format!("f{index}"),
            desc: ExportDesc::Function(index as u32),
        })
        .collect();
    Module {
        types,
        functions,
        exports,
        ..Module::default()
    }
}

/// Compile every function of the module together, as the runtime does.
fn compiled(module: &Module, max_call_depth: u64) -> CompiledModule {
    let validated = tpt_wasm_validate::validate(module.clone()).expect("the module validates");
    let verified = tpt_wasm_ir::lower_and_verify(&validated).expect("the module lowers");
    compile_module(verified.module(), max_call_depth, true)
}

/// The compiled outcome of one call, as Micro reports it.
fn native(code: &CompiledModule, index: usize, arg: i32) -> Result<i32, Trap> {
    match code.call(index, &[i64::from(arg)], None) {
        Ok(bits) => Ok(bits as u32 as i32),
        Err(JitError::Trap(trap)) => Err(trap),
        Err(other) => panic!("the compiled code failed without a trap: {other}"),
    }
}

/// `if n == 0 then <base> else return_call <callee> (n - 1)`, a function of one `i32`.
fn countdown(base: i32, callee: u8) -> Vec<u8> {
    vec![
        0x20, 0x00, // local.get 0
        0x45, // i32.eqz
        0x04, 0x7F, // if (result i32)
        0x41, base as u8, // i32.const base (a single-byte signed LEB)
        0x05,       // else
        0x20, 0x00, // local.get 0
        0x41, 0x01, // i32.const 1
        0x6B, // i32.sub
        0x12, callee, // return_call callee
        0x0B,   // end (if)
        0x0B,   // end (function)
    ]
}

#[cfg(all(
    any(windows, unix),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
#[test]
fn a_self_tail_call_runs_far_past_the_call_depth_limit() {
    // f0 tail-calls itself 100000 times. With a call-depth limit of 1000 a call-based chain would trap;
    // the tail chain keeps one frame, so it returns the base value.
    let code = compiled(&module(vec![countdown(42, 0)]), 1000);
    assert!(
        code.is_compiled(0),
        "the self tail call is compiled natively"
    );
    assert_eq!(native(&code, 0, 100_000), Ok(42));
    assert_eq!(native(&code, 0, 0), Ok(42));
}

#[cfg(all(
    any(windows, unix),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
#[test]
fn mutual_tail_calls_alternate_between_two_functions() {
    // f0 hands n - 1 to f1 and f1 hands it back to f0, so f0(n) is 7 for even n and 9 for odd n.
    let code = compiled(&module(vec![countdown(7, 1), countdown(9, 0)]), 1000);
    assert!(code.is_compiled(0) && code.is_compiled(1));
    for n in 0..20 {
        let expected = if n % 2 == 0 { 7 } else { 9 };
        assert_eq!(native(&code, 0, n), Ok(expected), "f0({n})");
    }
    assert_eq!(native(&code, 0, 100_000), Ok(7));
    assert_eq!(native(&code, 0, 99_999), Ok(9));
}

#[cfg(all(
    any(windows, unix),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
#[test]
fn a_call_to_a_tail_chain_returns_to_its_caller() {
    // f2 calls f0 with a plain call, and f0's tail chain ends in f1 at 9 (odd input). The call site in
    // f2 must run the chain and add 1 to the result, so f2(100001) is 10.
    let caller = vec![
        0x41, 0x01, // i32.const 1
        0x20, 0x00, // local.get 0
        0x10, 0x00, // call 0
        0x6A, // i32.add
        0x0B,
    ];
    let code = compiled(
        &module(vec![countdown(7, 1), countdown(9, 0), caller]),
        1000,
    );
    assert!(code.is_compiled(2), "the caller is compiled natively");
    assert_eq!(native(&code, 2, 100_001), Ok(10));
    assert_eq!(native(&code, 2, 100_000), Ok(8));
}

#[cfg(all(
    any(windows, unix),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
#[test]
fn a_trap_at_the_end_of_a_tail_chain_is_the_trap_of_the_call() {
    // f0 counts down and then divides by zero. Reached through the tail chain, the trap is reported as
    // the division's own.
    let divide = vec![
        0x20, 0x00, // local.get 0
        0x45, // i32.eqz
        0x04, 0x7F, // if (result i32)
        0x41, 0x01, // i32.const 1
        0x41, 0x00, // i32.const 0
        0x6D, // i32.div_s: traps
        0x05, // else
        0x20, 0x00, // local.get 0
        0x41, 0x01, // i32.const 1
        0x6B, // i32.sub
        0x12, 0x00, // return_call 0
        0x0B, // end (if)
        0x0B, // end (function)
    ];
    let code = compiled(&module(vec![divide]), 1000);
    assert_eq!(native(&code, 0, 5), Err(Trap::IntegerDivisionByZero));
    assert_eq!(native(&code, 0, 0), Err(Trap::IntegerDivisionByZero));
}
