// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! tpt-wasm CLI — decode, validate, inspect, run and diff WebAssembly modules.
//!
//! The CLI is a thin layer over the embedding API in `tpt-wasm`. It takes no
//! third-party argument-parsing crate: the surface is small, and every dependency
//! is one more thing the license and advisory audit has to cover.

use std::fs;
use std::process::ExitCode;

use tpt_wasm::{Config, Engine, EngineMode, Value};
use tpt_wasm_format::{ExportDesc, ImportDesc, Module};

const USAGE: &str = "\
Usage:
  tpt-wasm validate <module>
  tpt-wasm inspect  <module>
  tpt-wasm run  [--mode <mode>] <module> <export> [args...]
  tpt-wasm diff <module> <export> [args...]
  tpt-wasm --version

A module is a binary .wasm file, or a text .wat file that is compiled first.
Modes:     micro (default), baseline, optimizing, jit
Arguments: i32:<n>  i64:<n>  f32:<x>  f64:<x>

Exit status: 0 success, 1 failure or divergence, 2 usage error";

/// Every engine mode, in the order `diff` runs them. Micro is first because it is the
/// reference: the other modes are compared against its result.
const ALL_MODES: [EngineMode; 4] = [
    EngineMode::Micro,
    EngineMode::Baseline,
    EngineMode::Optimizing,
    EngineMode::Jit,
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run_cli(&args) {
        Ok(code) => code,
        Err(CliError::Usage(message)) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(CliError::Failed(message)) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}

enum CliError {
    /// The command line itself is wrong.
    Usage(String),
    /// The command ran and failed, or the engine modes disagreed.
    Failed(String),
}

type CliResult = Result<ExitCode, CliError>;

fn run_cli(args: &[String]) -> CliResult {
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            println!("tpt-wasm {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some("-V" | "--version") => {
            println!("tpt-wasm {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some("validate") => validate_command(&args[1..]),
        Some("inspect") => inspect_command(&args[1..]),
        Some("run") => run_command(&args[1..]),
        Some("diff") => diff_command(&args[1..]),
        Some(other) => Err(CliError::Usage(format!("unknown command `{other}`"))),
    }
}

fn validate_command(args: &[String]) -> CliResult {
    let [path] = args else {
        return Err(usage("validate takes exactly one module path"));
    };
    let bytes = read_module(path)?;
    let module = decode(path, &bytes)?;
    tpt_wasm::validate(module).map_err(|error| failed(format!("{path}: {error}")))?;
    println!("{path}: valid");
    Ok(ExitCode::SUCCESS)
}

fn inspect_command(args: &[String]) -> CliResult {
    let [path] = args else {
        return Err(usage("inspect takes exactly one module path"));
    };
    let bytes = read_module(path)?;
    let module = decode(path, &bytes)?;

    println!("{path}");
    println!(
        "  types {}  functions {}  tables {}  memories {}  globals {}  start {}",
        module.types.len(),
        module.functions.len(),
        module.tables.len(),
        module.memories.len(),
        module.globals.len(),
        module
            .start
            .map_or_else(|| "none".to_owned(), |index| index.to_string()),
    );
    println!("imports ({})", module.imports.len());
    for import in &module.imports {
        println!(
            "  {}.{}  {}",
            import.module,
            import.name,
            import_kind(&import.desc)
        );
    }
    println!("exports ({})", module.exports.len());
    for export in &module.exports {
        println!("  {}  {}", export.name, export_kind(&export.desc));
    }
    println!("(decoded only; run `tpt-wasm validate` to check it)");
    Ok(ExitCode::SUCCESS)
}

fn run_command(args: &[String]) -> CliResult {
    let (mode, rest) = take_mode(args)?;
    let [path, export, values @ ..] = rest else {
        return Err(usage("run takes a module path and an export name"));
    };
    let call_args = parse_arguments(values)?;
    let bytes = read_module(path)?;

    let results = call(&bytes, mode, export, &call_args).map_err(failed)?;
    for value in &results {
        println!("{}", format_value(value));
    }
    Ok(ExitCode::SUCCESS)
}

fn diff_command(args: &[String]) -> CliResult {
    let [path, export, values @ ..] = args else {
        return Err(usage("diff takes a module path and an export name"));
    };
    let call_args = parse_arguments(values)?;
    let bytes = read_module(path)?;

    let mut outcomes: Vec<(EngineMode, String)> = Vec::new();
    for mode in ALL_MODES {
        let outcome = match call(&bytes, mode, export, &call_args) {
            Ok(values) => values
                .iter()
                .map(format_value)
                .collect::<Vec<_>>()
                .join(", "),
            Err(message) => format!("error: {message}"),
        };
        println!("{mode:?}: {outcome}");
        outcomes.push((mode, outcome));
    }

    compare_outcomes(&outcomes).map_err(failed)?;
    println!("all {} modes agree", outcomes.len());
    Ok(ExitCode::SUCCESS)
}

/// Checks that every mode gave the outcome the first one gave. The first is Micro, the reference.
/// Returns the disagreeing modes in the error. Kept apart from `diff_command` so the divergence
/// path can be tested with outcomes that really differ, which no real engine mode produces today.
fn compare_outcomes(outcomes: &[(EngineMode, String)]) -> Result<(), String> {
    let Some(((reference_mode, reference), rest)) = outcomes.split_first() else {
        return Ok(());
    };
    let divergent: Vec<String> = rest
        .iter()
        .filter(|(_, outcome)| outcome != reference)
        .map(|(mode, _)| format!("{mode:?}"))
        .collect();
    if divergent.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} disagree with {reference_mode:?}",
            divergent.join(", ")
        ))
    }
}

