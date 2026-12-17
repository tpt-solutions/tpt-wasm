// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! tpt-wasm CLI — decode, validate, inspect, run and diff WebAssembly modules.
//!
//! The CLI is a thin layer over the embedding API in `tpt-wasm`. It takes no
//! third-party argument-parsing crate: the surface is small, and every dependency
//! is one more thing the license and advisory audit has to cover.

use std::collections::BTreeMap;
use std::fs;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tpt_wasm::trace::Trace;
use tpt_wasm::{
    CapabilityDescriptor, CapabilityGrant, CapabilityHostFunction, CapabilityId, Config, Engine,
    EngineMode, ExecutionMode, Host, Operation, Permission, Permissions, Value, ValueType,
};
use tpt_wasm_format::{ExportDesc, ImportDesc, Module};

const USAGE: &str = "\
Usage:
  tpt-wasm validate <module>
  tpt-wasm inspect  [--capabilities] <module>
  tpt-wasm run  [--mode <mode>] <module> <export> [args...]
  tpt-wasm diff <module> <export> [args...]
  tpt-wasm replay <trace> <module> [--policy <file>]
  tpt-wasm --version

A module is a binary .wasm file, or a text .wat file that is compiled first.
Modes:     micro (default), baseline, optimizing, jit
Arguments: i32:<n>  i64:<n>  f32:<x>  f64:<x>
Replay:    re-runs the export a trace recorded, feeding the recorded host effects back
           instead of calling any capability, and checks the result and the effects match
Policy:    with --policy <file>, the replay runs only if the policy grants every capability the
           trace used, with each permission its operations needed. The file is TOML:
             [[capability]]
             id = 'sensor'
             permissions = ['read']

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
        Some("replay") => replay_command(&args[1..]),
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
    let (capabilities, rest) = match args {
        [flag, rest @ ..] if flag == "--capabilities" => (true, rest),
        _ => (false, args),
    };
    let [path] = rest else {
        return Err(usage(
            "inspect takes one module path, and optionally --capabilities",
        ));
    };
    let bytes = read_module(path)?;
    let module = decode(path, &bytes)?;

    if capabilities {
        print_required_grants(path, &module);
        return Ok(ExitCode::SUCCESS);
    }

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

/// Prints the grants a module needs, as TOML that can seed a policy file.
///
/// A module reaches the outside world only through its imports, and the spec makes each
/// `(module, name)` pair unique, so the imports are exactly the minimal set of grants: a
/// module that imports nothing needs none. The embedder decides which capability backs each
/// import; this output names what must be backed.
fn print_required_grants(path: &str, module: &Module) {
    println!("# Grants needed by {path}. Each import must be backed by a granted capability.");
    println!("# A module with no imports needs no grants.");
    if module.imports.is_empty() {
        println!("# (no imports)");
    }
    for import in &module.imports {
        let (kind, signature) = match &import.desc {
            ImportDesc::Function(type_index) => (
                "func".to_owned(),
                module.types.get(*type_index as usize).map_or_else(
                    || "unknown type".to_owned(),
                    |function| signature(&function.params.0, &function.results.0),
                ),
            ),
            other => (import_kind(other), String::new()),
        };
        println!();
        println!("[[import]]");
        println!("module = {:?}", import.module);
        println!("name = {:?}", import.name);
        println!("kind = {kind:?}");
        if !signature.is_empty() {
            println!("signature = {signature:?}");
        }
    }
}

