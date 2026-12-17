// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Runs the vendored WebAssembly Core spec test suite: `module`, `invoke`,
//! `assert_return`, `assert_trap`, `assert_exhaustion`, and `register`
//! directives, executed through the real decode/validate/execute pipeline.
//!
//! `.wast` source is text, and the vendored Core suite is written almost
//! entirely in the text format rather than `(module binary ...)`. Parsing and
//! encoding that text to bytes is delegated to the upstream `wast` crate (part
//! of `bytecodealliance/wasm-tools`) -- used *only* to turn s-expressions into
//! bytes. Everything the bytes are then run through -- decode, validate,
//! instantiate, call -- is tpt-wasm's own code, unchanged from the binary-format
//! suite in `binary_format.rs`. That division keeps the thing actually under
//! test (this project's decoder, validator, and interpreter) independent of the
//! text encoder: a bug in `wast`'s encoder would produce a binary module that
//! is not what the test source describes, and would surface as a spurious
//! decode/validate/value mismatch here rather than being silently absorbed by a
//! second, self-written implementation of the format.
//!
//! Directives this harness does not drive to completion -- `assert_malformed`,
//! `assert_invalid`, and the thread/component directives -- are reported as
//! [`CoreOutcome::Skipped`] rather than being silently ignored, so a suite's
//! coverage is visible in its case list. `assert_unlinkable` and
//! `assert_exception` are run: a link failure and an uncaught exception are the
//! outcomes they require.
//!
//! [`run_core_suite_with`] chooses the execution backend, so the same directives
//! can be run through `Micro` and through the compiled baseline. Everything
//! between the decoded bytes and the compared result is identical either way, so
//! a disagreement between the two is a disagreement about execution.
//!
//! Several Core suite modules import from `spectest`, the host module the
//! reference interpreter's own test runner supplies. Its print functions are
//! defined as no-ops, since what the suite checks about them is that a module
//! importing one links and runs, never what the call prints. Its memory, globals
//! and table are defined as the runner defines them.

use std::collections::HashMap;

use tpt_wasm_runtime::{Config, Engine, EngineMode, HostFunction, Instance, RuntimeError};
use tpt_wasm_types::{FunctionType, RefValue, ReferenceType, ResultType, Trap, Value, ValueType};

/// The `spectest` print functions, as `(name, parameter types)`.
///
/// The upstream `spectest` module defines these with exactly these signatures,
/// and a module that imports one is checked against the signature at link time,
/// so the parameter types are part of what is under test rather than a detail.
const SPECTEST_PRINTS: &[(&str, &[ValueType])] = &[
    ("print", &[]),
    ("print_i32", &[ValueType::I32]),
    ("print_i64", &[ValueType::I64]),
    ("print_f32", &[ValueType::F32]),
    ("print_f64", &[ValueType::F64]),
    ("print_i32_f32", &[ValueType::I32, ValueType::F32]),
    ("print_f64_f64", &[ValueType::F64, ValueType::F64]),
];

/// A `spectest` print function, which consumes its arguments and returns nothing.
struct SpectestPrint {
    parameters: &'static [ValueType],
}

impl HostFunction for SpectestPrint {
    fn function_type(&self) -> FunctionType {
        FunctionType {
            params: ResultType(self.parameters.to_vec()),
            results: ResultType(Vec::new()),
        }
    }

    fn call(&self, args: &[Value]) -> Result<Vec<Value>, String> {
        // Nothing is printed. The suite's assertions are on what the *module*
        // does around the call, and a print has no observable effect on either
        // backend, so a faithful no-op is also the only way the two backends can
        // be compared against each other.
        debug_assert_eq!(args.len(), self.parameters.len());
        Ok(Vec::new())
    }
}

