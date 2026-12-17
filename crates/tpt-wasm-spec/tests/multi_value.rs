// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! The multi-value proposal's control-flow files, run through the Core harness.
//!
//! A block may take parameters and leave several results, through a type index. The interpreter
//! (`Micro`) and the baseline both run every directive of these files, and each directive kind must
//! occur the pinned number of times. The optimizing tier refuses some of them at instantiation: its
//! contract check rejects the optimized `block`, `if` and `loop` functions, because the merge logic
//! does not account for block parameters yet. A refusal is safe. The test below only allows refusals,
//! never a directive that runs and disagrees. The `assert_invalid` and `assert_malformed` directives
//! are text-format checks the harness skips, as it does for every suite, so the validator's
//! multi-value rejections are not exercised here.

use std::collections::HashMap;

use tpt_wasm_runtime::EngineMode;
use tpt_wasm_spec::{run_core_suite_with, CoreOutcome};

/// The directive counts of one file: each directive kind and how many times it occurs.
type Counts = &'static [(&'static str, usize)];

const FILES: &[(&str, &str, Counts)] = &[
    (
        "block.wast",
        include_str!("../testdata/multi-value/block.wast"),
        &[
            ("assert_invalid", 155),
            ("assert_malformed", 15),
            ("assert_return", 52),
            ("module", 1),
        ],
    ),
    (
        "br.wast",
        include_str!("../testdata/multi-value/br.wast"),
        &[("assert_invalid", 20), ("assert_return", 76), ("module", 1)],
    ),
    (
        "fac.wast",
        include_str!("../testdata/multi-value/fac.wast"),
        &[
            ("assert_exhaustion", 1),
            ("assert_return", 6),
            ("module", 1),
        ],
    ),
    (
        "func.wast",
        include_str!("../testdata/multi-value/func.wast"),
        &[
            ("assert_invalid", 52),
            ("assert_malformed", 23),
            ("assert_return", 96),
            ("module", 4),
        ],
    ),
    (
        "if.wast",
        include_str!("../testdata/multi-value/if.wast"),
        &[
            ("assert_invalid", 92),
            ("assert_malformed", 24),
            ("assert_return", 123),
            ("assert_trap", 1),
            ("module", 1),
        ],
    ),
    (
        "loop.wast",
        include_str!("../testdata/multi-value/loop.wast"),
        &[
            ("assert_invalid", 27),
            ("assert_malformed", 15),
            ("assert_return", 78),
            ("module", 1),
        ],
    ),
];

#[test]
fn every_multi_value_file_passes_on_the_interpreter() {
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
            "{name}: a directive kind appeared or disappeared"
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
fn the_baseline_runs_every_multi_value_file() {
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
fn the_optimizer_refuses_multi_value_files_rather_than_miscompiling_them() {
    // Every failure on the optimizing tier must be its contract refusal. A directive that runs and
    // returns a different value would be a miscompilation, and would not contain "refused".
    // `block`, `if` and `loop` are named because they are refused at instantiation today, so this
    // records the gap. When the optimizer accepts them, these files should join the suite list.
    let mut refused = Vec::new();
    for (name, source, _) in FILES {
        let cases = run_core_suite_with(source, EngineMode::Optimizing)
            .unwrap_or_else(|error| panic!("{name}: could not parse: {error}"));
        for case in &cases {
            if let CoreOutcome::Failed(reason) = &case.outcome {
                assert!(
                    reason.contains("refused"),
                    "{name} line {}: the optimizer ran a multi-value block and got a wrong result: {reason}",
                    case.line
                );
                refused.push(*name);
                break;
            }
        }
    }
    for expected in ["block.wast", "if.wast", "loop.wast"] {
        assert!(
            refused.contains(&expected),
            "{expected} is no longer refused by the optimizer; move it into the suite list"
        );
    }
}
