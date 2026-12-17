// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Tail calls through the Core harness, on snippets the pipeline can express.
//!
//! `return_call.wast` and `return_call_indirect.wast` are vendored but not registered: their
//! signatures use typed function references (`(ref null $t)`), which are not implemented. These
//! snippets cover the same instructions with plain function types. The depth test runs more nested
//! calls than the default call-depth limit, so it passes only if a tail call replaces its frame.

use tpt_wasm_runtime::EngineMode;
use tpt_wasm_spec::{run_core_suite_with, CoreOutcome};

fn assert_all_pass(source: &str) {
    let cases = run_core_suite_with(source, EngineMode::Micro).expect("the snippet parses");
    for case in &cases {
        assert!(
            !matches!(case.outcome, CoreOutcome::Failed(_)),
            "line {} ({}): {:?}",
            case.line,
            case.directive,
            case.outcome
        );
    }
}

#[test]
fn a_self_tail_call_runs_deeper_than_the_call_limit() {
    // The default call-depth limit is 1000, so 100000 nested calls would trap without tail calls.
    assert_all_pass(
        r#"
(module
  (func $count (export "count") (param i32) (result i32)
    (if (result i32) (i32.eqz (local.get 0))
      (then (i32.const 42))
      (else (return_call $count (i32.sub (local.get 0) (i32.const 1))))
    )
  )
)
(assert_return (invoke "count" (i32.const 100000)) (i32.const 42))
"#,
    );
}

#[test]
fn a_plain_call_to_the_same_depth_traps() {
    // The same recursion with an ordinary call exhausts the call depth, as the contrast.
    let cases = run_core_suite_with(
        r#"
(module
  (func $count (export "count") (param i32) (result i32)
    (if (result i32) (i32.eqz (local.get 0))
      (then (i32.const 42))
      (else (i32.add (i32.const 0) (call $count (i32.sub (local.get 0) (i32.const 1)))))
    )
  )
)
(assert_exhaustion (invoke "count" (i32.const 100000)) "call stack exhausted")
"#,
        EngineMode::Micro,
    )
    .expect("the snippet parses");
    assert!(
        cases
            .iter()
            .all(|case| !matches!(case.outcome, CoreOutcome::Failed(_))),
        "a plain call should exhaust the call depth: {cases:?}"
    );
}

#[test]
fn return_call_indirect_replaces_the_frame_through_a_table() {
    assert_all_pass(
        r#"
(module
  (type $t (func (param i32) (result i32)))
  (func $down (type $t)
    (if (result i32) (i32.eqz (local.get 0))
      (then (i32.const 7))
      (else (return_call_indirect (type $t) (i32.sub (local.get 0) (i32.const 1)) (i32.const 0)))
    )
  )
  (table funcref (elem $down))
  (func (export "run") (param i32) (result i32)
    (return_call_indirect (type $t) (local.get 0) (i32.const 0))
  )
)
(assert_return (invoke "run" (i32.const 0)) (i32.const 7))
(assert_return (invoke "run" (i32.const 100000)) (i32.const 7))
"#,
    );
}

#[test]
fn a_tail_call_to_a_host_function_returns_through_its_caller() {
    // `print_i32` has no results, so the tail call leaves the caller with none, as a return does.
    assert_all_pass(
        r#"
(module
  (func $print (import "spectest" "print_i32") (param i32))
  (func (export "forward") (param i32) (return_call $print (local.get 0)))
)
(assert_return (invoke "forward" (i32.const 5)))
"#,
    );
}

#[test]
fn the_compiled_engines_refuse_tail_calls() {
    let source = r#"
(module
  (func $count (export "count") (param i32) (result i32)
    (return_call $count (local.get 0))
  )
)
(assert_trap (invoke "count" (i32.const 1)) "call stack exhausted")
"#;
    let cases = run_core_suite_with(source, EngineMode::Baseline).expect("the snippet parses");
    assert!(
        cases
            .iter()
            .any(|case| matches!(case.outcome, CoreOutcome::Failed(_))),
        "the baseline must refuse tail calls: {cases:?}"
    );
}