/// Install the `spectest` functions a suite module may import.
///
/// Returns an error rather than panicking because a missing `spectest` import
/// would otherwise be reported as a link failure and read as an engine bug.
fn define_spectest(engine: &mut Engine) -> Result<(), String> {
    for (name, parameters) in SPECTEST_PRINTS {
        engine
            .linker_mut()
            .define_function("spectest", *name, SpectestPrint { parameters });
    }
    // The reference runner's `spectest.memory`: one page, with a maximum of two, exported as `memory`.
    // It is exported from a module of its own, so the memory is shared with any module that imports it.
    let holder = engine
        .instantiate_bytes(SPECTEST_MEMORY)
        .map_err(|error| error.to_string())?;
    engine
        .linker_mut()
        .define_export("spectest", "memory", &holder, "memory")
        .map_err(|error| error.to_string())?;
    // The runner's four immutable globals: `global_i32` and `global_i64` are 666, and `global_f32` and
    // `global_f64` are 666.6, each exported under its own name from one module.
    let globals = engine
        .instantiate_bytes(SPECTEST_GLOBALS)
        .map_err(|error| error.to_string())?;
    for name in ["global_i32", "global_i64", "global_f32", "global_f64"] {
        engine
            .linker_mut()
            .define_export("spectest", name, &globals, name)
            .map_err(|error| error.to_string())?;
    }
    // The runner's `funcref` table, from ten to twenty elements, exported as `table`.
    let table = engine
        .instantiate_bytes(SPECTEST_TABLE)
        .map_err(|error| error.to_string())?;
    engine
        .linker_mut()
        .define_export("spectest", "table", &table, "table")
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// A module that exports one `funcref` table of ten elements, with a maximum of twenty, as `table`.
const SPECTEST_TABLE: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
    0x04, 0x05, 0x01, 0x70, 0x01, 0x0a, 0x14, // table section: funcref, min 10, max 20
    0x07, 0x09, 0x01, 0x05, b't', b'a', b'b', b'l', b'e', 0x01, 0x00, // export "table"
];

/// A module that exports the runner's four immutable globals: `global_i32` and `global_i64` are 666,
/// `global_f32` is 666.6 and `global_f64` is 666.6, as their IEEE bit patterns.
const SPECTEST_GLOBALS: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
    0x06, 0x21, 0x04, // global section: four globals
    0x7f, 0x00, 0x41, 0x9a, 0x05, 0x0b, // i32 = 666
    0x7e, 0x00, 0x42, 0x9a, 0x05, 0x0b, // i64 = 666
    0x7d, 0x00, 0x43, 0x66, 0xa6, 0x26, 0x44, 0x0b, // f32 = 666.6
    0x7c, 0x00, 0x44, 0xcd, 0xcc, 0xcc, 0xcc, 0xcc, 0xd4, 0x84, 0x40, 0x0b, // f64 = 666.6
    0x07, 0x35, 0x04, // export section: four exports
    0x0a, b'g', b'l', b'o', b'b', b'a', b'l', b'_', b'i', b'3', b'2', 0x03, 0x00, 0x0a, b'g', b'l',
    b'o', b'b', b'a', b'l', b'_', b'i', b'6', b'4', 0x03, 0x01, 0x0a, b'g', b'l', b'o', b'b', b'a',
    b'l', b'_', b'f', b'3', b'2', 0x03, 0x02, 0x0a, b'g', b'l', b'o', b'b', b'a', b'l', b'_', b'f',
    b'6', b'4', 0x03, 0x03,
];

/// A module that exports one memory of one page, maximum two, as `memory`, and nothing else.
const SPECTEST_MEMORY: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
    0x05, 0x04, 0x01, 0x01, 0x01, 0x02, // memory section: one memory, min 1, max 2
    0x07, 0x0a, 0x01, 0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00, // export "memory"
];

use wast::core::{AbstractHeapType, HeapType, NanPattern, WastArgCore, WastRetCore};
use wast::parser::ParseBuffer;
use wast::token::{F32, F64};
use wast::{Wast, WastArg, WastDirective, WastExecute, WastRet};

