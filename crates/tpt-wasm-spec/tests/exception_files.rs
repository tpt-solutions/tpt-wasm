// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! The exception-handling files that run on the interpreter, through the Core harness.
//!
//! `throw.wast`, `throw_ref.wast`, `try_table.wast` and `tag.wast` pass every directive they contain on
//! `Micro`, with pinned directive counts. The compiled engines do not run exception handling, and must
//! keep refusing it.

use std::collections::HashMap;

use tpt_wasm_runtime::EngineMode;
use tpt_wasm_spec::{run_core_suite_with, CoreOutcome};

/// The directive counts of one file: each directive kind and how many times it occurs.
type Counts = &'static [(&'static str, usize)];

const FILES: &[(&str, &str, Counts)] = &[
    (
        "throw.wast",
        include_str!("../testdata/exceptions/throw.wast"),
        &[
            ("assert_exception", 7),
            ("assert_invalid", 3),
            ("assert_return", 2),
            ("module", 1),
        ],
    ),
    (
        "throw_ref.wast",
        include_str!("../testdata/exceptions/throw_ref.wast"),
        &[
            ("assert_exception", 7),
            ("assert_invalid", 2),
            ("assert_return", 5),
            ("module", 1),
        ],
    ),
    (
        "tag.wast",
        include_str!("../testdata/exceptions/tag.wast"),
        &[
            ("assert_invalid", 2),
            ("assert_unlinkable", 2),
            ("module", 4),
            ("register", 2),
        ],
    ),
    (
        "try_table.wast",
        include_str!("../testdata/exceptions/try_table.wast"),
        &[
            ("assert_exception", 4),
            ("assert_invalid", 9),
            ("assert_malformed", 2),
            ("assert_return", 43),
            ("assert_trap", 2),
            ("module", 6),
            ("register", 1),
        ],
    ),
];

#[test]
fn exception_files_pass_every_directive_on_the_interpreter() {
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
fn the_compiled_engines_refuse_exception_handling() {
    for (name, source, _) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Baseline)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        assert!(
            cases
                .iter()
                .any(|case| matches!(case.outcome, CoreOutcome::Failed(_))),
            "{name}: the baseline must refuse exception handling"
        );
    }
}
