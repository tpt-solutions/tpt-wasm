// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! The tail-call files from the spec suite, run through the Core harness.
//!
//! `return_call.wast` and `return_call_indirect.wast` pass every directive they contain on `Micro`,
//! `Baseline` and the optimizing engine, with pinned directive counts. Their typed references
//! (`(ref null $t)`) are checked by the validator and erased before any engine sees them.

use std::collections::HashMap;

use tpt_wasm_runtime::EngineMode;
use tpt_wasm_spec::{run_core_suite_with, CoreOutcome};

/// The directive counts of one file: each directive kind and how many times it occurs.
type Counts = &'static [(&'static str, usize)];

const FILES: &[(&str, &str, Counts)] = &[
    (
        "return_call.wast",
        include_str!("../testdata/tail-call/return_call.wast"),
        &[("assert_invalid", 14), ("assert_return", 34), ("module", 3)],
    ),
    (
        "return_call_indirect.wast",
        include_str!("../testdata/tail-call/return_call_indirect.wast"),
        &[
            ("assert_invalid", 19),
            ("assert_malformed", 11),
            ("assert_return", 43),
            ("assert_trap", 7),
            ("module", 3),
        ],
    ),
];

#[test]
fn tail_call_files_pass_every_directive_on_the_interpreter() {
    for (name, source, expected) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Micro)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut failures = Vec::new();
        for case in &cases {
            *counts.entry(case.directive).or_insert(0) += 1;
            if let CoreOutcome::Failed(reason) = &case.outcome {
                failures.push(format!("line {}: {reason}", case.line));
            }
        }
        for (directive, count) in *expected {
            assert_eq!(
                counts.get(directive).copied().unwrap_or(0),
                *count,
                "{name}: `{directive}` count changed"
            );
        }
        assert_eq!(
            counts.len(),
            expected.len(),
            "{name}: directive kinds changed"
        );
        assert!(
            failures.is_empty(),
            "{name}: {} directive(s) failed:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

#[test]
fn tail_call_files_pass_every_directive_on_the_baseline() {
    for (name, source, _) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Baseline)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|case| match &case.outcome {
                CoreOutcome::Failed(reason) => Some(format!("line {}: {reason}", case.line)),
                _ => None,
            })
            .collect();
        assert!(
            failures.is_empty(),
            "{name}: {} directive(s) failed on the baseline:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

#[test]
fn tail_call_files_pass_every_directive_on_the_optimizing_engine() {
    for (name, source, _) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Optimizing)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|case| match &case.outcome {
                CoreOutcome::Failed(reason) => Some(format!("line {}: {reason}", case.line)),
                _ => None,
            })
            .collect();
        assert!(
            failures.is_empty(),
            "{name}: {} directive(s) failed on the optimizing engine:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

#[cfg(feature = "native")]
#[test]
fn tail_call_files_pass_every_directive_on_the_native_tier() {
    for (name, source, _) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Jit)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|case| match &case.outcome {
                CoreOutcome::Failed(reason) => Some(format!("line {}: {reason}", case.line)),
                _ => None,
            })
            .collect();
        assert!(
            failures.is_empty(),
            "{name}: {} directive(s) failed on the native tier:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}