/// What running one directive against the real pipeline produced.
#[derive(Debug, Clone, PartialEq)]
pub enum CoreOutcome {
    /// A module decoded, validated, and instantiated (running its start
    /// function, if any).
    Instantiated,
    /// An `invoke` or `assert_return` executed and produced the expected
    /// values (a bare `invoke` only requires executing without trapping).
    Returned,
    /// An `assert_trap` / `assert_exhaustion` invocation trapped, as required.
    Trapped,
    /// An `assert_exception` invocation ended with an uncaught exception, as required.
    Thrown,
    /// An `assert_unlinkable` module was refused at link time, as required.
    Unlinked,
    /// This harness does not run this directive.
    Skipped(&'static str),
    /// The directive ran, but not the way it was supposed to.
    Failed(String),
}

/// One directive, with the line it starts on and its outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct CoreCase {
    pub line: usize,
    pub directive: &'static str,
    pub outcome: CoreOutcome,
}

/// Parse and run every directive in a Core suite `.wast` source, in file order,
/// on the `Micro` backend.
///
/// Use [`run_core_suite_with`] to choose a different one; the two differ only in
/// which backend executes the decoded bytes.
pub fn run_core_suite(source: &str) -> Result<Vec<CoreCase>, String> {
    run_core_suite_with(source, EngineMode::Micro)
}

/// Parse and run every directive in a Core suite `.wast` source, in file order,
/// on the given backend.
///
/// The backend only decides how the decoded bytes are executed. Parsing the text,
/// instantiating, and comparing the returned values against upstream's patterns
/// are the same code either way, so a directive that passes on one backend and
/// fails on the other is a difference in execution, not in the harness.
pub fn run_core_suite_with(source: &str, mode: EngineMode) -> Result<Vec<CoreCase>, String> {
    let buf = ParseBuffer::new(source).map_err(|error| error.to_string())?;
    let wast: Wast = wast::parser::parse(&buf).map_err(|error| error.to_string())?;

    let mut config = Config {
        engine_mode: mode,
        ..Config::default()
    };
    // The exception-handling proposal is on for the Core suite: its tags and `try_table` are run by
    // the interpreter, and the compiled tiers refuse them per function.
    config.features.exception_handling = true;
    config.features.tail_call = true;
    let mut engine = Engine::new(config).map_err(|error| error.to_string())?;
    // Installed before any directive runs, so a module's very first `spectest`
    // import links the way the reference interpreter's runner provides it.
    define_spectest(&mut engine)?;
    let mut runner = Runner {
        engine,
        modules: Vec::new(),
        named: HashMap::new(),
        current: None,
    };

    let mut cases = Vec::new();
    for directive in wast.directives {
        let (line, _) = directive.span().linecol_in(source);
        let (directive_name, outcome) = runner.run(directive);
        cases.push(CoreCase {
            line: line + 1,
            directive: directive_name,
            outcome,
        });
    }
    Ok(cases)
}

/// A call that did not produce the requested values.
enum ExecFailure {
    /// The call trapped.
    Trap(Trap),
    /// Anything else: a decode/validate/instantiate/link failure, an unknown
    /// export, an argument or result this harness does not convert, and so on.
    Other(String),
}

impl From<RuntimeError> for ExecFailure {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Trap(trap) => ExecFailure::Trap(trap),
            other => ExecFailure::Other(other.to_string()),
        }
    }
}

struct Runner {
    engine: Engine,
    /// Every module instantiated so far, in order.
    modules: Vec<Instance>,
    /// Every name a module has been given, either its own `$id` or a
    /// `register`ed import name, mapped to its index in `modules`.
    named: HashMap<String, usize>,
    /// The most recently instantiated module, which an unqualified `invoke`
    /// or `assert_return` targets.
    current: Option<usize>,
}

