// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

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
