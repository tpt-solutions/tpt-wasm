// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Exception handling, run through the Core harness on snippets the current pipeline can express.
//!
//! The vendored `exceptions/` files are not registered yet. Each needs something outside this
//! slice: `throw_ref.wast` and `throw.wast` use multi-value block types, and `try_table.wast` and
//! `tag.wast` use typed function references and `rec` groups. These snippets cover the same
//! instructions and linking rules with single-result blocks, so the interpreter's exception
//! semantics are checked now.

use tpt_wasm_runtime::EngineMode;
use tpt_wasm_spec::{run_core_suite_with, CoreCase, CoreOutcome};

/// Run a snippet on the interpreter, and assert every directive in it passed.
fn assert_all_pass(source: &str) -> Vec<CoreCase> {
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
    cases
}

#[test]
fn a_thrown_value_reaches_a_catch_with_a_matching_tag() {
    assert_all_pass(
        r#"
(module
  (tag $e-i32 (param i32))
  (tag $e0)
  (func (export "catch-i32") (param i32) (result i32)
    (block $h (result i32)
      (try_table (result i32) (catch $e-i32 $h)
        (if (i32.eqz (local.get 0)) (then (throw $e-i32 (i32.const 7))))
        (i32.const 2)
      )
      (return)
    )
  )
  (func (export "other-tag-passes-through") (result i32)
    (block $h
      (try_table (result i32) (catch $e0 $h)
        (throw $e-i32 (i32.const 5))
      )
      (return)
    )
    (i32.const 9)
  )
)
(assert_return (invoke "catch-i32" (i32.const 0)) (i32.const 7))
(assert_return (invoke "catch-i32" (i32.const 1)) (i32.const 2))
(assert_exception (invoke "other-tag-passes-through"))
"#,
    );
}

#[test]
fn catch_all_takes_every_exception_and_a_trap_is_not_caught() {
    assert_all_pass(
        r#"
(module
  (tag $e0)
  (tag $e1)
  (func (export "catch-all") (result i32)
    (block $h
      (try_table (catch_all $h) (throw $e1))
      (return (i32.const 1))
    )
    (i32.const 2)
  )
  (func (export "trap-not-caught") (result i32)
    (block $h
      (try_table (result i32) (catch_all $h) (unreachable))
      (return (i32.const 1))
    )
    (i32.const 2)
  )
)
(assert_return (invoke "catch-all") (i32.const 2))
(assert_trap (invoke "trap-not-caught") "unreachable")
"#,
    );
}

#[test]
fn an_exception_unwinds_through_a_call_to_the_catch_in_the_caller() {
    assert_all_pass(
        r#"
(module
  (tag $e (param i32))
  (func $thrower (param i32) (result i32)
    (throw $e (local.get 0))
  )
  (func (export "caller") (param i32) (result i32)
    (block $h (result i32)
      (try_table (result i32) (catch $e $h)
        (call $thrower (local.get 0))
      )
      (return)
    )
  )
)
(assert_return (invoke "caller" (i32.const 42)) (i32.const 42))
"#,
    );
}

#[test]
fn catch_ref_captures_an_exnref_that_throw_ref_rethrows_to_an_outer_catch_all() {
    assert_all_pass(
        r#"
(module
  (tag $e0)
  (func (export "rethrow") (result i32)
    (block $outer
      (try_table (catch_all $outer)
        (block $inner (result exnref)
          (try_table (catch_ref $e0 $inner) (throw $e0))
          (unreachable)
        )
        (throw_ref)
      )
      (return (i32.const 1))
    )
    (i32.const 2)
  )
  (func (export "null-rethrow") (result i32)
    (block $outer
      (try_table (catch_all $outer)
        (throw_ref (ref.null exn))
      )
      (return (i32.const 1))
    )
    (i32.const 3)
  )
)
(assert_return (invoke "rethrow") (i32.const 2))
(assert_trap (invoke "null-rethrow") "null reference")
"#,
    );
}

#[test]
fn an_exception_that_no_clause_catches_is_uncaught() {
    let cases = assert_all_pass(
        r#"
(module
  (tag $e0)
  (func (export "throw") (throw $e0))
)
(assert_exception (invoke "throw"))
"#,
    );
    assert!(cases
        .iter()
        .any(|case| case.directive == "assert_exception" && case.outcome == CoreOutcome::Thrown));
}

#[test]
fn a_tag_exported_and_imported_by_another_instance_matches_by_identity() {
    assert_all_pass(
        r#"
(module
  (tag $e0 (export "e0") (param i32))
  (func (export "throw") (param i32) (throw $e0 (local.get 0)))
)
(register "test")
(module
  (tag $imported (import "test" "e0") (param i32))
  (tag $own (param i32))
  (func $imported-throw (import "test" "throw") (param i32))
  (func (export "catch-imported") (result i32)
    (block $h (result i32)
      (try_table (result i32) (catch $imported $h)
        (call $imported-throw (i32.const 6))
        (i32.const 0)
      )
      (return)
    )
  )
  (func (export "own-tag-not-caught") (result i32)
    (block $h (result i32)
      (try_table (result i32) (catch $own $h)
        (call $imported-throw (i32.const 6))
        (i32.const 0)
      )
    )
  )
)
(assert_return (invoke "catch-imported") (i32.const 6))
(assert_exception (invoke "own-tag-not-caught"))
"#,
    );
}

#[test]
fn an_imported_tag_of_another_type_is_unlinkable() {
    assert_all_pass(
        r#"
(module
  (tag (export "t") (param i32))
)
(register "M")
(assert_unlinkable
  (module (tag (import "M" "t") (param f32)))
  "incompatible import type"
)
(assert_unlinkable
  (module (tag (import "M" "missing") (param i32)))
  "unknown import"
)
"#,
    );
}

#[test]
fn the_compiled_tiers_refuse_exception_handling() {
    // The baseline refuses the module, so its first directive is a failure, not a value.
    let source = r#"
(module
  (tag $e0)
  (func (export "throw") (throw $e0))
)
(assert_exception (invoke "throw"))
"#;
    let cases = run_core_suite_with(source, EngineMode::Baseline).expect("the snippet parses");
    assert!(
        cases
            .iter()
            .any(|case| matches!(case.outcome, CoreOutcome::Failed(_))),
        "the baseline must not run exception handling: {cases:?}"
    );
}