impl Runner {
    fn run(&mut self, directive: WastDirective<'_>) -> (&'static str, CoreOutcome) {
        match directive {
            WastDirective::Module(mut quote) => {
                let id = quote.name().map(|id| id.name().to_string());
                let outcome = match quote.encode() {
                    Err(error) => {
                        CoreOutcome::Failed(format!("could not encode module text: {error}"))
                    }
                    Ok(bytes) => match self.engine.instantiate_bytes(&bytes) {
                        Ok(instance) => {
                            let index = self.modules.len();
                            self.modules.push(instance);
                            self.current = Some(index);
                            if let Some(id) = id {
                                self.named.insert(id, index);
                            }
                            CoreOutcome::Instantiated
                        }
                        Err(error) => CoreOutcome::Failed(format!("instantiation failed: {error}")),
                    },
                };
                ("module", outcome)
            }
            WastDirective::Invoke(invoke) => {
                let module = invoke.module.map(|id| id.name().to_string());
                let outcome = match self.invoke(module.as_deref(), invoke.name, &invoke.args) {
                    Ok(_) => CoreOutcome::Returned,
                    Err(ExecFailure::Trap(trap)) => {
                        CoreOutcome::Failed(format!("invoke trapped: {trap}"))
                    }
                    Err(ExecFailure::Other(reason)) => CoreOutcome::Failed(reason),
                };
                ("invoke", outcome)
            }
            WastDirective::AssertReturn { exec, results, .. } => {
                let outcome = match self.execute(exec) {
                    Ok(actual) => match check_results(&actual, &results) {
                        Ok(()) => CoreOutcome::Returned,
                        Err(reason) => CoreOutcome::Failed(reason),
                    },
                    Err(ExecFailure::Trap(trap)) => {
                        CoreOutcome::Failed(format!("expected a return, got a trap: {trap}"))
                    }
                    Err(ExecFailure::Other(reason)) => CoreOutcome::Failed(reason),
                };
                ("assert_return", outcome)
            }
            WastDirective::AssertTrap { exec, .. } => {
                let outcome = match self.execute(exec) {
                    Ok(values) => {
                        CoreOutcome::Failed(format!("expected a trap, got a return: {values:?}"))
                    }
                    Err(ExecFailure::Trap(_)) => CoreOutcome::Trapped,
                    Err(ExecFailure::Other(reason)) => CoreOutcome::Failed(reason),
                };
                ("assert_trap", outcome)
            }
            WastDirective::AssertExhaustion { call, .. } => {
                let module = call.module.map(|id| id.name().to_string());
                let outcome = match self.invoke(module.as_deref(), call.name, &call.args) {
                    Ok(values) => CoreOutcome::Failed(format!(
                        "expected exhaustion, got a return: {values:?}"
                    )),
                    Err(ExecFailure::Trap(_)) => CoreOutcome::Trapped,
                    Err(ExecFailure::Other(reason)) => CoreOutcome::Failed(reason),
                };
                ("assert_exhaustion", outcome)
            }
            WastDirective::Register { name, module, .. } => {
                let index = match module {
                    Some(id) => self.named.get(id.name()).copied(),
                    None => self.current,
                };
                let outcome = match index {
                    Some(index) => {
                        // Recording the name alone would leave a later module's
                        // import unresolved, because imports are resolved through
                        // the engine's `Linker` and nothing was put there. Wiring
                        // the instance's exports in is what makes `register` mean
                        // anything: the next module that imports `name` links
                        // against this one, sharing the same store memory, table,
                        // and globals rather than getting a copy.
                        let linked = self
                            .engine
                            .linker_mut()
                            .define_instance(name, &self.modules[index]);
                        if let Err(error) = linked {
                            CoreOutcome::Failed(format!("register failed: {error}"))
                        } else {
                            self.named.insert(name.to_string(), index);
                            CoreOutcome::Instantiated
                        }
                    }
                    None => CoreOutcome::Failed("register: no module to register".to_string()),
                };
                ("register", outcome)
            }
            WastDirective::ModuleDefinition(_) => (
                "module_definition",
                CoreOutcome::Skipped("module_definition"),
            ),
            WastDirective::ModuleInstance { .. } => {
                ("module_instance", CoreOutcome::Skipped("module_instance"))
            }
            WastDirective::AssertMalformed { .. } => (
                "assert_malformed",
                CoreOutcome::Skipped("text-format parse-failure checks are not run here"),
            ),
            WastDirective::AssertMalformedCustom { .. } => (
                "assert_malformed_custom",
                CoreOutcome::Skipped("assert_malformed_custom"),
            ),
            WastDirective::AssertInvalid { .. } => {
                ("assert_invalid", CoreOutcome::Skipped("assert_invalid"))
            }
            WastDirective::AssertInvalidCustom { .. } => (
                "assert_invalid_custom",
                CoreOutcome::Skipped("assert_invalid_custom"),
            ),
            WastDirective::AssertUnlinkable { mut module, .. } => {
                let outcome = match module.encode() {
                    Err(error) => {
                        CoreOutcome::Failed(format!("could not encode module text: {error}"))
                    }
                    Ok(bytes) => match self.engine.instantiate_bytes(&bytes) {
                        Err(
                            RuntimeError::MissingImport { .. }
                            | RuntimeError::IncompatibleImport { .. }
                            | RuntimeError::TypeMismatch { .. },
                        ) => CoreOutcome::Unlinked,
                        Err(error) => {
                            CoreOutcome::Failed(format!("expected a link failure, got: {error}"))
                        }
                        Ok(_) => {
                            CoreOutcome::Failed("expected a link failure, got a module".into())
                        }
                    },
                };
                ("assert_unlinkable", outcome)
            }
            WastDirective::AssertException { exec, .. } => {
                let outcome = match self.execute(exec) {
                    Ok(values) => CoreOutcome::Failed(format!(
                        "expected an exception, got a return: {values:?}"
                    )),
                    Err(ExecFailure::Trap(Trap::UncaughtException)) => CoreOutcome::Thrown,
                    Err(ExecFailure::Trap(trap)) => {
                        CoreOutcome::Failed(format!("expected an exception, got a trap: {trap}"))
                    }
                    Err(ExecFailure::Other(reason)) => CoreOutcome::Failed(reason),
                };
                ("assert_exception", outcome)
            }
            WastDirective::AssertSuspension { .. } => (
                "assert_suspension",
                CoreOutcome::Skipped("assert_suspension"),
            ),
            WastDirective::Thread(_) => ("thread", CoreOutcome::Skipped("thread")),
            WastDirective::Wait { .. } => ("wait", CoreOutcome::Skipped("wait")),
        }
    }