/// A function signature as `(i32, i64) -> (f64)`.
fn signature(params: &[ValueType], results: &[ValueType]) -> String {
    let names = |types: &[ValueType]| {
        types
            .iter()
            .map(|t| format!("{t:?}").to_lowercase())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("({}) -> ({})", names(params), names(results))
}

/// Replays a recorded run against its module. The module's imports are backed by the replay host,
/// which hands back the recorded results in order and calls no live capability. The replay passes
/// only if the result matches the one recorded and every recorded effect was used.
fn replay_command(args: &[String]) -> CliResult {
    let (trace_path, module_path, policy_path) = match args {
        [trace, module] => (trace, module, None),
        [trace, module, flag, policy] if flag == "--policy" => (trace, module, Some(policy)),
        _ => {
            return Err(usage(
                "replay takes a trace file, a module path, and optionally --policy <file>",
            ))
        }
    };
    let text =
        fs::read_to_string(trace_path).map_err(|error| failed(format!("{trace_path}: {error}")))?;
    let trace = Trace::parse(&text).map_err(|error| failed(format!("{trace_path}: {error}")))?;
    let bytes = read_module(module_path)?;
    let module = decode(module_path, &bytes)?;

    if let Some(expected) = &trace.module_sha256 {
        let actual = sha256_hex(&bytes);
        if &actual != expected {
            return Err(failed(format!(
                "{trace_path} was recorded from a different module: it records sha256 {expected}, {module_path} is {actual}"
            )));
        }
    }

    if let Some(policy_path) = policy_path {
        let policy = read_policy(policy_path)?;
        check_policy(&trace, &policy).map_err(|reason| {
            failed(format!(
                "{trace_path} is not allowed by {policy_path}: {reason}"
            ))
        })?;
    }

    let result = replay(&trace, &bytes, &module).map_err(failed)?;
    let shown: Vec<String> = result.iter().map(format_value).collect();
    println!(
        "replayed {}: [{}]; {} effects matched the trace",
        trace.export,
        shown.join(", "),
        trace.effects.len()
    );
    Ok(ExitCode::SUCCESS)
}

/// The permissions a replay policy grants, by capability id.
type Policy = BTreeMap<String, Vec<Permission>>;

/// Reads a replay policy: one `[[capability]]` table per granted capability, with an `id` and a
/// `permissions` list of `read`, `write` and `execute`. Any other key is refused, so a misspelt
/// one cannot silently grant less than the file says.
fn read_policy(path: &str) -> Result<Policy, CliError> {
    let text = fs::read_to_string(path).map_err(|error| failed(format!("{path}: {error}")))?;
    let table: toml::Table =
        toml::from_str(&text).map_err(|error| failed(format!("{path}: {error}")))?;
    for key in table.keys() {
        if key != "capability" {
            return Err(failed(format!(
                "{path}: unknown key `{key}`; a policy has only [[capability]] tables"
            )));
        }
    }
    let entries = match table.get("capability") {
        None => return Ok(Policy::new()),
        Some(toml::Value::Array(entries)) => entries,
        Some(_) => {
            return Err(failed(format!(
                "{path}: `capability` must be [[capability]] tables"
            )))
        }
    };
    let mut policy = Policy::new();
    for entry in entries {
        let toml::Value::Table(entry) = entry else {
            return Err(failed(format!("{path}: each `capability` must be a table")));
        };
        let id = match entry.get("id") {
            Some(toml::Value::String(id)) if !id.is_empty() => id.clone(),
            _ => {
                return Err(failed(format!(
                    "{path}: each [[capability]] needs a non-empty `id`"
                )))
            }
        };
        let names = match entry.get("permissions") {
            Some(toml::Value::Array(names)) => names,
            _ => {
                return Err(failed(format!(
                    "{path}: [[capability]] {id} needs a `permissions` list"
                )))
            }
        };
        let mut permissions = Vec::new();
        for name in names {
            let permission = match name.as_str() {
                Some("read") => Permission::Read,
                Some("write") => Permission::Write,
                Some("execute") => Permission::Execute,
                _ => {
                    return Err(failed(format!(
                        "{path}: [[capability]] {id} has `{name}`; permissions are read, write or execute"
                    )))
                }
            };
            if !permissions.contains(&permission) {
                permissions.push(permission);
            }
        }
        if policy.insert(id.clone(), permissions).is_some() {
            return Err(failed(format!("{path}: capability {id} is granted twice")));
        }
    }
    Ok(policy)
}

/// Checks that every effect the trace recorded is allowed by the policy: its capability is granted,
/// and the granted permissions include the one its operation needs. Refuses the first that is not.
fn check_policy(trace: &Trace, policy: &Policy) -> Result<(), String> {
    for effect in &trace.effects {
        let capability = effect.capability.as_str();
        let needed = effect.operation.permission();
        match policy.get(capability) {
            None => {
                return Err(format!(
                    "the trace calls {capability}.{}, and the policy grants nothing to {capability}",
                    effect.operation.as_str()
                ))
            }
            Some(granted) if !granted.contains(&needed) => {
                return Err(format!(
                    "the trace calls {capability}.{}, which needs {needed:?}, and the policy does not grant it",
                    effect.operation.as_str()
                ))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The implementation registered for a replayed capability. A replay answers from the trace, so
/// this is never asked to do anything; it refuses if it ever is.
struct ReplayStub {
    id: CapabilityId,
}

impl tpt_wasm::Capability for ReplayStub {
    fn id(&self) -> &CapabilityId {
        &self.id
    }

    fn invoke(
        &mut self,
        operation: &Operation,
        _args: &[Value],
    ) -> Result<Vec<Value>, tpt_wasm_capability::HostError> {
        Err(tpt_wasm_capability::HostError(format!(
            "replay refused a live call to {}.{}",
            self.id.as_str(),
            operation.as_str()
        )))
    }
}

/// Runs the trace's export against the module, with every import backed by the replay host.
/// Returns the result, or the first reason the replay does not match the trace.
fn replay(trace: &Trace, bytes: &[u8], module: &Module) -> Result<Vec<Value>, String> {
    let host = Arc::new(Mutex::new(Host::new(ExecutionMode::RecordReplay)));

    // For each recorded capability: register it with the operations the trace used, and grant
    // exactly the permissions those operations need. Its implementation is a stub, because a
    // replay never calls one; a call that is not in the trace is refused by the replay itself.
    let mut capabilities: BTreeMap<&str, (Permissions, Vec<Operation>)> = BTreeMap::new();
    for effect in &trace.effects {
        let (permissions, operations) = capabilities
            .entry(effect.capability.as_str())
            .or_insert_with(|| {
                (
                    Permissions {
                        read: false,
                        write: false,
                        execute: false,
                    },
                    Vec::new(),
                )
            });
        match effect.operation.permission() {
            Permission::Read => permissions.read = true,
            Permission::Write => permissions.write = true,
            Permission::Execute => permissions.execute = true,
        }
        if !operations.contains(&effect.operation) {
            operations.push(effect.operation.clone());
        }
    }
    {
        let mut host = host
            .lock()
            .map_err(|_| "the replay host is poisoned".to_owned())?;
        for (capability, (permissions, operations)) in capabilities {
            let id = CapabilityId::new(capability);
            host.register(
                Box::new(ReplayStub { id: id.clone() }),
                CapabilityDescriptor {
                    id: id.clone(),
                    operations,
                },
            )
            .map_err(|error| error.to_string())?;
            host.grant(CapabilityGrant {
                capability: id,
                permissions,
            })
            .map_err(|error| error.to_string())?;
        }
        host.install_replay(trace.effects.clone());
    }

    let mut engine = Engine::new(Config::default()).map_err(|error| error.to_string())?;
    for import in &module.imports {
        let ImportDesc::Function(type_index) = &import.desc else {
            return Err(format!(
                "the module imports {}.{} as a {}, which replay cannot provide",
                import.module,
                import.name,
                import_kind(&import.desc)
            ));
        };
        let function_type = module
            .types
            .get(*type_index as usize)
            .cloned()
            .ok_or_else(|| format!("import {}.{} has no type", import.module, import.name))?;
        // The operation must equal the recorded one, permission included, or the replay refuses
        // it. Take it from the trace when the trace has it.
        let operation = trace
            .effects
            .iter()
            .find(|effect| {
                effect.capability.as_str() == import.module
                    && effect.operation.as_str() == import.name
            })
            .map(|effect| effect.operation.clone())
            .unwrap_or_else(|| Operation::execute(import.name.clone()));
        engine.linker_mut().define_function(
            &import.module,
            &import.name,
            CapabilityHostFunction::new(
                Arc::clone(&host),
                CapabilityId::new(import.module.clone()),
                operation,
                function_type,
            ),
        );
    }

    let mut instance = engine
        .instantiate_bytes(bytes)
        .map_err(|error| error.to_string())?;
    let result = instance
        .call(&trace.export, trace.args.clone())
        .map_err(|error| format!("replay failed: {error}"))?;

    if let Some(expected) = &trace.result {
        if &result != expected {
            let shown = |values: &[Value]| {
                values
                    .iter()
                    .map(format_value)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(format!(
                "the replay returned [{}], but the trace recorded [{}]",
                shown(&result),
                shown(expected)
            ));
        }
    }
    let remaining = host
        .lock()
        .map_err(|_| "the replay host is poisoned".to_owned())?
        .replay_remaining();
    if remaining > 0 {
        return Err(format!(
            "the replay made fewer host calls than the trace recorded: {remaining} recorded effects were not used"
        ));
    }
    Ok(result)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
