// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

// These tests spawn the binary, which Miri cannot do. They run in the normal test suite.
#![cfg(not(miri))]

//! End-to-end tests of the `tpt-wasm` binary: the exit statuses and the printed output that
//! scripts depend on.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// `(func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add)`.
const ADD_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // type section
    0x03, 0x02, 0x01, 0x00, // function section
    0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00, // export "add"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b, // code
];

/// A module that imports `env.f`, which the CLI has no way to provide.
const IMPORT_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x04, 0x01, 0x60, 0x00,
    0x00, // type: () -> ()
    0x02, 0x09, 0x01, 0x03, 0x65, 0x6e, 0x76, 0x01, 0x66, 0x00, 0x00, // import env.f
];

/// Writes `bytes` to a file unique to this test, in the system temporary directory.
fn module_file(name: &str, bytes: &[u8]) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tpt-wasm-cli-{}-{name}.wasm", std::process::id()));
    fs::write(&path, bytes).expect("write the test module");
    path
}

fn tpt_wasm(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tpt-wasm"))
        .args(args)
        .output()
        .expect("run the tpt-wasm binary")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn version_prints_the_package_version() {
    let output = tpt_wasm(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        format!("tpt-wasm {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn validate_accepts_a_valid_module() {
    let path = module_file("validate-ok", ADD_WASM);
    let output = tpt_wasm(&["validate", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).ends_with(": valid\n"));
    let _ = fs::remove_file(path);
}

#[test]
fn validate_refuses_bytes_that_are_not_wasm_with_status_1() {
    let path = module_file("validate-bad", b"not a wasm file");
    let output = tpt_wasm(&["validate", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("InvalidMagic"));
    let _ = fs::remove_file(path);
}

#[test]
fn run_prints_each_result_with_its_type() {
    let path = module_file("run-add", ADD_WASM);
    let output = tpt_wasm(&["run", path.to_str().unwrap(), "add", "i32:2", "i32:3"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "i32:5\n");
    let _ = fs::remove_file(path);
}

#[test]
fn run_refuses_an_untyped_argument_with_status_2() {
    let path = module_file("run-untyped", ADD_WASM);
    let output = tpt_wasm(&["run", path.to_str().unwrap(), "add", "5", "3"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("needs a type prefix"));
    let _ = fs::remove_file(path);
}

#[test]
fn run_reports_a_missing_export_with_status_1() {
    let path = module_file("run-missing", ADD_WASM);
    let output = tpt_wasm(&["run", path.to_str().unwrap(), "nope", "i32:1"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("unknown export: nope"));
    let _ = fs::remove_file(path);
}

#[test]
fn run_refuses_a_module_with_an_unresolved_import() {
    let path = module_file("run-import", IMPORT_WASM);
    let output = tpt_wasm(&["run", path.to_str().unwrap(), "f"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("missing import env::f"));
    let _ = fs::remove_file(path);
}

#[test]
fn diff_reports_agreement_across_every_mode() {
    let path = module_file("diff-add", ADD_WASM);
    let output = tpt_wasm(&["diff", path.to_str().unwrap(), "add", "i32:-7", "i32:3"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    for mode in ["Micro", "Baseline", "Optimizing", "Jit"] {
        assert!(
            text.contains(&format!("{mode}: i32:-4")),
            "missing {mode} in {text}"
        );
    }
    assert!(text.ends_with("all 4 modes agree\n"));
    let _ = fs::remove_file(path);
}

#[test]
fn an_unknown_command_is_a_usage_error() {
    let output = tpt_wasm(&["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown command `frobnicate`"));
}

/// Writes `text` to a `.wat` file unique to this test.
fn wat_file(name: &str, text: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("tpt-wasm-cli-{}-{name}.wat", std::process::id()));
    fs::write(&path, text).expect("write the test module");
    path
}

#[test]
fn run_accepts_a_text_module_and_compiles_it_first() {
    let path = wat_file(
        "run-text",
        r#"(module (func (export "add") (param i32 i32) (result i32)
             local.get 0 local.get 1 i32.add))"#,
    );
    let output = tpt_wasm(&["run", path.to_str().unwrap(), "add", "i32:2", "i32:3"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "i32:5\n");
    let _ = fs::remove_file(path);
}

#[test]
fn a_text_module_with_a_syntax_error_is_refused_with_status_1() {
    let path = wat_file("run-bad-text", "(module (func (export \"f\") bogus))");
    let output = tpt_wasm(&["validate", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("bogus"),
        "stderr: {}",
        stderr(&output)
    );
    let _ = fs::remove_file(path);
}

#[test]
fn inspect_capabilities_lists_each_import_as_a_required_grant() {
    let path = module_file("caps-import", IMPORT_WASM);
    let output = tpt_wasm(&["inspect", "--capabilities", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("[[import]]\nmodule = \"env\"\nname = \"f\"\nkind = \"func\"\nsignature = \"() -> ()\"\n"), "{text}");
    let _ = fs::remove_file(path);
}

#[test]
fn inspect_capabilities_on_a_module_with_no_imports_needs_no_grants() {
    let path = module_file("caps-none", ADD_WASM);
    let output = tpt_wasm(&["inspect", "--capabilities", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("(no imports)"));
    assert!(!text.contains("[[import]]"));
    let _ = fs::remove_file(path);
}

#[test]
fn diff_agrees_when_every_mode_refuses_the_same_wrong_call() {
    // A wrong argument count is refused in every mode. The modes must agree on the refusal, and
    // the refusal itself is not a divergence.
    let path = module_file("diff-arity", ADD_WASM);
    let output = tpt_wasm(&["diff", path.to_str().unwrap(), "add", "i32:2"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("all 4 modes agree"));
    let _ = fs::remove_file(path);
}

/// `(import "env" "call" (func (result i32)))` and `(func (export "run") (result i32) call 0)`.
const CALL_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f, // type: () -> i32
    0x02, 0x0c, 0x01, 0x03, 0x65, 0x6e, 0x76, 0x04, 0x63, 0x61, 0x6c, 0x6c, 0x00,
    0x00, // env.call
    0x03, 0x02, 0x01, 0x00, // one function, of type 0
    0x07, 0x07, 0x01, 0x03, 0x72, 0x75, 0x6e, 0x00, 0x01, // export "run"
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b, // body: call 0
];

/// Writes a trace file unique to this test.
fn trace_file(name: &str, text: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tpt-wasm-cli-{}-{name}.trace", std::process::id()));
    fs::write(&path, text).expect("write the test trace");
    path
}

const RECORDED: &str =
    "tpt-wasm-trace 1\nexport run\neffect env execute call i32:42\nresult i32:42\n";

#[test]
fn replay_reproduces_a_recorded_run_without_calling_a_capability() {
    let module = module_file("replay-ok", CALL_WASM);
    let trace = trace_file("replay-ok", RECORDED);
    let output = tpt_wasm(&["replay", trace.to_str().unwrap(), module.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("replayed run: [i32:42]; 1 effects matched the trace"));
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}

#[test]
fn replay_refuses_a_different_result_with_status_1() {
    let module = module_file("replay-result", CALL_WASM);
    let trace = trace_file(
        "replay-result",
        &RECORDED.replace("result i32:42", "result i32:7"),
    );
    let output = tpt_wasm(&["replay", trace.to_str().unwrap(), module.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the replay returned [i32:42], but the trace recorded [i32:7]")
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}

#[test]
fn replay_refuses_a_trace_recorded_from_another_module() {
    let module = module_file("replay-digest", CALL_WASM);
    let trace = trace_file(
        "replay-digest",
        &RECORDED.replacen(
            "export run",
            &format!("module-sha256 {}\nexport run", "00".repeat(32)),
            1,
        ),
    );
    let output = tpt_wasm(&["replay", trace.to_str().unwrap(), module.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("was recorded from a different module"));
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}

#[test]
fn replay_refuses_a_trace_with_effects_the_run_never_made() {
    let module = module_file("replay-unused", CALL_WASM);
    let trace = trace_file(
        "replay-unused",
        &RECORDED.replace("result", "effect env execute call i32:1\nresult"),
    );
    let output = tpt_wasm(&["replay", trace.to_str().unwrap(), module.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("1 recorded effects were not used"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}

#[test]
fn replay_names_the_line_of_a_malformed_trace() {
    let module = module_file("replay-malformed", CALL_WASM);
    let trace = trace_file(
        "replay-malformed",
        "tpt-wasm-trace 1\nexport run\nbogus line\n",
    );
    let output = tpt_wasm(&["replay", trace.to_str().unwrap(), module.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("trace line 3: unknown line `bogus`"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}

fn policy_file(name: &str, text: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tpt-wasm-cli-{}-{name}.toml", std::process::id()));
    fs::write(&path, text).expect("write the test policy");
    path
}

#[test]
fn replay_runs_when_the_policy_grants_what_the_trace_used() {
    let module = module_file("policy-ok", CALL_WASM);
    let trace = trace_file("policy-ok", RECORDED);
    let policy = policy_file(
        "policy-ok",
        "[[capability]]\nid = \"env\"\npermissions = [\"execute\"]\n",
    );
    let output = tpt_wasm(&[
        "replay",
        trace.to_str().unwrap(),
        module.to_str().unwrap(),
        "--policy",
        policy.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
    let _ = fs::remove_file(policy);
}

#[test]
fn replay_refuses_a_capability_the_policy_does_not_grant() {
    let module = module_file("policy-missing", CALL_WASM);
    let trace = trace_file("policy-missing", RECORDED);
    let policy = policy_file(
        "policy-missing",
        "[[capability]]\nid = \"other\"\npermissions = [\"execute\"]\n",
    );
    let output = tpt_wasm(&[
        "replay",
        trace.to_str().unwrap(),
        module.to_str().unwrap(),
        "--policy",
        policy.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the policy grants nothing to env"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
    let _ = fs::remove_file(policy);
}

#[test]
fn replay_refuses_a_permission_the_policy_does_not_grant() {
    let module = module_file("policy-perm", CALL_WASM);
    let trace = trace_file("policy-perm", RECORDED);
    let policy = policy_file(
        "policy-perm",
        "[[capability]]\nid = \"env\"\npermissions = [\"read\"]\n",
    );
    let output = tpt_wasm(&[
        "replay",
        trace.to_str().unwrap(),
        module.to_str().unwrap(),
        "--policy",
        policy.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("needs Execute, and the policy does not grant it"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
    let _ = fs::remove_file(policy);
}

#[test]
fn a_policy_with_an_unknown_key_is_refused_with_status_1() {
    let module = module_file("policy-key", CALL_WASM);
    let trace = trace_file("policy-key", RECORDED);
    let policy = policy_file(
        "policy-key",
        "[[capability]]\nid = \"env\"\npermission = [\"execute\"]\n",
    );
    let output = tpt_wasm(&[
        "replay",
        trace.to_str().unwrap(),
        module.to_str().unwrap(),
        "--policy",
        policy.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("needs a `permissions` list"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
    let _ = fs::remove_file(policy);
}

#[test]
fn replay_with_a_policy_flag_but_no_file_is_a_usage_error() {
    let module = module_file("policy-usage", CALL_WASM);
    let trace = trace_file("policy-usage", RECORDED);
    let output = tpt_wasm(&[
        "replay",
        trace.to_str().unwrap(),
        module.to_str().unwrap(),
        "--policy",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let _ = fs::remove_file(module);
    let _ = fs::remove_file(trace);
}