    fn resolve(&mut self, module: Option<&str>) -> Result<&mut Instance, ExecFailure> {
        let index = match module {
            Some(name) => self
                .named
                .get(name)
                .copied()
                .ok_or_else(|| ExecFailure::Other(format!("unknown module ${name}")))?,
            None => self
                .current
                .ok_or_else(|| ExecFailure::Other("no module has been instantiated yet".into()))?,
        };
        self.modules
            .get_mut(index)
            .ok_or_else(|| ExecFailure::Other("module index out of range".into()))
    }

    fn invoke(
        &mut self,
        module: Option<&str>,
        name: &str,
        args: &[WastArg<'_>],
    ) -> Result<Vec<Value>, ExecFailure> {
        let values = to_values(args).map_err(ExecFailure::Other)?;
        let instance = self.resolve(module)?;
        instance.call(name, values).map_err(ExecFailure::from)
    }

    fn execute(&mut self, exec: WastExecute<'_>) -> Result<Vec<Value>, ExecFailure> {
        match exec {
            WastExecute::Invoke(invoke) => {
                let module = invoke.module.map(|id| id.name().to_string());
                self.invoke(module.as_deref(), invoke.name, &invoke.args)
            }
            WastExecute::Wat(mut quote) => {
                // A module written inline inside an `assert_trap` or
                // `assert_return`, rather than as its own `module` directive. It
                // still has to be encoded and instantiated for real, because
                // what the directive asserts is a property of *instantiating*
                // it: for `assert_trap` it is that the start function traps.
                // The instance is kept as the current one so a following
                // directive can address it, matching how a `module` directive
                // behaves.
                let bytes = quote
                    .encode()
                    .map_err(|error| ExecFailure::Other(format!("could not encode: {error}")))?;
                // `?` rather than a `map_err` to a string, so that a start
                // function that *traps* stays classified as a trap: the whole
                // point of `(assert_trap (module ... (start $t)) ...)` is that
                // the trap happens during instantiation, and flattening it into
                // a message would make the directive report a link failure.
                let instance = self.engine.instantiate_bytes(&bytes)?;
                let index = self.modules.len();
                self.modules.push(instance);
                self.current = Some(index);
                Ok(Vec::new())
            }
            WastExecute::Get { global, module, .. } => {
                let module = module.map(|id| id.name().to_string());
                let instance = self.resolve(module.as_deref())?;
                // Reading the store's copy rather than the module's declaration:
                // a `global.set` that has already run is part of the value, and
                // `exports.wast` checks exactly that a later module sees the
                // earlier one's writes.
                let value = instance
                    .global(global)
                    .map_err(|error| ExecFailure::Other(error.to_string()))?;
                Ok(vec![value])
            }
        }
    }
}

fn to_values(args: &[WastArg<'_>]) -> Result<Vec<Value>, String> {
    args.iter().map(to_value).collect()
}

fn to_value(arg: &WastArg<'_>) -> Result<Value, String> {
    let WastArg::Core(core) = arg else {
        return Err("component-model arguments are not supported".to_string());
    };
    match core {
        WastArgCore::I32(value) => Ok(Value::I32(*value)),
        WastArgCore::I64(value) => Ok(Value::I64(*value)),
        WastArgCore::F32(value) => Ok(Value::F32(value.bits)),
        WastArgCore::F64(value) => Ok(Value::F64(value.bits)),
        WastArgCore::RefNull(heap) => Ok(Value::Ref(RefValue::Null(reference_type(heap)?))),
        WastArgCore::RefExtern(value) => Ok(Value::Ref(RefValue::ExternRef(u64::from(*value)))),
        other => Err(format!("unsupported argument value: {other:?}")),
    }
}

fn check_results(actual: &[Value], expected: &[WastRet<'_>]) -> Result<(), String> {
    if actual.len() != expected.len() {
        return Err(format!(
            "expected {} result value(s), got {}: {actual:?}",
            expected.len(),
            actual.len()
        ));
    }
    for (index, (value, ret)) in actual.iter().zip(expected).enumerate() {
        let WastRet::Core(core_ret) = ret else {
            return Err(format!(
                "result {index}: component-model values are not supported"
            ));
        };
        check_one(value, core_ret).map_err(|reason| format!("result {index}: {reason}"))?;
    }
    Ok(())
}

fn check_one(value: &Value, expected: &WastRetCore<'_>) -> Result<(), String> {
    match expected {
        WastRetCore::I32(want) => match value {
            Value::I32(got) if got == want => Ok(()),
            _ => Err(format!("expected i32.const {want}, got {value:?}")),
        },
        WastRetCore::I64(want) => match value {
            Value::I64(got) if got == want => Ok(()),
            _ => Err(format!("expected i64.const {want}, got {value:?}")),
        },
        WastRetCore::F32(pattern) => match value {
            Value::F32(bits) => check_f32(*bits, pattern),
            _ => Err(format!("expected an f32 result, got {value:?}")),
        },
        WastRetCore::F64(pattern) => match value {
            Value::F64(bits) => check_f64(*bits, pattern),
            _ => Err(format!("expected an f64 result, got {value:?}")),
        },
        WastRetCore::RefNull(heap) => match (value, heap) {
            (Value::Ref(RefValue::Null(actual)), Some(heap)) => {
                let want = reference_type(heap).map_err(|reason| reason.to_string())?;
                if *actual == want {
                    Ok(())
                } else {
                    Err(format!("expected a null {want:?}, got {value:?}"))
                }
            }
            (Value::Ref(RefValue::Null(_)), None) => Ok(()),
            _ => Err(format!("expected a null reference, got {value:?}")),
        },
        WastRetCore::RefExtern(expected) => match (value, expected) {
            (Value::Ref(RefValue::ExternRef(got)), Some(want)) if *got == u64::from(*want) => {
                Ok(())
            }
            (Value::Ref(RefValue::ExternRef(_)), None) => Ok(()),
            _ => Err(format!("expected an extern reference, got {value:?}")),
        },
        WastRetCore::RefFunc(None) => match value {
            Value::Ref(RefValue::FuncRef(_)) => Ok(()),
            _ => Err(format!("expected a non-null funcref, got {value:?}")),
        },
        WastRetCore::Either(alternatives) => {
            for alternative in alternatives {
                if check_one(value, alternative).is_ok() {
                    return Ok(());
                }
            }
            Err(format!(
                "{value:?} matched none of the {} accepted alternatives",
                alternatives.len()
            ))
        }
        other => Err(format!("unsupported expected result: {other:?}")),
    }
}

/// The reference type a heap type names. Only the two abstract heap types of the
/// reference-types proposal are supported here.
fn reference_type(heap: &HeapType<'_>) -> Result<ReferenceType, String> {
    match heap {
        HeapType::Abstract {
            ty: AbstractHeapType::Func,
            ..
        } => Ok(ReferenceType::FuncRef),
        HeapType::Abstract {
            ty: AbstractHeapType::Extern,
            ..
        } => Ok(ReferenceType::ExternRef),
        other => Err(format!("unsupported heap type: {other:?}")),
    }
}

/// f32 bit-pattern checks per the spec's three result forms: an exact value
/// (including signed zero and any NaN payload), a canonical NaN (either sign,
/// the single canonical quiet payload), or an arithmetic NaN (either sign, the
/// quiet bit set, any other payload bit unspecified).
fn check_f32(bits: u32, pattern: &NanPattern<F32>) -> Result<(), String> {
    const QUIET_BIT_32: u32 = 0x0040_0000;
    const MANTISSA_32: u32 = 0x007f_ffff;
    const EXPONENT_32: u32 = 0x7f80_0000;
    const CANONICAL_NAN_32: u32 = 0x7fc0_0000;

    match pattern {
        NanPattern::CanonicalNan => {
            if bits & 0x7fff_ffff == CANONICAL_NAN_32 {
                Ok(())
            } else {
                Err(format!("expected a canonical NaN, got {bits:#010x}"))
            }
        }
        NanPattern::ArithmeticNan => {
            let is_nan = bits & EXPONENT_32 == EXPONENT_32 && bits & MANTISSA_32 != 0;
            if is_nan && bits & QUIET_BIT_32 != 0 {
                Ok(())
            } else {
                Err(format!("expected an arithmetic NaN, got {bits:#010x}"))
            }
        }
        NanPattern::Value(expected) => {
            if bits == expected.bits {
                Ok(())
            } else {
                Err(format!(
                    "expected {:#010x}, got {bits:#010x}",
                    expected.bits
                ))
            }
        }
    }
}

/// The f64 counterpart of [`check_f32`], with the equivalent 64-bit masks.
fn check_f64(bits: u64, pattern: &NanPattern<F64>) -> Result<(), String> {
    const QUIET_BIT_64: u64 = 0x0008_0000_0000_0000;
    const MANTISSA_64: u64 = 0x000f_ffff_ffff_ffff;
    const EXPONENT_64: u64 = 0x7ff0_0000_0000_0000;
    const CANONICAL_NAN_64: u64 = 0x7ff8_0000_0000_0000;

    match pattern {
        NanPattern::CanonicalNan => {
            if bits & 0x7fff_ffff_ffff_ffff == CANONICAL_NAN_64 {
                Ok(())
            } else {
                Err(format!("expected a canonical NaN, got {bits:#018x}"))
            }
        }
        NanPattern::ArithmeticNan => {
            let is_nan = bits & EXPONENT_64 == EXPONENT_64 && bits & MANTISSA_64 != 0;
            if is_nan && bits & QUIET_BIT_64 != 0 {
                Ok(())
            } else {
                Err(format!("expected an arithmetic NaN, got {bits:#018x}"))
            }
        }
        NanPattern::Value(expected) => {
            if bits == expected.bits {
                Ok(())
            } else {
                Err(format!(
                    "expected {:#018x}, got {bits:#018x}",
                    expected.bits
                ))
            }
        }
    }
}
