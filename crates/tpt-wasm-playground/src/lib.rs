// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! The browser playground's engine. This crate is built for `wasm32-unknown-unknown` and loaded by
//! the page in `www/`. It runs a module on the interpreters that work in a browser, and reports
//! whether they agree, which is the project's central invariant.
//!
//! The boundary is a plain C ABI, so the page needs no bindings generator. Text crosses it as UTF-8
//! bytes, and each function returns a result as a buffer the page must release with `tpt_free`.
//! The result's first line is the status: `ok`, `agree`, `diverged` or `error`. The lines after it
//! are the details.
//!
//! Only the Micro, Baseline and Optimizing modes are offered. The JIT generates native code, which a
//! browser does not allow.

use tpt_wasm::trace::{format_value, parse_value};
use tpt_wasm::{Config, Engine, EngineMode, Value};

/// The modes the playground runs, in the order `tpt_diff` reports them. Micro is the reference.
const MODES: [(EngineMode, &str); 3] = [
    (EngineMode::Micro, "Micro"),
    (EngineMode::Baseline, "Baseline"),
    (EngineMode::Optimizing, "Optimizing"),
];

/// Allocates `len` bytes for the page to write into. Release them with `tpt_free`.
#[no_mangle]
pub extern "C" fn tpt_alloc(len: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; len].into_boxed_slice()) as *mut u8
}

/// Releases a buffer from `tpt_alloc`, or a result from `tpt_run` or `tpt_diff`.
///
/// # Safety
///
/// `ptr` and `len` must be exactly a pointer and length returned by this module, and the buffer must
/// not be released twice.
#[no_mangle]
pub unsafe extern "C" fn tpt_free(ptr: *mut u8, len: usize) {
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)));
}

/// Runs `export` of the module with the given typed arguments, on the mode at `mode` (0 Micro,
/// 1 Baseline, 2 Optimizing). Returns the result packed as `(ptr << 32) | len`.
///
/// # Safety
///
/// Each pointer and length pair must describe a live buffer of this module's memory, as the page
/// obtains them from `tpt_alloc`.
#[no_mangle]
pub unsafe extern "C" fn tpt_run(
    module: *const u8,
    module_len: usize,
    export: *const u8,
    export_len: usize,
    args: *const u8,
    args_len: usize,
    mode: u32,
) -> u64 {
    let text = match (
        read(module, module_len),
        read_str(export, export_len),
        read_str(args, args_len),
    ) {
        (Some(module), Ok(export), Ok(args)) => match MODES.get(mode as usize) {
            Some((mode, _)) => run(module, *mode, export, args),
            None => error(&format!("unknown mode {mode}")),
        },
        _ => error("the page sent text that is not UTF-8"),
    };
    pack(text)
}

/// Runs `export` on every mode and reports whether they agree. Returns the result packed as
/// `(ptr << 32) | len`.
///
/// # Safety
///
/// As for `tpt_run`.
#[no_mangle]
pub unsafe extern "C" fn tpt_diff(
    module: *const u8,
    module_len: usize,
    export: *const u8,
    export_len: usize,
    args: *const u8,
    args_len: usize,
) -> u64 {
    let text = match (
        read(module, module_len),
        read_str(export, export_len),
        read_str(args, args_len),
    ) {
        (Some(module), Ok(export), Ok(args)) => diff(module, export, args),
        _ => error("the page sent text that is not UTF-8"),
    };
    pack(text)
}

/// The version of this crate, for the page to show.
#[no_mangle]
pub extern "C" fn tpt_version() -> u64 {
    pack(env!("CARGO_PKG_VERSION").to_owned())
}

/// # Safety
///
/// `ptr` must be valid for `len` bytes, or `len` must be zero.
unsafe fn read<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    Some(std::slice::from_raw_parts(ptr, len))
}

/// # Safety
///
/// As for `read`.
unsafe fn read_str<'a>(ptr: *const u8, len: usize) -> Result<&'a str, ()> {
    let bytes = read(ptr, len).ok_or(())?;
    std::str::from_utf8(bytes).map_err(|_| ())
}

fn pack(text: String) -> u64 {
    let bytes = text.into_bytes().into_boxed_slice();
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes) as *mut u8 as u64;
    (ptr << 32) | len
}

fn error(message: &str) -> String {
    format!("error\n{message}")
}

fn parse_args(text: &str) -> Result<Vec<Value>, String> {
    text.split_whitespace().map(parse_value).collect()
}

/// The outcome of one call, as text: the values, or the error.
fn outcome(result: &Result<Vec<Value>, String>) -> String {
    match result {
        Ok(values) => values
            .iter()
            .map(|value| format_value(value).unwrap_or_else(|e| e))
            .collect::<Vec<_>>()
            .join(", "),
        Err(message) => format!("error: {message}"),
    }
}

fn execute(
    module: &[u8],
    mode: EngineMode,
    export: &str,
    args: &[Value],
) -> Result<Vec<Value>, String> {
    let config = Config {
        engine_mode: mode,
        ..Config::default()
    };
    let engine = Engine::new(config).map_err(|error| error.to_string())?;
    let mut instance = engine
        .instantiate_bytes(module)
        .map_err(|error| error.to_string())?;
    instance
        .call(export, args.to_vec())
        .map_err(|error| error.to_string())
}

fn run(module: &[u8], mode: EngineMode, export: &str, args: &str) -> String {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err(message) => return error(&message),
    };
    match execute(module, mode, export, &args) {
        Ok(values) => format!("ok\n{}", outcome(&Ok(values))),
        Err(message) => error(&message),
    }
}

fn diff(module: &[u8], export: &str, args: &str) -> String {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err(message) => return error(&message),
    };
    let outcomes: Vec<(&str, String)> = MODES
        .iter()
        .map(|(mode, name)| (*name, outcome(&execute(module, *mode, export, &args))))
        .collect();
    let reference = &outcomes[0].1;
    let agree = outcomes.iter().all(|(_, text)| text == reference);
    let mut out = String::from(if agree { "agree\n" } else { "diverged\n" });
    for (name, text) in &outcomes {
        out.push_str(&format!("{name}: {text}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add)`.
    const ADD: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f,
        0x01, 0x7f, 0x03, 0x02, 0x01, 0x00, 0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00,
        0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b,
    ];

    #[test]
    fn a_run_reports_ok_and_the_typed_result() {
        assert_eq!(
            run(ADD, EngineMode::Micro, "add", "i32:2 i32:3"),
            "ok\ni32:5"
        );
    }

    #[test]
    fn a_missing_export_is_an_error_not_a_panic() {
        assert!(run(ADD, EngineMode::Micro, "nope", "").starts_with("error\n"));
    }

    #[test]
    fn the_modes_agree_on_add() {
        let text = diff(ADD, "add", "i32:2 i32:3");
        assert!(text.starts_with("agree\n"), "{text}");
        assert!(text.contains("Baseline: i32:5"), "{text}");
    }

    #[test]
    fn an_untyped_argument_is_refused_before_any_mode_runs() {
        assert!(diff(ADD, "add", "2 3").starts_with("error\n"));
    }
}