/// Instantiate `bytes` in a fresh engine of `mode` and call `export`. Errors come back as text,
/// so that `diff` can compare a trap in one mode with a trap in another.
fn call(
    bytes: &[u8],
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
        .instantiate_bytes(bytes)
        .map_err(|error| error.to_string())?;
    instance
        .call(export, args.to_vec())
        .map_err(|error| error.to_string())
}

/// Accepts `--mode <name>` before the module path, and returns the mode and what follows.
fn take_mode(args: &[String]) -> Result<(EngineMode, &[String]), CliError> {
    match args {
        [flag, name, rest @ ..] if flag == "--mode" => Ok((parse_mode(name)?, rest)),
        [flag] if flag == "--mode" => Err(usage("--mode needs a value")),
        _ => Ok((EngineMode::Micro, args)),
    }
}

fn parse_mode(name: &str) -> Result<EngineMode, CliError> {
    match name {
        "micro" => Ok(EngineMode::Micro),
        "baseline" => Ok(EngineMode::Baseline),
        "optimizing" => Ok(EngineMode::Optimizing),
        "jit" => Ok(EngineMode::Jit),
        other => Err(usage(format!(
            "unknown mode `{other}` (expected micro, baseline, optimizing or jit)"
        ))),
    }
}

/// Parses `i32:5`, `i64:-3`, `f32:1.5` or `f64:2.0` into a typed argument.
fn parse_arguments(words: &[String]) -> Result<Vec<Value>, CliError> {
    words.iter().map(|word| parse_argument(word)).collect()
}

fn parse_argument(word: &str) -> Result<Value, CliError> {
    let Some((kind, text)) = word.split_once(':') else {
        return Err(usage(format!(
            "argument `{word}` needs a type prefix, such as i32:5"
        )));
    };
    let bad = || usage(format!("`{text}` is not a valid {kind} value"));
    match kind {
        "i32" => Ok(Value::I32(text.parse().map_err(|_| bad())?)),
        "i64" => Ok(Value::I64(text.parse().map_err(|_| bad())?)),
        "f32" => Ok(Value::F32(
            text.parse::<f32>().map_err(|_| bad())?.to_bits(),
        )),
        "f64" => Ok(Value::F64(
            text.parse::<f64>().map_err(|_| bad())?.to_bits(),
        )),
        other => Err(usage(format!(
            "unknown argument type `{other}` (expected i32, i64, f32 or f64)"
        ))),
    }
}

fn format_value(value: &Value) -> String {
    match value {
        Value::I32(n) => format!("i32:{n}"),
        Value::I64(n) => format!("i64:{n}"),
        Value::F32(bits) => format!("f32:{}", f32::from_bits(*bits)),
        Value::F64(bits) => format!("f64:{}", f64::from_bits(*bits)),
        other => format!("{other:?}"),
    }
}

/// Reads a module as bytes. A `.wat` file is text, and is compiled to bytes first, so the command line
/// accepts either form. Everything below this point works on bytes.
fn read_module(path: &str) -> Result<Vec<u8>, CliError> {
    if path.ends_with(".wat") {
        wat::parse_file(path).map_err(|error| failed(format!("{path}: {error}")))
    } else {
        fs::read(path).map_err(|error| failed(format!("cannot read {path}: {error}")))
    }
}

fn decode(path: &str, bytes: &[u8]) -> Result<Module, CliError> {
    tpt_wasm::decode(bytes).map_err(|error| failed(format!("{path}: {error}")))
}

fn import_kind(desc: &ImportDesc) -> String {
    match desc {
        ImportDesc::Function(type_index) => format!("func (type {type_index})"),
        ImportDesc::Table(_) => "table".to_owned(),
        ImportDesc::Memory(_) => "memory".to_owned(),
        ImportDesc::Global(_) => "global".to_owned(),
        ImportDesc::Tag(_) => "tag".to_owned(),
    }
}

fn export_kind(desc: &ExportDesc) -> String {
    match desc {
        ExportDesc::Function(index) => format!("func {index}"),
        ExportDesc::Table(index) => format!("table {index}"),
        ExportDesc::Memory(index) => format!("memory {index}"),
        ExportDesc::Global(index) => format!("global {index}"),
        ExportDesc::Tag(index) => format!("tag {index}"),
    }
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

fn failed(message: impl Into<String>) -> CliError {
    CliError::Failed(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcomes(results: [&str; 4]) -> Vec<(EngineMode, String)> {
        ALL_MODES
            .into_iter()
            .zip(results.map(str::to_owned))
            .collect()
    }

    #[test]
    fn modes_that_agree_pass() {
        let agreed = outcomes(["i32:5", "i32:5", "i32:5", "i32:5"]);
        assert_eq!(compare_outcomes(&agreed), Ok(()));
    }

    #[test]
    fn one_disagreeing_mode_is_named_against_the_reference() {
        let diverged = outcomes(["i32:5", "i32:5", "i32:5", "i32:6"]);
        assert_eq!(
            compare_outcomes(&diverged),
            Err("Jit disagree with Micro".to_owned())
        );
    }

    #[test]
    fn several_disagreeing_modes_are_all_named() {
        let diverged = outcomes(["error: trap", "i32:1", "error: trap", "i32:1"]);
        assert_eq!(
            compare_outcomes(&diverged),
            Err("Baseline, Jit disagree with Micro".to_owned())
        );
    }

    #[test]
    fn a_disagreement_about_an_error_counts() {
        let diverged = outcomes(["error: trap", "error: trap", "error: trap", "i32:0"]);
        assert!(compare_outcomes(&diverged).is_err());
    }

    #[test]
    fn no_outcomes_is_not_a_disagreement() {
        assert_eq!(compare_outcomes(&[]), Ok(()));
    }
}
