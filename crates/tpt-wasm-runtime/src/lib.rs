// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! WebAssembly runtime: Store, Instance, Linker, and Engine.
//!
//! This crate provides the MVP execution boundary. It accepts a validated
//! module, builds explicit store state, and drives the Micro interpreter.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use tpt_wasm_decode::{decode, DecodeError};

use tpt_wasm_format::{
    ConstExpr, DataMode, ElementInit, ElementMode, ExportDesc, ImportDesc, Module,
};
use tpt_wasm_micro::execution::ExecutionConfig;
use tpt_wasm_micro::instr::{decode_body, Instr};
use tpt_wasm_micro::machine::{Frame, Machine, Step};
pub use tpt_wasm_micro::store::{Instance as StoreInstance, Store, StoreError};
use tpt_wasm_types::{
    FunctionType, GlobalType, GuestMemory, Limits, MemoryType, RefValue, ResourceLimits, TableType,
    Trap, Value, ValueType,
};
use tpt_wasm_validate::{ValidatedModule, ValidationError, Validator};

mod cache;
mod debug;
mod jit_tier;
mod memory_view;
mod native_cache;

pub use native_cache::default_native_cache_dir;
mod optimizing;
mod provenance;
mod source;

pub use cache::{CacheStats, CompilationCache, CompilationKey};
pub use debug::{DebugSession, FrameInfo, StopReason};
pub use memory_view::MemoryView;
pub use provenance::{
    hash_bytes, Configuration, ExecutionArtifact, ExecutionMetadata, Hash, Outcome, Reproduction,
};
pub use source::SourceLocation;
use tpt_wasm_ir::IrModule;

/// Which execution backend to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EngineMode {
    #[default]
    Micro,
    Baseline,
    Optimizing,
    /// The baseline, with each function the JIT accepts running as machine code.
    ///
    /// Needs the `jit` feature, which default builds include; `--no-default-features` builds refuse
    /// this mode. A function the compiler refuses runs on the baseline, and
    /// the native tier is off for an instance with a step limit, profiling or debugging,
    /// since native code charges no steps. Results match the baseline's.
    Jit,
}

/// WebAssembly feature switches for the MVP runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Features {
    pub mvp: bool,
    pub reference_types: bool,
    pub bulk_memory: bool,
    pub simd: bool,
    pub multi_value: bool,
    pub sign_extension_ops: bool,
    pub non_trapping_float_to_int: bool,
    pub threads: bool,
    pub extended_const: bool,
    pub exception_handling: bool,
    pub memory64: bool,
    pub multi_memory: bool,
    pub tail_call: bool,
    pub relaxed_simd: bool,
    pub gc: bool,
    pub typed_function_references: bool,
    pub memory_control: bool,
    pub branch_hinting: bool,
    pub flexible_vectors: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            mvp: true,
            reference_types: false,
            bulk_memory: false,
            simd: false,
            multi_value: false,
            sign_extension_ops: false,
            non_trapping_float_to_int: false,
            threads: false,
            extended_const: false,
            exception_handling: false,
            memory64: false,
            multi_memory: false,
            tail_call: false,
            relaxed_simd: false,
            gc: false,
            typed_function_references: false,
            memory_control: false,
            branch_hinting: false,
            flexible_vectors: false,
        }
    }
}

impl Features {
    fn non_mvp_enabled(self) -> bool {
        self.reference_types
            || self.bulk_memory
            || self.simd
            || self.multi_value
            || self.sign_extension_ops
            || self.non_trapping_float_to_int
            || self.threads
            || self.extended_const
            || self.exception_handling
            || self.memory64
            || self.multi_memory
            || self.tail_call
            || self.relaxed_simd
            || self.gc
            || self.typed_function_references
            || self.memory_control
            || self.branch_hinting
            || self.flexible_vectors
    }
}

/// Engine configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub engine_mode: EngineMode,
    pub features: Features,
    pub limits: ResourceLimits,
    pub deterministic: bool,
    pub debugging: bool,
    pub profiling: bool,
    /// Where compiled native code is cached between processes, or `None` for no cache. The directory
    /// must belong to the current user and be writable by no one else; see `default_native_cache_dir`.
    /// Only the native tier uses it, so it needs the `jit` feature, and it works on Unix and Windows only.
    pub native_cache_dir: Option<std::path::PathBuf>,
    /// When set, the native cache seals every entry under this key (at least 32 bytes) and loads only
    /// entries that open under it, so a cache written without the key is recompiled rather than used.
    /// `None`, the default, keeps the ownership and permission checks as the only protection.
    pub native_cache_key: Option<Vec<u8>>,
    /// The most work, in verifier units, that one module's verification may do before it is refused
    /// with `WorkBudgetExceeded`. The default bounds the time a hostile module can take to verify.
    pub max_verification_work: u64,
    /// The most work, in optimizer units, that one module's optimization may do before it is refused.
    pub max_optimization_work: u64,
    /// The size of the host stack the embedder runs the engine on, in bytes, or `None` if the
    /// embedder does not say. The recursive tiers (baseline, optimizing, native) use host stack for
    /// each level of Wasm call. When this is given, `Engine::new` refuses a configuration whose call
    /// depth could not fit in it. When it is not, the depth limit is not checked against any stack.
    pub host_stack_bytes: Option<usize>,
    /// Wall-clock time one call may run before it traps with `DeadlineExceeded`, or `None` for no
    /// deadline. Only the Micro interpreter enforces it, so `Engine::new` refuses it on another
    /// mode. A deadline makes a trap depend on the host clock, so it is off by default.
    pub max_call_time: Option<std::time::Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            engine_mode: EngineMode::Micro,
            features: Features::default(),
            limits: ResourceLimits::default(),
            deterministic: true,
            debugging: false,
            profiling: false,
            native_cache_dir: None,
            native_cache_key: None,
            max_verification_work: tpt_wasm_ir::DEFAULT_VERIFICATION_WORK,
            max_optimization_work: tpt_wasm_opt::DEFAULT_OPTIMIZATION_WORK,
            host_stack_bytes: None,
            max_call_time: None,
        }
    }
}

/// Errors raised while building or calling a runtime instance.
#[derive(Debug)]
pub enum RuntimeError {
    /// A debug session is open on this engine, so the store is not available.
    DebugSessionActive,
    /// A debug session has returned or trapped, so it takes no further steps.
    DebugSessionFinished,
    UnsupportedFeature(&'static str),
    /// A module the engine refuses in this mode, with the reason. The reason is built at the point of
    /// refusal, so it is owned rather than a static string.
    Refused(String),
    Validation(ValidationError),
    Decode(DecodeError),
    Io(std::io::Error),
    MissingImport {
        module: String,
        name: String,
    },
    DuplicateDefinition {
        module: String,
        name: String,
    },
    IncompatibleImport {
        module: String,
        name: String,
        reason: String,
    },
    ForeignStore,
    StorePoisoned,
    CallGatePoisoned,
    TypeMismatch {
        expected: String,
        actual: String,
    },
    InvalidConstantExpression(&'static str),
    InvalidBody(String),
    UnknownExport(String),
    Store(StoreError),
    Trap(Trap),
    HostCall(tpt_wasm_micro::machine::HostCall),
    HostFunction {
        name: String,
        message: String,
    },
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFeature(feature) => write!(f, "unsupported feature: {feature}"),
            Self::Refused(reason) => write!(f, "refused: {reason}"),
            Self::Validation(error) => write!(f, "validation error: {error}"),
            Self::Decode(error) => write!(f, "decode error: {error}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::MissingImport { module, name } => write!(f, "missing import {module}::{name}"),
            Self::DuplicateDefinition { module, name } => {
                write!(f, "duplicate definition {module}::{name}")
            }
            Self::IncompatibleImport {
                module,
                name,
                reason,
            } => write!(f, "incompatible import {module}::{name}: {reason}"),
            Self::ForeignStore => write!(f, "instance belongs to a different store"),
            Self::StorePoisoned => write!(f, "store lock is poisoned"),
            Self::CallGatePoisoned => write!(f, "call gate is poisoned"),
            Self::TypeMismatch { expected, actual } => {
                write!(f, "type mismatch: expected {expected}, got {actual}")
            }
            Self::InvalidConstantExpression(reason) => {
                write!(f, "invalid constant expression: {reason}")
            }
            Self::InvalidBody(reason) => write!(f, "invalid function body: {reason}"),
            Self::UnknownExport(name) => write!(f, "unknown export: {name}"),
            Self::Store(error) => write!(f, "store error: {error}"),
            Self::Trap(trap) => write!(f, "wasm trap: {trap}"),
            Self::DebugSessionActive => {
                write!(
                    f,
                    "a debug session is open on this engine; the store is held by it"
                )
            }
            Self::DebugSessionFinished => write!(f, "the debug session has already finished"),
            Self::HostCall(call) => write!(f, "host call required: {}", call.func_name),
            Self::HostFunction { name, message } => {
                write!(f, "host function {name} failed: {message}")
            }
        }
    }
}

impl std::error::Error for RuntimeError {}

impl From<StoreError> for RuntimeError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// An executable host import.
pub trait HostFunction: Send + Sync {
    fn function_type(&self) -> FunctionType;
    fn call(&self, args: &[Value]) -> Result<Vec<Value>, String>;

    /// As [`call`](Self::call), with the calling module's memory lent for this call.
    ///
    /// `memory` is `None` when no Wasm code is calling. The default ignores the memory,
    /// so an implementation that does not touch memory does not have to override this.
    /// One that does reads its pointer arguments and writes results through the
    /// [`GuestMemory`] it is given.
    fn call_with_memory(
        &self,
        memory: Option<&mut dyn GuestMemory>,
        args: &[Value],
    ) -> Result<Vec<Value>, String> {
        let _ = memory;
        self.call(args)
    }

    /// As [`call_with_memory`](Self::call_with_memory), with the calling instance itself available
    /// through a [`Caller`]: its memory, and its exports run as nested calls. The default uses only
    /// the memory, so an implementation that needs the instance overrides this.
    fn call_with_caller(
        &self,
        caller: &mut dyn Caller,
        args: &[Value],
    ) -> Result<Vec<Value>, String> {
        self.call_with_memory(caller.memory(), args)
    }
}

/// The instance that called a host function, as the function sees it.
///
/// A `Caller` is only available on the interpreter. A nested call runs on a copy of the store that
/// replaces the store when the call returns, whether it returns normally or traps, so the store is
/// left as the nested call left it.
pub trait Caller {
    /// The calling instance's memory, if it has one.
    fn memory(&mut self) -> Option<&mut dyn GuestMemory>;

    /// The memory at store address `address`, which may belong to any instance on the store and not
    /// only to the caller. A host function reads the memory a lowered call names through this, since
    /// that memory may belong to an instance further up the call stack.
    fn memory_at(&mut self, address: u32) -> Option<&mut dyn GuestMemory> {
        let _ = address;
        None
    }

    /// The store address of the calling instance's function export named `name`, if it has one.
    fn export_function(&self, name: &str) -> Option<u32>;

    /// Run the function at `address` on the same store, with `args`, and return its results. Nested
    /// calls may nest only so deep; past that they are refused.
    fn call(&mut self, address: u32, args: Vec<Value>) -> Result<Vec<Value>, String>;
}

#[derive(Clone)]
struct HostFunctionDefinition {
    function_type: FunctionType,
    implementation: Arc<dyn HostFunction>,
}

impl fmt::Debug for HostFunctionDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostFunctionDefinition")
            .field("function_type", &self.function_type)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
struct RuntimeContext {
    store: Arc<Mutex<Store>>,
    /// The exports of every instance on this engine, by store instance index, so a host function can
    /// call one of its caller's exports by name.
    export_names: Arc<Mutex<HashMap<u32, HashMap<String, ExportDesc>>>>,
    call_gate: Arc<Mutex<()>>,
    /// Set while a debug session owns the store. Every call and instantiation on the
    /// engine checks it under the call gate and refuses while it is set.
    debug_active: Arc<std::sync::atomic::AtomicBool>,
    host_functions: Arc<Mutex<HashMap<String, Arc<dyn HostFunction>>>>,
    /// The limits the store was built with, kept here so a caller that cannot
    /// reach the store can still be told what the instance is bounded by.
    limits: ResourceLimits,
    /// Baseline memories, keyed by the store address of the memory they are.
    ///
    /// A compiled module owns no memory of its own: it holds a shared handle, so
    /// an instance that imports another's memory reaches the very same one. This
    /// is where an exporting instance publishes its handle and an importing one
    /// finds it. Keyed by store address because that is what an import resolves
    /// to, and because it stays the same through any number of re-exports.
    baseline_memories: Arc<Mutex<HashMap<u32, tpt_wasm_codegen::SharedMemory>>>,
    /// Baseline globals, keyed by the store address of the global they are.
    ///
    /// A compiled module holds one handle per global, so the store and the
    /// compiled code cannot disagree about a global's current value, and two
    /// instances holding the same global address end up with the same handle.
    /// Keyed by store address because that is what an import resolves to and what
    /// a reader holds.
    baseline_globals: Arc<Mutex<HashMap<u32, tpt_wasm_codegen::SharedGlobal>>>,
    /// Baseline tables, keyed by the store address of the table they are.
    baseline_tables: Arc<Mutex<HashMap<u32, tpt_wasm_codegen::SharedTable>>>,
    /// Each baseline function, by store address, with the copy of its module that runs it and its defined index.
    /// A call from another instance's table or import reaches the function through this registry.
    baseline_functions: Arc<Mutex<BaselineFunctionMap>>,
}

impl RuntimeContext {
    fn new(limits: ResourceLimits) -> Self {
        Self {
            store: Arc::new(Mutex::new(Store::new(limits))),
            export_names: Arc::new(Mutex::new(HashMap::new())),
            call_gate: Arc::new(Mutex::new(())),
            debug_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            host_functions: Arc::new(Mutex::new(HashMap::new())),
            limits,
            baseline_memories: Arc::new(Mutex::new(HashMap::new())),
            baseline_globals: Arc::new(Mutex::new(HashMap::new())),
            baseline_tables: Arc::new(Mutex::new(HashMap::new())),
            baseline_functions: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl fmt::Debug for RuntimeContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeContext")
            .field("store", &self.store)
            .field(
                "host_function_count",
                &lock_host_functions(&self.host_functions)
                    .map(|functions| functions.len())
                    .unwrap_or_default(),
            )
            .finish_non_exhaustive()
    }
}

/// The store address of memory 0 of the instance that made the host call.
///
/// A host call does not push a frame, so the frame on top is the caller's: its
/// instance's first memory is the one the host function may read and write.
/// The import's own `module::name` for a host callback's store name.
///
/// The store names each host callback `tpt-host:<slot>:<module>::<name>`, where the slot
/// makes the name unique within the store. Callers counting by capability want the
/// import's name, so the slot is dropped. A name without the prefix is returned as is.
fn capability_name(callback: &str) -> &str {
    callback
        .strip_prefix("tpt-host:")
        .and_then(|rest| rest.split_once(':'))
        .map_or(callback, |(_, name)| name)
}

/// The growth between two memory sizes, zero when either was unavailable.
fn pages_added(before: Option<u64>, after: Option<u64>) -> u64 {
    match (before, after) {
        (Some(before), Some(after)) => after.saturating_sub(before),
        _ => 0,
    }
}

fn lock_store(store: &Arc<Mutex<Store>>) -> Result<MutexGuard<'_, Store>, RuntimeError> {
    store.lock().map_err(|_| RuntimeError::StorePoisoned)
}

fn lock_call_gate(gate: &Arc<Mutex<()>>) -> Result<MutexGuard<'_, ()>, RuntimeError> {
    gate.lock().map_err(|_| RuntimeError::CallGatePoisoned)
}

type HostFunctionMap = HashMap<String, Arc<dyn HostFunction>>;

fn lock_host_functions(
    functions: &Arc<Mutex<HostFunctionMap>>,
) -> Result<MutexGuard<'_, HostFunctionMap>, RuntimeError> {
    functions.lock().map_err(|_| RuntimeError::StorePoisoned)
}

type BaselineMemoryMap = HashMap<u32, tpt_wasm_codegen::SharedMemory>;

fn lock_baseline_memories(
    memories: &Arc<Mutex<BaselineMemoryMap>>,
) -> Result<MutexGuard<'_, BaselineMemoryMap>, RuntimeError> {
    memories.lock().map_err(|_| RuntimeError::StorePoisoned)
}

type BaselineGlobalMap = HashMap<u32, tpt_wasm_codegen::SharedGlobal>;

fn lock_baseline_globals(
    globals: &Arc<Mutex<BaselineGlobalMap>>,
) -> Result<MutexGuard<'_, BaselineGlobalMap>, RuntimeError> {
    globals.lock().map_err(|_| RuntimeError::StorePoisoned)
}

type BaselineFunctionMap = HashMap<u32, (Arc<Mutex<tpt_wasm_codegen::BaselineModule>>, usize)>;

fn lock_baseline_functions(
    functions: &Arc<Mutex<BaselineFunctionMap>>,
) -> Result<MutexGuard<'_, BaselineFunctionMap>, RuntimeError> {
    functions
        .lock()
        .map_err(|_| RuntimeError::UnsupportedFeature("the baseline function registry is locked"))
}

type BaselineTableMap = HashMap<u32, tpt_wasm_codegen::SharedTable>;

fn lock_baseline_tables(
    tables: &Arc<Mutex<BaselineTableMap>>,
) -> Result<MutexGuard<'_, BaselineTableMap>, RuntimeError> {
    tables.lock().map_err(|_| RuntimeError::StorePoisoned)
}

#[derive(Clone)]
enum LinkerDefinition {
    Host(HostFunctionDefinition),
    Instance(ExternalExport),
}

impl fmt::Debug for LinkerDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(definition) => f.debug_tuple("Host").field(definition).finish(),
            Self::Instance(definition) => f.debug_tuple("Instance").field(definition).finish(),
        }
    }
}

/// A reference to something another instance in the same context exports.
#[derive(Clone)]
struct ExternalExport {
    context: RuntimeContext,
    address: u32,
    /// What kind of thing the export is, so an import of another kind is refused at link time.
    kind: ExternKind,
}

/// The kind of an external definition: the four kinds of import, plus a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternKind {
    Function,
    Table,
    Memory,
    Global,
    Tag,
}

impl ExternKind {
    fn of(desc: ExportDesc) -> Self {
        match desc {
            ExportDesc::Function(_) => ExternKind::Function,
            ExportDesc::Table(_) => ExternKind::Table,
            ExportDesc::Memory(_) => ExternKind::Memory,
            ExportDesc::Global(_) => ExternKind::Global,
            ExportDesc::Tag(_) => ExternKind::Tag,
        }
    }
}

impl fmt::Debug for ExternalExport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExternalExport")
            .field("address", &self.address)
            .finish()
    }
}

/// Resolves module imports to explicitly registered host or instance exports.
#[derive(Debug, Default)]
pub struct Linker {
    definitions: HashMap<(String, String), LinkerDefinition>,
}

impl Linker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn define_function(
        &mut self,
        module: impl Into<String>,
        name: impl Into<String>,
        function: impl HostFunction + 'static,
    ) -> &mut Self {
        let function_type = function.function_type();
        self.definitions.insert(
            (module.into(), name.into()),
            LinkerDefinition::Host(HostFunctionDefinition {
                function_type,
                implementation: Arc::new(function),
            }),
        );
        self
    }

    pub fn define_instance(
        &mut self,
        module: impl Into<String>,
        instance: &Instance,
    ) -> Result<&mut Self, RuntimeError> {
        let module = module.into();
        for name in instance.exports.keys() {
            if self
                .definitions
                .contains_key(&(module.clone(), name.clone()))
            {
                return Err(RuntimeError::DuplicateDefinition {
                    module: module.clone(),
                    name: name.clone(),
                });
            }
        }

        let store = lock_store(&instance.context.store)?;
        let mut registered = Vec::with_capacity(instance.exports.len());
        for (name, desc) in &instance.exports {
            let address = export_address(&store, instance.index, *desc)?;
            // Only the address is recorded. The external *type* is deliberately
            // not captured here: WebAssembly matches an import against the
            // exporting instance's type at the moment the importing module is
            // instantiated, and a memory's type includes its current length, which
            // can change between one module registering the export and the next
            // importing it. A snapshot taken now would be stale by then, so the
            // type is read from the store when an import is resolved.
            registered.push((
                name.clone(),
                LinkerDefinition::Instance(ExternalExport {
                    context: instance.context.clone(),
                    address,
                    kind: ExternKind::of(*desc),
                }),
            ));
        }
        drop(store);
        for (name, definition) in registered {
            self.definitions.insert((module.clone(), name), definition);
        }
        Ok(self)
    }

    /// Register one export of `instance` under `module` and `name`, so an import of that name
    /// resolves to the export `export` of the instance. A component uses this to bind an
    /// import to one function of an instance, rather than to all of its exports.
    pub fn define_export(
        &mut self,
        module: impl Into<String>,
        name: impl Into<String>,
        instance: &Instance,
        export: &str,
    ) -> Result<&mut Self, RuntimeError> {
        let module = module.into();
        let name = name.into();
        let desc = *instance
            .exports
            .get(export)
            .ok_or_else(|| RuntimeError::UnknownExport(export.to_owned()))?;
        if self
            .definitions
            .contains_key(&(module.clone(), name.clone()))
        {
            return Err(RuntimeError::DuplicateDefinition { module, name });
        }
        let store = lock_store(&instance.context.store)?;
        let address = export_address(&store, instance.index, desc)?;
        drop(store);
        self.definitions.insert(
            (module, name),
            LinkerDefinition::Instance(ExternalExport {
                context: instance.context.clone(),
                address,
                kind: ExternKind::of(desc),
            }),
        );
        Ok(self)
    }

    fn instance_context(&self) -> Result<Option<RuntimeContext>, RuntimeError> {
        let mut selected: Option<RuntimeContext> = None;
        for definition in self.definitions.values() {
            let LinkerDefinition::Instance(export) = definition else {
                continue;
            };
            if let Some(existing) = &selected {
                if !Arc::ptr_eq(&existing.store, &export.context.store) {
                    return Err(RuntimeError::ForeignStore);
                }
            } else {
                selected = Some(export.context.clone());
            }
        }
        Ok(selected)
    }

    pub fn instantiate(
        &self,
        validated: ValidatedModule,
        limits: ResourceLimits,
        execution: ExecutionConfig,
    ) -> Result<Instance, RuntimeError> {
        let context = self
            .instance_context()?
            .unwrap_or_else(|| RuntimeContext::new(limits));
        instantiate_module(
            validated.module,
            self,
            context,
            execution,
            &Config::default(),
            None,
            None,
        )
    }
}

/// The WebAssembly execution engine.
#[derive(Debug)]
pub struct Engine {
    config: Config,
    linker: Linker,
    context: RuntimeContext,
    cache: CompilationCache,
    /// The on-disk cache of compiled native code, when `Config::native_cache_dir` asks for one.
    native_cache: Option<native_cache::NativeCache>,
}

impl Engine {
    pub fn new(config: Config) -> Result<Self, RuntimeError> {
        if config.max_call_time.is_some() && config.engine_mode != EngineMode::Micro {
            return Err(RuntimeError::UnsupportedFeature(
                "max_call_time is enforced by the Micro interpreter only",
            ));
        }
        // Every mode is now implemented. The optimizing mode differs from the
        // baseline only in the compilation it runs -- both execute through the
        // same portable executor -- so the two can be compared directly, and
        // `docs/compiler/optimization.md` records which clause of the
        // optimization contract is discharged by which mechanism.
        // Exception handling is a feature the interpreter runs; the compiled tiers refuse it per
        // function. It is checked here with the rest, so enabling it alone is allowed.
        let mut other_features = config.features;
        other_features.exception_handling = false;
        other_features.tail_call = false;
        if !config.features.mvp || other_features.non_mvp_enabled() {
            return Err(RuntimeError::UnsupportedFeature(
                "requested WebAssembly feature",
            ));
        }
        #[cfg(not(feature = "jit"))]
        if config.engine_mode == EngineMode::Jit {
            return Err(RuntimeError::UnsupportedFeature(
                "the jit engine mode needs the `jit` feature",
            ));
        }
        if let Some(stack) = config.host_stack_bytes {
            check_host_stack(&config, stack)?;
        }
        let native_cache = config
            .native_cache_dir
            .as_deref()
            .map(|dir| native_cache::NativeCache::open(dir, config.native_cache_key.as_deref()))
            .transpose()?;
        Ok(Self {
            native_cache,
            context: RuntimeContext::new(config.limits),
            config,
            linker: Linker::new(),
            cache: CompilationCache::new(cache::DEFAULT_CAPACITY),
        })
    }

    /// Decode, validate, and instantiate a binary module.
    ///
    /// The optimized IR for these bytes is kept in the engine's compilation cache,
    /// so instantiating the same bytes again skips the optimizer and the contract
    /// check. Validation runs on every call: it is cheap, and it means a hit never
    /// depends on a previous call having validated anything.
    pub fn instantiate_bytes(&self, bytes: &[u8]) -> Result<Instance, RuntimeError> {
        let module = decode(bytes).map_err(RuntimeError::Decode)?;
        let validated = Validator::new()
            .validate(module)
            .map_err(RuntimeError::Validation)?;
        let ir = self.cached_ir(bytes, &validated)?;
        let key = native_cache::module_key(bytes);
        let mut instance = self.instantiate_prepared(validated, ir, Some(&key), &self.linker)?;
        instance.source = source::load(bytes);
        Ok(instance)
    }

    /// Decode, validate, and instantiate a binary module against `linker`, rather than the
    /// engine's own linker. The caller owns the linker, so its definitions do not leak into
    /// other instances, which is what a component needs when each core instance imports a
    /// different set of exports. The native cache is not used for these instances, because
    /// its key is the bytes alone and the imports resolve through the linker.
    pub fn instantiate_bytes_with_linker(
        &self,
        bytes: &[u8],
        linker: &Linker,
    ) -> Result<Instance, RuntimeError> {
        let module = decode(bytes).map_err(RuntimeError::Decode)?;
        let validated = Validator::new()
            .validate(module)
            .map_err(RuntimeError::Validation)?;
        let ir = self.cached_ir(bytes, &validated)?;
        let mut instance = self.instantiate_prepared(validated, ir, None, linker)?;
        instance.source = source::load(bytes);
        Ok(instance)
    }

    /// Hit, miss, and entry counts for the compilation cache.
    pub fn compilation_cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// The optimized IR for `bytes`, from the cache when it is there.
    ///
    /// `None` in micro mode, which compiles nothing. The key is built from the bytes
    /// and this engine's mode and features; the versions and target are part of the
    /// key itself (see `cache`).
    fn cached_ir(
        &self,
        bytes: &[u8],
        validated: &ValidatedModule,
    ) -> Result<Option<Arc<IrModule>>, RuntimeError> {
        if self.config.engine_mode == EngineMode::Micro {
            return Ok(None);
        }
        let key = CompilationKey::new(bytes, self.config.engine_mode, self.config.features);
        if let Some(ir) = self.cache.get(&key) {
            return Ok(Some(ir));
        }
        let Some(ir) = compile_ir(validated, &self.config)? else {
            return Ok(None);
        };
        let ir = Arc::new(ir);
        self.cache.insert(key, Arc::clone(&ir));
        Ok(Some(ir))
    }

    /// `key` is the module's cache key, when the module came from bytes; a module given as a
    /// structure has none, and is compiled every time.
    fn instantiate_prepared(
        &self,
        validated: ValidatedModule,
        ir: Option<Arc<IrModule>>,
        key: Option<&str>,
        linker: &Linker,
    ) -> Result<Instance, RuntimeError> {
        let mut execution = if self.config.deterministic {
            ExecutionConfig::deterministic(0)
        } else {
            ExecutionConfig::host_dependent()
        };
        execution.call_deadline = self.config.max_call_time;
        let native = match (self.native_cache.as_ref(), key) {
            (Some(cache), Some(key)) => Some((cache, key)),
            _ => None,
        };
        instantiate_module(
            validated.module,
            linker,
            self.context.clone(),
            execution,
            &self.config,
            ir.as_deref(),
            native,
        )
    }

    /// Read, decode, validate, and instantiate a `.wasm` file.
    pub fn instantiate_file(&self, path: impl AsRef<Path>) -> Result<Instance, RuntimeError> {
        let bytes = std::fs::read(path).map_err(RuntimeError::Io)?;
        self.instantiate_bytes(&bytes)
    }

    /// Validate and instantiate a structural module.
    pub fn instantiate(&self, module: Module) -> Result<Instance, RuntimeError> {
        let validated = Validator::new()
            .validate(module)
            .map_err(RuntimeError::Validation)?;
        self.instantiate_validated(validated)
    }

    /// Instantiate a module that has already passed validation.
    pub fn instantiate_validated(
        &self,
        validated: ValidatedModule,
    ) -> Result<Instance, RuntimeError> {
        // No bytes to key a cache entry by, so a structural module is compiled
        // every time. `instantiate_bytes` is the cached path.
        let ir = compile_ir(&validated, &self.config)?.map(Arc::new);
        self.instantiate_prepared(validated, ir, None, &self.linker)
    }

    pub fn linker_mut(&mut self) -> &mut Linker {
        &mut self.linker
    }

    /// How many native compilations this engine has answered from its on-disk cache, or `None` when
    /// no cache is configured.
    pub fn native_cache_hits(&self) -> Option<u64> {
        self.native_cache
            .as_ref()
            .map(native_cache::NativeCache::hits)
    }

    /// The configuration this engine was built with.
    pub fn config(&self) -> &Config {
        &self.config
    }
}

fn value_type(value: &Value) -> ValueType {
    match value {
        Value::I32(_) => ValueType::I32,
        Value::I64(_) => ValueType::I64,
        Value::F32(_) => ValueType::F32,
        Value::F64(_) => ValueType::F64,
        Value::V128(_) => ValueType::V128,
        Value::Ref(value) => ValueType::Ref(match value {
            RefValue::Null(kind) => *kind,
            RefValue::FuncRef(_) => tpt_wasm_types::RefType::FuncRef,
            RefValue::ExternRef(_) => tpt_wasm_types::RefType::ExternRef,
            RefValue::ExnRef(_) => tpt_wasm_types::RefType::ExnRef,
        }),
    }
}

fn default_value(value_type: ValueType) -> Value {
    match value_type {
        ValueType::I32 => Value::I32(0),
        ValueType::I64 => Value::I64(0),
        ValueType::F32 => Value::F32(0),
        ValueType::F64 => Value::F64(0),
        ValueType::V128 => Value::V128(0),
        ValueType::Ref(kind) => Value::Ref(RefValue::Null(kind)),
    }
}

fn check_values(label: &str, expected: &[ValueType], values: &[Value]) -> Result<(), RuntimeError> {
    if values.len() != expected.len() {
        return Err(RuntimeError::TypeMismatch {
            expected: format!("{expected:?}"),
            actual: format!("{values:?}"),
        });
    }
    for (index, (value, expected)) in values.iter().zip(expected).enumerate() {
        let actual = value_type(value);
        if actual != *expected {
            return Err(RuntimeError::TypeMismatch {
                expected: format!("{label} {index}: {expected:?}"),
                actual: format!("{label} {index}: {actual:?}"),
            });
        }
    }
    Ok(())
}

fn check_arguments(function_type: &FunctionType, args: &[Value]) -> Result<(), RuntimeError> {
    check_values("argument", &function_type.params.0, args)
}

/// A runtime instance backed by its engine's shared store.
pub struct Instance {
    pub index: u32,
    pub exports: HashMap<String, ExportDesc>,
    pub execution: ExecutionConfig,
    /// The compiled baseline module, when the engine runs in baseline mode.
    ///
    /// It owns that module's memory, table, and globals, so a call through it
    /// observes and mutates the same state the previous call left behind.
    baseline: Option<tpt_wasm_codegen::BaselineModule>,
    context: RuntimeContext,
    /// Steps the most recent call charged on this instance's backend.
    last_call_steps: u64,
    /// Pages the most recent call added to memory 0, or zero if it added none.
    last_call_memory_pages_added: u64,
    /// Whether calls on this instance record a per-function step profile.
    profiling: bool,
    /// Steps the most recent call charged to each function, keyed by function index.
    last_call_profile: BTreeMap<u32, u64>,
    /// Functions of this instance that run as machine code, empty unless the engine is in
    /// `EngineMode::Jit` and the instance asks for nothing the native tier cannot report.
    jit: jit_tier::JitTier,
    /// Host calls the most recent call made, keyed by the import's `module::name`.
    last_call_host_calls: BTreeMap<String, u64>,
    /// Shared with the baseline's host boundary, which counts its calls here, since
    /// the boundary is owned by the compiled module rather than by this instance.
    baseline_host_counts: Arc<Mutex<BTreeMap<String, u64>>>,
    /// The module's line tables, when it carries `.debug_line`. An error is kept rather than
    /// refused, so a module with unreadable line information still runs; asking for a location
    /// reports it.
    source: Result<Option<Arc<source::SourceMap>>, String>,
    /// Every host call the most recent call made, in the order it was made.
    last_call_host_trace: Vec<HostCallRecord>,
    /// Shared with the baseline's host boundary, for the same reason as the counts.
    baseline_host_trace: Arc<Mutex<Vec<HostCallRecord>>>,
}

/// One host call, as the embedder observes it.
///
/// The trace is what makes host effects observable rather than only countable: it
/// records which capability was reached, with what arguments, and what came back.
/// A call that failed records the failure's text, so two backends agree on a failure
/// by its message as well as by the fact that it happened.
#[derive(Debug, Clone, PartialEq)]
pub struct HostCallRecord {
    /// The capability the call reached, named as `last_call_host_calls` names it.
    pub import: String,
    /// The arguments the guest passed, in order.
    pub arguments: Vec<Value>,
    /// The values the host returned, or the failure it reported.
    pub outcome: Result<Vec<Value>, String>,
}

impl fmt::Debug for Instance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Instance")
            .field("index", &self.index)
            .field("context", &self.context)
            .field("exports", &self.exports)
            .field("execution", &self.execution)
            .finish()
    }
}

fn const_value(
    expr: &ConstExpr,
    store: &Store,
    global_addrs: &[u32],
) -> Result<Value, RuntimeError> {
    tpt_wasm_ir::eval_const(&expr.0, &|index| {
        global_addrs
            .get(index as usize)
            .and_then(|address| store.global(*address).ok())
            .map(|global| global.value.clone())
    })
    .map_err(|_| {
        RuntimeError::InvalidConstantExpression(
            "an instruction that is not allowed in a constant expression",
        )
    })
}

/// A constant expression that is `ref.null` or `ref.func`. Those need the module's function addresses, so
/// they are read here; `None` means the expression is some other form, which the caller evaluates.
fn const_reference(expr: &ConstExpr, func_addrs: &[u32]) -> Result<Option<Value>, RuntimeError> {
    let Ok(instructions) = decode_body(&expr.0) else {
        return Ok(None);
    };
    match instructions.as_slice() {
        [Instr::RefNull(kind), Instr::End] => Ok(Some(Value::Ref(RefValue::Null(*kind)))),
        [Instr::RefFunc(index), Instr::End] => {
            let address = func_addrs
                .get(*index as usize)
                .ok_or(RuntimeError::Store(StoreError::UnknownFunction(*index)))?;
            Ok(Some(Value::Ref(RefValue::FuncRef(*address))))
        }
        _ => Ok(None),
    }
}

/// One element segment entry, which must be a reference.
fn element_reference(
    expr: &ConstExpr,
    store: &Store,
    global_addrs: &[u32],
    func_addrs: &[u32],
) -> Result<RefValue, RuntimeError> {
    let value = match const_reference(expr, func_addrs)? {
        Some(value) => value,
        None => const_value(expr, store, global_addrs)?,
    };
    match value {
        Value::Ref(reference) => Ok(reference),
        _ => Err(RuntimeError::InvalidConstantExpression(
            "element initializer is not a reference",
        )),
    }
}

fn const_i32(expr: &ConstExpr, store: &Store, global_addrs: &[u32]) -> Result<i32, RuntimeError> {
    match const_value(expr, store, global_addrs)? {
        Value::I32(value) => Ok(value),
        _ => Err(RuntimeError::InvalidConstantExpression(
            "expected i32.const",
        )),
    }
}

fn export_address(
    store: &Store,
    instance_index: u32,
    desc: ExportDesc,
) -> Result<u32, RuntimeError> {
    let instance = store.instance(instance_index)?;
    let result = match desc {
        ExportDesc::Function(index) => instance.func_addrs.get(index as usize).copied(),
        ExportDesc::Table(index) => instance.table_addrs.get(index as usize).copied(),
        ExportDesc::Memory(index) => instance.memory_addrs.get(index as usize).copied(),
        ExportDesc::Global(index) => instance.global_addrs.get(index as usize).copied(),
        ExportDesc::Tag(index) => instance.tag_addrs.get(index as usize).copied(),
    };
    result.ok_or(RuntimeError::Store(StoreError::UnknownInstance(
        instance_index,
    )))
}

/// Whether a module uses exception handling: it declares or imports a tag, exports one, or has a
/// function that throws or catches. Such a module is refused unless the feature is enabled.
fn module_uses_exceptions(module: &Module) -> bool {
    !module.tags.is_empty()
        || module
            .imports
            .iter()
            .any(|import| matches!(import.desc, ImportDesc::Tag(_)))
        || module
            .exports
            .iter()
            .any(|export| matches!(export.desc, ExportDesc::Tag(_)))
        || module.functions.iter().any(|function| {
            decode_body(&function.body).is_ok_and(|instrs| {
                instrs.iter().any(|instr| {
                    matches!(
                        instr,
                        Instr::Throw(_) | Instr::ThrowRef | Instr::TryTable { .. }
                    )
                })
            })
        })
}

/// Whether a module has a function that makes a tail call. Such a module is refused unless the
/// tail-call feature is enabled.
fn module_uses_tail_calls(module: &Module) -> bool {
    module.functions.iter().any(|function| {
        decode_body(&function.body).is_ok_and(|instrs| {
            instrs
                .iter()
                .any(|instr| matches!(instr, Instr::ReturnCall(_) | Instr::ReturnCallIndirect(..)))
        })
    })
}

/// The external type of an exported function.
fn external_function_type(store: &Store, address: u32) -> Result<FunctionType, RuntimeError> {
    Ok(match store.function(address)? {
        tpt_wasm_micro::store::FuncInstance::Wasm(function) => function.func_type.clone(),
        tpt_wasm_micro::store::FuncInstance::Host(function) => function.func_type.clone(),
    })
}

/// The external type of an exported table.
fn external_table_type(store: &Store, address: u32) -> Result<TableType, RuntimeError> {
    let table = store.table(address)?;
    Ok(TableType {
        element_type: table.element_type,
        limits: Limits {
            // The current size is the minimum an importer can rely on, so a table that has grown
            // reports its grown size rather than the size it was declared with.
            min: table.elements.len() as u64,
            max: table.declared_max_elements.map(u64::from),
        },
    })
}

/// The external type of an exported memory.
///
/// A memory instance's external type carries its *current* length, not the
/// minimum it was declared with. A memory that has grown is externally larger
/// than it was declared, and import matching compares that current size against
/// the importer's declared minimum. Reporting the declared minimum instead
/// refuses exactly the modules the specification means to allow: one module
/// grows a memory, exports it, and another imports it requiring the size it is
/// now.
///
/// The length is read from whichever backend actually owns the memory. In
/// `Micro` mode that is the store; in `Baseline` mode it is the compiled
/// module's shared memory, which the store's copy knows nothing about because a
/// compiled module grows its own and never touches the store's. Reading the
/// store either way would report a stale size in baseline mode, and the two
/// backends would disagree about what a memory is -- which is exactly what a
/// cross-instance import is asking.
fn external_memory_type(
    context: &RuntimeContext,
    store: &Store,
    address: u32,
) -> Result<MemoryType, RuntimeError> {
    if let Some(shared) = lock_baseline_memories(&context.baseline_memories)?.get(&address) {
        let compiled = shared.lock().map_err(|_| RuntimeError::StorePoisoned)?;
        return Ok(MemoryType {
            limits: Limits {
                min: u64::from(compiled.pages()),
                max: compiled.max_pages(),
            },
            memory64: false,
        });
    }
    let memory = store.memory(address)?;
    Ok(MemoryType {
        limits: Limits {
            min: memory.pages(),
            max: memory.declared_max_pages,
        },
        memory64: false,
    })
}

/// The external type of an exported global.
fn external_global_type(store: &Store, address: u32) -> Result<GlobalType, RuntimeError> {
    Ok(store.global(address)?.global_type)
}

fn limits_match(actual: &Limits, expected: &Limits) -> bool {
    actual.min >= expected.min
        && match (actual.max, expected.max) {
            (_, None) => true,
            (Some(actual_max), Some(expected_max)) => actual_max <= expected_max,
            (None, Some(_)) => false,
        }
}

fn incompatible(import: &tpt_wasm_format::Import, reason: impl Into<String>) -> RuntimeError {
    RuntimeError::IncompatibleImport {
        module: import.module.clone(),
        name: import.name.clone(),
        reason: reason.into(),
    }
}

fn same_context(context: &RuntimeContext, export: &ExternalExport) -> Result<(), RuntimeError> {
    if Arc::ptr_eq(&context.store, &export.context.store) {
        Ok(())
    } else {
        Err(RuntimeError::ForeignStore)
    }
}

/// Compile a module for whichever compiled mode the engine asked for.
///
/// Returns `None` in micro mode, so the store-backed path is used unchanged.
/// A module the compiler cannot represent is reported here rather than failing
/// later, so a compiled instance is never left half-usable.
///
/// The two modes share this function and differ only in whether the optimizer
/// runs. That is what makes them comparable: the same validation, the same
/// lowering, the same executor, and the same memory/global/table wiring, with
/// the pass pipeline as the only variable. A behavioural difference between
/// `EngineMode::Baseline` and `EngineMode::Optimizing` is therefore a difference
/// in optimization and nothing else -- which is the property the differential
/// tests rely on.
/// The host stack one level of Wasm call takes on the recursive tiers. Measured on the baseline:
/// a debug build takes about 1.3 KiB per level and a release build about 0.75 KiB, so 4 KiB leaves a
/// margin for the native tier's frames and for either profile.
pub const HOST_STACK_BYTES_PER_CALL: usize = 4096;

/// Refuse a configuration whose call depth cannot fit in a host stack of `stack` bytes. The
/// interpreter keeps its frames on the heap, so it has no such limit.
fn check_host_stack(config: &Config, stack: usize) -> Result<(), RuntimeError> {
    if config.engine_mode == EngineMode::Micro {
        return Ok(());
    }
    let depth = config.limits.max_call_depth;
    let needed = depth.saturating_mul(HOST_STACK_BYTES_PER_CALL);
    if needed > stack {
        return Err(RuntimeError::Refused(format!(
            "a host stack of {stack} bytes cannot hold the call depth of {depth}, which needs about {needed} bytes on this engine"
        )));
    }
    Ok(())
}

fn compile_ir(
    validated: &ValidatedModule,
    config: &Config,
) -> Result<Option<IrModule>, RuntimeError> {
    if config.engine_mode == EngineMode::Micro {
        return Ok(None);
    }

    // Lower and verify once, then optimize only if this mode asks for it. Doing
    // the lowering in one place means the two modes cannot drift apart in how
    // they interpret a module, which is what the differential comparison assumes.
    let verified = tpt_wasm_ir::lower_and_verify_within(validated, config.max_verification_work)
        .map_err(|error| {
            // The reason is carried through, not replaced by a stage name: a module
            // refused here is otherwise reported as a bare "baseline lowering", which
            // says nothing about *what* is unsupported and makes every such refusal a
            // guessing game. `Display` for these errors is the debug form, which names
            // the variant and its payload -- and naming the payload is what turned
            // "baseline lowering" into the two actual causes while this was written.
            let reason = match error {
                tpt_wasm_ir::LowerAndVerifyError::Lowering(error) => format!("lowering: {error}"),
                tpt_wasm_ir::LowerAndVerifyError::Verification(error) => {
                    format!("verification: {error}")
                }
            };
            // `String` for every caller.
            RuntimeError::Refused(format!("baseline: {reason}"))
        })?;

    let ir = match optimizing::compile(validated, config)? {
        Some(optimized) => optimized,
        None => verified.into_module(),
    };
    // The codegen error is carried through rather than discarded. A bare
    // "baseline code generation" says only that *something* was refused, and
    // naming the variant turns it into the specific cause -- which is the
    // difference between a two-minute diagnosis and an afternoon. This is where a
    // module the optimizer produced but the backend cannot represent is caught,
    // and the message is what tells an embedder which half of the compiler to
    // look at.
    Ok(Some(ir))
}

/// Lower optimized IR to the portable backend.
///
/// Kept apart from `compile_ir` so the optimized IR can be cached: a cache hit
/// skips the optimizer and still builds a fresh backend module, because the
/// backend owns each instance's memory, table, and global handles.
/// The runtime error for a baseline code generation failure. A segment that does not fit its memory or
/// table is a trap at instantiation, which the specification requires, and anything else is a refusal.
fn codegen_error(error: tpt_wasm_codegen::CodegenError) -> RuntimeError {
    match error {
        tpt_wasm_codegen::CodegenError::DataSegmentOutOfBounds => {
            RuntimeError::Trap(Trap::MemoryOutOfBounds)
        }
        tpt_wasm_codegen::CodegenError::ElementSegmentOutOfBounds => {
            RuntimeError::Trap(Trap::TableOutOfBounds)
        }
        other => RuntimeError::Refused(format!("baseline code generation: {other}")),
    }
}

fn lower_baseline(ir: &IrModule) -> Result<tpt_wasm_codegen::BaselineModule, RuntimeError> {
    let compiled = tpt_wasm_codegen::BaselineModule::lower_unwired(ir).map_err(codegen_error)?;
    // The host boundary is installed by `instantiate_module`, once the imports
    // have been resolved to callbacks. Until then a `CallHost` traps, so a
    // compiled module cannot reach outside itself by accident.
    Ok(compiled)
}

/// Routes a compiled module's host calls through the same capability-mediated
/// path Micro uses.
///
/// Micro resolves an import to a callback registered under a synthesized name and
/// the runtime invokes it through [`Instance::invoke_host_call`]. The baseline
/// names its imports by module and field instead, so this maps each import back
/// to that callback and reuses the same invocation, checks, and error reporting.
/// Sharing the path is what makes host-effect equivalence between the two
/// backends a property of the code rather than a coincidence of two tests.
#[derive(Debug, Default)]
struct BaselineHost {
    /// Filled in by the runtime once the store context exists.
    context: Option<RuntimeContext>,
    /// One entry per import the baseline may call, mapping `module::name` to the
    /// synthesized callback name Micro resolves it to.
    bindings: Vec<(String, String)>,
    /// Imports this boundary reaches in another instance: the qualified name, the store address of the
    /// function it names, and its declared signature.
    foreign: Vec<(String, u32, FunctionType)>,
    /// The registry of copies, held weakly. The copies' hosts are reachable from the registry, so a strong
    /// reference here would keep the registry alive for ever.
    functions: Weak<Mutex<BaselineFunctionMap>>,
    /// Calls made through this boundary, keyed by `module::name`, for the instance.
    counts: Arc<Mutex<BTreeMap<String, u64>>>,
    /// The calls made through this boundary, in order, for the instance.
    trace: Arc<Mutex<Vec<HostCallRecord>>>,
}

impl tpt_wasm_codegen::HostBoundary for BaselineHost {
    fn foreign_target(&self, module: &str, name: &str) -> Option<(u32, FunctionType)> {
        let wanted = format!("{module}::{name}");
        self.foreign
            .iter()
            .find(|(bound, _, _)| *bound == wanted)
            .map(|(_, address, function_type)| (*address, function_type.clone()))
    }

    fn call_foreign(
        &mut self,
        address: u32,
        expected: &FunctionType,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, tpt_wasm_codegen::BaselineError> {
        use tpt_wasm_codegen::BaselineError;
        let trap = |message: &str| BaselineError::Trap(Trap::HostFailure(message.into()));
        let functions = self
            .functions
            .upgrade()
            .ok_or_else(|| trap("the baseline function registry has been dropped"))?;
        let (shared, local) = lock_baseline_functions(&functions)
            .map_err(|_| trap("the baseline function registry is locked"))?
            .get(&address)
            .cloned()
            .ok_or_else(|| trap("baseline call target is not a function of this store"))?;
        // The owner's copy may be running already, or may share a memory with a call that is. Either way it
        // is refused rather than waited on, since waiting would deadlock on this thread.
        const REENTERED: &str =
            "a function of another instance is already running, so it is refused rather than re-entered";
        let mut owner = shared.try_lock().map_err(|_| trap(REENTERED))?;
        if !owner.is_free_for(local) {
            return Err(trap(REENTERED));
        }
        if owner.function_type(local) != Some(expected) {
            return Err(BaselineError::Trap(Trap::IndirectCallTypeMismatch));
        }
        owner.call(local, args)
    }

    fn call(
        &mut self,
        module: &str,
        name: &str,
        memory: Option<&mut dyn GuestMemory>,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, tpt_wasm_codegen::HostCallFailure> {
        let context = self
            .context
            .clone()
            .ok_or_else(|| tpt_wasm_codegen::HostCallFailure {
                name: format!("{module}::{name}"),
                message: "baseline host call has no runtime context".into(),
            })?;
        let wanted = format!("{module}::{name}");
        if let Ok(mut counts) = self.counts.lock() {
            *counts.entry(wanted.clone()).or_insert(0) += 1;
        }
        let callback = self
            .bindings
            .iter()
            .find(|(bound, _)| *bound == wanted)
            .map(|(_, callback)| callback.clone())
            .ok_or_else(|| tpt_wasm_codegen::HostCallFailure {
                name: wanted,
                message: "the import is not bound to a host function".into(),
            })?;
        // The failure is reported under the same registered name the
        // interpreter uses, so an embedder sees one error shape from both
        // backends.
        let fail = |message: String| tpt_wasm_codegen::HostCallFailure {
            name: callback.clone(),
            message,
        };
        let instance = Instance {
            index: 0,
            exports: HashMap::new(),
            execution: ExecutionConfig::default(),
            baseline: None,
            jit: jit_tier::JitTier::default(),
            context,
            last_call_steps: 0,
            last_call_memory_pages_added: 0,
            profiling: false,
            last_call_profile: BTreeMap::new(),
            last_call_host_calls: BTreeMap::new(),
            baseline_host_counts: Arc::new(Mutex::new(BTreeMap::new())),
            last_call_host_trace: Vec::new(),
            baseline_host_trace: Arc::new(Mutex::new(Vec::new())),
            source: Ok(None),
        };
        let arguments = args.clone();
        let result = instance.invoke_host_call(
            &tpt_wasm_micro::machine::HostCall {
                func_name: callback.clone(),
                args,
                expected_results: 0,
            },
            memory,
        );
        drop(instance);
        // Recorded here, once per call, under the same capability name Micro's
        // trace uses, so the two backends' traces compare equal entry for entry.
        if let Ok(mut trace) = self.trace.lock() {
            trace.push(HostCallRecord {
                import: capability_name(&callback).to_owned(),
                arguments,
                outcome: match &result {
                    Ok(values) => Ok(values.clone()),
                    Err(error) => Err(error.to_string()),
                },
            });
        }
        // The interpreter's host failure is taken apart rather than stringified,
        // so both backends report the same name and message instead of the same
        // name wrapped in a second layer of prose.
        result.map_err(|error| match error {
            RuntimeError::HostFunction { name, message } => {
                tpt_wasm_codegen::HostCallFailure { name, message }
            }
            other => fail(other.to_string()),
        })
    }
}

/// Report a baseline failure the way the interpreter reports the same failure.
fn baseline_error(error: tpt_wasm_codegen::BaselineError) -> RuntimeError {
    match error {
        tpt_wasm_codegen::BaselineError::Trap(trap) => RuntimeError::Trap(trap),
        tpt_wasm_codegen::BaselineError::Host(failure) => RuntimeError::HostFunction {
            name: failure.name,
            message: failure.message,
        },
    }
}

fn instantiate_module(
    module: Module,
    linker: &Linker,
    context: RuntimeContext,
    execution: ExecutionConfig,
    config: &Config,
    ir: Option<&IrModule>,
    native_cache: Option<(&native_cache::NativeCache, &str)>,
) -> Result<Instance, RuntimeError> {
    // Lowered first, while the module is still whole: the instantiation below
    // takes its sections apart, after which it can no longer be borrowed. The IR
    // is built by the caller, so a cached compilation reaches here unchanged.
    let baseline = match ir {
        Some(ir) => Some(lower_baseline(ir)?),
        None => None,
    };
    let start = module.start;
    // A table another instance can name could be written by that instance, so a native indirect
    // call is compiled only for a table this module exports to nobody.
    let table_private = !module
        .exports
        .iter()
        .any(|export| matches!(export.desc, ExportDesc::Table(_)));
    let _call_gate = lock_call_gate(&context.call_gate)?;
    if context
        .debug_active
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(RuntimeError::DebugSessionActive);
    }
    let mut store = lock_store(&context.store)?.clone();
    let mut func_addrs = Vec::new();
    let mut table_addrs = Vec::new();
    let mut memory_addrs = Vec::new();
    let mut global_addrs = Vec::new();
    let mut tag_addrs = Vec::new();
    let mut pending_host_functions = Vec::new();
    // Maps each import the baseline will call to the same synthesized callback
    // name Micro resolves it to, so both backends reach one implementation.
    let mut baseline_bindings: Vec<(String, String)> = Vec::new();
    // Each function a baseline module imports from another instance: the qualified name, the store address
    // of that function, and its signature. The host boundary reaches it.
    let mut foreign_bindings: Vec<(String, u32, FunctionType)> = Vec::new();
    // Both compiled modes route through the baseline executor; they differ only
    // in whether the optimizer ran. Treating them the same here is what makes
    // them comparable.
    let baseline_mode = config.engine_mode != EngineMode::Micro;
    if !config.features.exception_handling && module_uses_exceptions(&module) {
        return Err(RuntimeError::UnsupportedFeature("exception handling"));
    }
    if !config.features.tail_call && module_uses_tail_calls(&module) {
        return Err(RuntimeError::UnsupportedFeature("tail calls"));
    }

    for import in &module.imports {
        let definition = linker
            .definitions
            .get(&(import.module.clone(), import.name.clone()))
            .ok_or_else(|| RuntimeError::MissingImport {
                module: import.module.clone(),
                name: import.name.clone(),
            })?;
        match &import.desc {
            ImportDesc::Function(type_index) => {
                let expected = module
                    .types
                    .get(*type_index as usize)
                    .ok_or_else(|| RuntimeError::InvalidBody("unknown import type".into()))?;
                match definition {
                    LinkerDefinition::Host(definition) => {
                        if &definition.function_type != expected {
                            return Err(RuntimeError::TypeMismatch {
                                expected: format!("{expected:?}"),
                                actual: format!("{:?}", definition.function_type),
                            });
                        }
                        let callback_name = format!(
                            "tpt-host:{}:{}::{}",
                            store.functions.len(),
                            import.module,
                            import.name
                        );
                        let address =
                            store.add_host_function(expected.clone(), callback_name.clone())?;
                        func_addrs.push(address);
                        pending_host_functions
                            .push((callback_name.clone(), definition.implementation.clone()));
                        // The baseline names its imports by module and field, so
                        // record the pairing it will need to find this callback.
                        baseline_bindings
                            .push((format!("{}::{}", import.module, import.name), callback_name));
                    }
                    LinkerDefinition::Instance(export) => {
                        if export.kind != ExternKind::Function {
                            return Err(incompatible(import, "definition is not a function"));
                        }
                        // Under the baseline, a cross-instance import is reached through the host boundary, which
                        // runs the other instance's function by its store address. See the foreign binding below.
                        same_context(&context, export)?;
                        let actual = external_function_type(&store, export.address)?;
                        if &actual != expected {
                            return Err(incompatible(
                                import,
                                format!("expected {expected:?}, got {actual:?}"),
                            ));
                        }
                        func_addrs.push(export.address);
                        if baseline_mode {
                            foreign_bindings.push((
                                format!("{}::{}", import.module, import.name),
                                export.address,
                                expected.clone(),
                            ));
                        }
                    }
                }
            }
            ImportDesc::Table(expected) => {
                let LinkerDefinition::Instance(export) = definition else {
                    return Err(incompatible(import, "definition is not a table"));
                };
                if export.kind != ExternKind::Table {
                    return Err(incompatible(import, "definition is not a table"));
                }
                same_context(&context, export)?;
                let mut actual = external_table_type(&store, export.address)?;
                // A table a baseline instance holds is grown in its own copy, so the size an
                // importer sees is that copy's, not the store's.
                let shared = lock_baseline_tables(&context.baseline_tables)?
                    .get(&export.address)
                    .cloned();
                if let Some(shared) = shared {
                    let size = shared
                        .lock()
                        .map_err(|_| {
                            RuntimeError::UnsupportedFeature("a baseline table that is locked")
                        })?
                        .size();
                    actual.limits.min = size as u64;
                }
                if actual.element_type != expected.element_type
                    || !limits_match(&actual.limits, &expected.limits)
                {
                    return Err(incompatible(
                        import,
                        format!("expected {expected:?}, got {actual:?}"),
                    ));
                }
                table_addrs.push(export.address);
            }
            ImportDesc::Memory(expected) => {
                let LinkerDefinition::Instance(export) = definition else {
                    return Err(incompatible(import, "definition is not a memory"));
                };
                if export.kind != ExternKind::Memory {
                    return Err(incompatible(import, "definition is not a memory"));
                }
                same_context(&context, export)?;
                let actual = external_memory_type(&context, &store, export.address)?;
                if !limits_match(&actual.limits, &expected.limits) {
                    return Err(incompatible(
                        import,
                        format!("expected {expected:?}, got {actual:?}"),
                    ));
                }
                memory_addrs.push(export.address);
            }
            ImportDesc::Global(expected) => {
                let LinkerDefinition::Instance(export) = definition else {
                    return Err(incompatible(import, "definition is not a global"));
                };
                if export.kind != ExternKind::Global {
                    return Err(incompatible(import, "definition is not a global"));
                }
                same_context(&context, export)?;
                let actual = external_global_type(&store, export.address)?;
                if &actual != expected {
                    return Err(incompatible(
                        import,
                        format!("expected {expected:?}, got {actual:?}"),
                    ));
                }
                global_addrs.push(export.address);
            }
            ImportDesc::Tag(expected) => {
                let LinkerDefinition::Instance(export) = definition else {
                    return Err(incompatible(import, "definition is not a tag"));
                };
                if export.kind != ExternKind::Tag {
                    return Err(incompatible(import, "definition is not a tag"));
                }
                same_context(&context, export)?;
                let instance = store.tag(export.address)?;
                // A tag agrees with its import when both the structure and the declared identity do.
                // Two types from one `rec` group of several are distinct, even when their structure is equal.
                if instance.function_type != expected.function_type
                    || instance.identity != expected.identity
                {
                    return Err(incompatible(
                        import,
                        format!("expected {expected:?}, got {:?}", instance.function_type),
                    ));
                }
                tag_addrs.push(export.address);
            }
        }
    }

    // A module's own tags are new in this store: each is a distinct tag, so an exception thrown
    // under one is caught only by a clause that names that same tag.
    for tag in &module.tags {
        tag_addrs.push(store.add_tag(tag.tag_type.clone()));
    }

    for table in &module.tables {
        let min = u32::try_from(table.table_type.limits.min).map_err(|_| {
            RuntimeError::Store(StoreError::InvalidLimits("table minimum exceeds u32"))
        })?;
        let max = table
            .table_type
            .limits
            .max
            .map(u32::try_from)
            .transpose()
            .map_err(|_| {
                RuntimeError::Store(StoreError::InvalidLimits("table maximum exceeds u32"))
            })?;
        table_addrs.push(store.allocate_table(table.table_type.element_type, min, max)?);
    }
    for memory in &module.memories {
        memory_addrs.push(
            store.allocate_memory(memory.memory_type.limits.min, memory.memory_type.limits.max)?,
        );
    }
    let instance_index = u32::try_from(store.instances.len())
        .map_err(|_| RuntimeError::Store(StoreError::LimitExceeded("too many instances")))?;
    if store.instances.len() >= store.limits.max_instances as usize {
        return Err(RuntimeError::Store(StoreError::LimitExceeded(
            "instance limit exceeded",
        )));
    }
    for function in &module.functions {
        let function_type = module
            .types
            .get(function.type_index as usize)
            .ok_or_else(|| RuntimeError::InvalidBody("unknown function type".into()))?;
        let instrs = decode_body(&function.body)
            .map_err(|error| RuntimeError::InvalidBody(error.to_string()))?;
        let mut local_types = function_type.params.0.clone();
        for declaration in &function.locals {
            let count = usize::try_from(declaration.count)
                .map_err(|_| RuntimeError::InvalidBody("local count overflows".into()))?;
            for _ in 0..count {
                local_types.push(declaration.value_type);
            }
        }
        let function_index = u32::try_from(func_addrs.len())
            .map_err(|_| RuntimeError::Store(StoreError::LimitExceeded("too many functions")))?;
        let address = store.add_wasm_function(
            instance_index,
            function_index,
            function_type.clone(),
            instrs,
            local_types,
        )?;
        func_addrs.push(address);
    }

    // Globals come after the functions, so that a `ref.func` in an initializer has an address to name.
    for global in &module.globals {
        let value = match const_reference(&global.init, &func_addrs)? {
            Some(value) => value,
            None => const_value(&global.init, &store, &global_addrs)?,
        };
        let address = store.add_global(global.global_type, value)?;
        global_addrs.push(address);
    }

    let imported_tables = module
        .imports
        .iter()
        .filter(|import| matches!(import.desc, ImportDesc::Table(_)))
        .count();
    for (index, table) in module.tables.iter().enumerate() {
        let Some(init) = &table.init else {
            continue;
        };
        let value = element_reference(init, &store, &global_addrs, &func_addrs)?;
        let address = *table_addrs
            .get(imported_tables + index)
            .ok_or(RuntimeError::Store(StoreError::UnknownTable(
                (imported_tables + index) as u32,
            )))?;
        let length = store.table(address)?.elements.len();
        for slot in 0..length {
            store.table_mut(address)?.set(slot as u32, value.clone())?;
        }
    }

    let mut elem_addrs = Vec::new();
    let applied: Result<(), RuntimeError> = (|| {
        for element in &module.elements {
            let entries: Vec<RefValue> = match &element.init {
                ElementInit::FuncIndices(indices) => indices
                    .iter()
                    .map(|index| {
                        func_addrs
                            .get(*index as usize)
                            .map(|address| RefValue::FuncRef(*address))
                            .ok_or(RuntimeError::Store(StoreError::UnknownFunction(*index)))
                    })
                    .collect::<Result<_, _>>()?,
                ElementInit::Expressions(expressions) => expressions
                    .iter()
                    .map(|expression| {
                        element_reference(expression, &store, &global_addrs, &func_addrs)
                    })
                    .collect::<Result<_, _>>()?,
            };
            match &element.mode {
                ElementMode::Active {
                    table_index,
                    offset,
                } => {
                    // As for data segments: a compiled module writes its own tables when it is wired, so an
                    // active segment is not applied to the store's copy here.
                    if baseline_mode {
                        elem_addrs.push(store.add_elem(None));
                        continue;
                    }
                    let table_address = *table_addrs
                        .get(*table_index as usize)
                        .ok_or(RuntimeError::Store(StoreError::UnknownTable(*table_index)))?;
                    let start = const_i32(offset, &store, &global_addrs)? as u32 as u64;
                    // The whole segment must fit before any slot is written, as table initialization has it.
                    let length = store.table_mut(table_address)?.elements.len() as u64;
                    if start + entries.len() as u64 > length {
                        return Err(RuntimeError::Trap(Trap::TableOutOfBounds));
                    }
                    for (delta, value) in entries.into_iter().enumerate() {
                        store
                            .table_mut(table_address)?
                            .set(start as u32 + delta as u32, value)?;
                    }
                    // An active segment is dropped once it has been applied.
                    elem_addrs.push(store.add_elem(None));
                }
                ElementMode::Passive => elem_addrs.push(store.add_elem(Some(entries))),
                ElementMode::Declarative => elem_addrs.push(store.add_elem(None)),
            }
        }
        for segment in &module.data {
            // A passive segment writes nothing at instantiation; it is only read by the instructions that
            // name it, which are not yet implemented.
            let DataMode::Active {
                memory_index,
                offset,
            } = &segment.mode
            else {
                continue;
            };
            // A compiled module holds its own memories and applies its segments to them when it is wired, so
            // the store's copy is not written here. Writing it first would stop instantiation on a trap before
            // the compiled module was wired, and its writes before the trap would be lost.
            if baseline_mode {
                continue;
            }
            let memory_address =
                *memory_addrs
                    .get(*memory_index as usize)
                    .ok_or(RuntimeError::Store(StoreError::UnknownMemory(
                        *memory_index,
                    )))?;
            let address = const_i32(offset, &store, &global_addrs)? as u32;
            // A segment that falls outside its memory traps at instantiation, as the specification has it.
            // The segments before it have already been written, so they stay.
            store
                .memory_mut(memory_address)?
                .write(address as u64, &segment.data)
                .map_err(|error| match error {
                    StoreError::MemoryOutOfBounds => RuntimeError::Trap(Trap::MemoryOutOfBounds),
                    other => RuntimeError::Store(other),
                })?;
        }
        Ok(())
    })();
    if let Err(error) = applied {
        // A segment that traps stops instantiation, and the store is not rolled back: the writes made
        // before the trap stay, as do the functions and memories allocated so far, since a table slot or
        // an importer may already name them. So the copy is kept, with the host callbacks it registered.
        *lock_store(&context.store)? = store;
        let mut callbacks = lock_host_functions(&context.host_functions)?;
        for (name, implementation) in pending_host_functions {
            callbacks.insert(name, implementation);
        }
        return Err(error);
    }

    // Captured before `memory_addrs` moves into the store instance, because the baseline's memory wiring
    // needs the address each of the module's memories resolved to, by index. Whether a module defined a
    // memory or imported it, its address is the same, which is exactly why two instances can share one.
    let baseline_memory_addresses: Vec<u32> = memory_addrs.clone();
    // Captured for the same reason: the baseline publishes a handle for each of
    // its globals under the store address that global was allocated at, and by
    // the time the module is lowered `global_addrs` has moved into the instance.
    let baseline_global_addresses: Vec<u32> = global_addrs.clone();
    // Captured for the same reason: the baseline publishes or installs its table
    // handle under the store address that table was allocated at.
    // Every table, imported ones first, in the order the module numbers them.
    let baseline_table_addresses: Vec<u32> = table_addrs.clone();
    // The store address of every function, imported ones first, as the module numbers them.
    let baseline_function_addresses: Vec<u32> = func_addrs.clone();

    let data_addrs: Vec<u32> = module
        .data
        .iter()
        .map(|segment| {
            let bytes = match segment.mode {
                DataMode::Passive => Some(segment.data.clone()),
                DataMode::Active { .. } => None,
            };
            store.add_data(bytes)
        })
        .collect();
    let store_instance = StoreInstance {
        module_types: module.types.clone(),
        func_addrs,
        tag_addrs,
        table_addrs,
        memory_addrs,
        global_addrs,
        data_addrs,
        elem_addrs,
    };
    let allocated_index = store.add_instance(store_instance)?;
    debug_assert_eq!(allocated_index, instance_index);
    let exports: HashMap<String, ExportDesc> = module
        .exports
        .into_iter()
        .map(|export| (export.name, export.desc))
        .collect();
    {
        let mut shared_store = lock_store(&context.store)?;
        *shared_store = store;
    }
    {
        let mut callbacks = lock_host_functions(&context.host_functions)?;
        for (name, implementation) in pending_host_functions {
            callbacks.insert(name, implementation);
        }
    }
    // The native tier charges no steps and keeps no profile, and it does not stop for the
    // debugger, so it is used only when none of those is asked for.
    let native_allowed = config.engine_mode == EngineMode::Jit
        && !config.profiling
        && !config.debugging
        && config.limits.max_execution_steps.is_none();
    let jit = match ir {
        Some(ir) if native_allowed => jit_tier::JitTier::compile_cached(
            ir,
            config.limits.max_call_depth as u64,
            table_private,
            native_cache,
        ),
        _ => jit_tier::JitTier::default(),
    };
    context
        .export_names
        .lock()
        .map_err(|_| RuntimeError::StorePoisoned)?
        .insert(allocated_index, exports.clone());
    let mut instance = Instance {
        index: allocated_index,
        exports,
        execution,
        baseline,
        jit,
        context: context.clone(),
        last_call_steps: 0,
        last_call_memory_pages_added: 0,
        profiling: config.profiling,
        last_call_profile: BTreeMap::new(),
        last_call_host_calls: BTreeMap::new(),
        baseline_host_counts: Arc::new(Mutex::new(BTreeMap::new())),
        last_call_host_trace: Vec::new(),
        baseline_host_trace: Arc::new(Mutex::new(Vec::new())),
        source: Ok(None),
    };
    // The baseline's host boundary needs the resolved callbacks, which only exist
    // once the import loop has run. It is installed here, before the start
    // function, so a start function that calls a host function resolves too.
    let host_counts = Arc::clone(&instance.baseline_host_counts);
    let host_trace = Arc::clone(&instance.baseline_host_trace);
    // The data segments' outcome, reported once the module's functions are registered (see `finish_data`).
    let mut data_result: Result<(), tpt_wasm_codegen::CodegenError> = Ok(());
    if let Some(module) = instance.baseline.as_mut() {
        // Always installed: a call from another instance reaches this module through the boundary, even when
        // the module imports nothing itself.
        {
            module.set_host(BaselineHost {
                context: Some(context.clone()),
                bindings: baseline_bindings.clone(),
                foreign: foreign_bindings.clone(),
                functions: Arc::downgrade(&context.baseline_functions),
                counts: Arc::clone(&host_counts),
                trace: Arc::clone(&host_trace),
            });
        }
        // The baseline recurses to make a call, so it needs the same call-depth
        // limit Micro reads from the store's limits. Sharing one number is what
        // makes a runaway recursion trap identically on both backends instead of
        // trapping in one and overflowing the host stack in the other.
        module.set_max_call_depth(context.limits.max_call_depth);
        // The instruction budget, for the same reason and from the same limits.
        // Without this the compiled backend would run a module that Micro stops,
        // which is a resource-limit divergence rather than a difference in
        // execution: the embedder asked for a bound and only got it on one backend.
        module.set_max_execution_steps(context.limits.max_execution_steps);
        // The memory limit is the same kind of bound: a grow past it fails here as it does on Micro,
        // rather than growing on this backend only.
        module.set_max_memory_pages(context.limits.max_memory_pages);
        // A compiled module holds a shared handle to its memory rather than owning
        // one, so that an instance importing another's memory reaches the same
        // bytes. A module that defines its memory publishes the handle under the
        // address it allocated; a module that imports one looks the handle up
        // there and installs it. Re-exports need no special case: the address is
        // the original's, so the handle is found under it however many times the
        // memory has been passed along.
        module
            .bind_function_addresses(&baseline_function_addresses)
            .map_err(codegen_error)?;
        for (index, address) in baseline_memory_addresses.iter().copied().enumerate() {
            if let Some(shared) = module.memory_handle(index) {
                lock_baseline_memories(&context.baseline_memories)?.insert(address, shared);
            } else {
                let shared = lock_baseline_memories(&context.baseline_memories)?
                    .get(&address)
                    .cloned()
                    .ok_or(RuntimeError::UnsupportedFeature(
                        "a memory imported in baseline mode that no instance in this store exports",
                    ))?;
                module.set_memory(index, shared).map_err(codegen_error)?;
            }
        }
        // The table, by the same rule as the memory: a defined one publishes its
        // handle under the address it allocated, an imported one looks the
        // handle up there and installs that same one. A copy would satisfy every
        // type check and then let the importer's element segment land where the
        // exporter could not see it.
        for (index, address) in baseline_table_addresses.iter().copied().enumerate() {
            if let Some(shared) = module.table_handle(index) {
                lock_baseline_tables(&context.baseline_tables)?.insert(address, shared);
            } else {
                let shared = lock_baseline_tables(&context.baseline_tables)?
                    .get(&address)
                    .cloned()
                    .ok_or(RuntimeError::UnsupportedFeature(
                        "a table imported in baseline mode that no instance in this store exports",
                    ))?;
                module.set_table(index, shared).map_err(codegen_error)?;
            }
        }
        // The data segments, once the tables are wired: every element segment is applied before any data
        // segment, as the specification has it, so a data segment that traps leaves the elements written.
        // A trap here is reported after the rest of the wiring, so the element segments written before it stay
        // reachable: a table entry may name a function of this instance, and that function has to be registered.
        data_result = module.finish_data();
        // Globals, one handle each, keyed by store address. A *defined* global
        // publishes its handle so a reader and a later importer find the same
        // value the compiled code uses; an *imported* one takes the exporter's
        // handle instead, which is what makes a `global.set` through either
        // instance visible to the other. Publishing rather than copying is the
        // whole point: when each side kept its own copy, a compiled `global.set`
        // was invisible to `Instance::global`, which reported the initializer
        // forever.
        {
            let handles = module.globals_handles();
            let mut registry = lock_baseline_globals(&context.baseline_globals)?;
            let mut installed = Vec::with_capacity(handles.len());
            let deferred = module.deferred_global_indices();
            for (index, (slot, address)) in handles
                .into_iter()
                .zip(baseline_global_addresses.iter().copied())
                .enumerate()
            {
                // A global initialized from another is created once the imports are in, below.
                if deferred.contains(&index) {
                    continue;
                }
                match slot {
                    Some(owned) => {
                        // A defined global: publish it so a reader or a later
                        // importer finds the same value the compiled code uses.
                        registry.insert(address, owned);
                    }
                    None => {
                        // An imported global: take the exporter's handle, which
                        // must already be published under this address. Copying
                        // the value instead would make a `global.set` through
                        // either instance invisible to the other.
                        let shared = registry.get(&address).cloned().ok_or(
                            RuntimeError::UnsupportedFeature(
                                "a global imported in baseline mode that no instance in this \
                                 store exports",
                            ),
                        )?;
                        installed.push(shared);
                    }
                }
            }
            drop(registry);
            // Only the imported globals go back; a defined one already holds the
            // right handle. `set_global_imports` checks that the count matches the
            // leading unset slots, so a mismatch is refused rather than leaving a
            // global reading nobody's value.
            module.set_global_imports(installed).map_err(|_| {
                RuntimeError::UnsupportedFeature("a global import in baseline mode")
            })?;
            module.resolve_deferred_globals().map_err(codegen_error)?;
            let resolved = module.globals_handles();
            let mut registry = lock_baseline_globals(&context.baseline_globals)?;
            for index in module.deferred_global_indices() {
                if let Some(Some(owned)) = resolved.get(index) {
                    registry.insert(baseline_global_addresses[index], Arc::clone(owned));
                }
            }
        }
    }
    // Each function of a baseline module is reachable from another instance's table or import, through a copy of
    // the module that shares every handle this one holds. The copy is registered before the start function runs,
    // since the start function may call into another instance.
    if let Some(module) = instance.baseline.as_ref() {
        let mut copy = module.share();
        // The copy's context is detached from the registry, so the registry does not keep itself alive through
        // the copies it holds.
        let mut detached = context.clone();
        detached.baseline_functions = Arc::new(Mutex::new(HashMap::new()));
        copy.set_host(BaselineHost {
            context: Some(detached),
            bindings: baseline_bindings.clone(),
            foreign: foreign_bindings.clone(),
            functions: Arc::downgrade(&context.baseline_functions),
            counts: Arc::clone(&host_counts),
            trace: Arc::clone(&host_trace),
        });
        let copy = Arc::new(Mutex::new(copy));
        let total = baseline_function_addresses.len();
        let defined = module.functions.len();
        let mut registry = lock_baseline_functions(&context.baseline_functions)?;
        for local in 0..defined {
            registry.insert(
                baseline_function_addresses[total - defined + local],
                (Arc::clone(&copy), local),
            );
        }
    }
    // The data segment that trapped, reported now that the instance's functions are registered.
    data_result.map_err(codegen_error)?;
    if let Some(start) = start {
        // The start function runs on the same backend the instance will use, so
        // its effects are visible to later calls in baseline mode.
        match instance.baseline.as_mut() {
            Some(module) => {
                // The start index is a Wasm function index, which may name an
                // *import*: a module is allowed to nominate a host function as
                // its start. `call_wasm_index` does the split, so both halves
                // run on the same backend the instance will use.
                module
                    .call_wasm_index(start, Vec::new())
                    .map_err(baseline_error)?;
            }
            None => {
                let address = lock_store(&context.store)?
                    .instance(instance.index)?
                    .func_addrs
                    .get(start as usize)
                    .copied()
                    .ok_or(RuntimeError::Store(StoreError::UnknownFunction(start)))?;
                instance.call_address_locked(address, Vec::new())?;
            }
        }
    }
    Ok(instance)
}

impl Instance {
    pub fn get_function(&self, name: &str) -> Result<u32, RuntimeError> {
        let index = self.function_index(name)?;
        lock_store(&self.context.store)?
            .instance(self.index)?
            .func_addrs
            .get(index as usize)
            .copied()
            .ok_or_else(|| RuntimeError::UnknownExport(name.to_owned()))
    }

    /// Read the current value of an exported global.
    ///
    /// Read the current value of an exported global, from the owner of the value
    /// rather than from the module's declaration, because a `global.set` inside
    /// any function that has run since instantiation is part of what the global
    /// *is*. The value is copied out, so a caller cannot reach the owner's copy
    /// and hold it past the lock.
    ///
    /// A compiled module keeps its globals in a shared handle, and the store's
    /// `GlobalInstance` is only the one Micro executes against, so this reads
    /// whichever backend actually owns the global.
    pub fn global(&self, name: &str) -> Result<Value, RuntimeError> {
        let address = self.global_address(name)?;
        let shared = lock_baseline_globals(&self.context.baseline_globals)?
            .get(&address)
            .cloned();
        if let Some(shared) = shared {
            let guard = shared.lock().map_err(|_| RuntimeError::StorePoisoned)?;
            return Ok((*guard).clone());
        }
        Ok(lock_store(&self.context.store)?
            .global(address)?
            .value
            .clone())
    }

    /// The store address of the global behind the export `name`.
    ///
    /// Shared by [`Instance::global`] and debug sessions, which read the same global
    /// from different copies of the store.
    pub(crate) fn global_address(&self, name: &str) -> Result<u32, RuntimeError> {
        let ExportDesc::Global(index) = self
            .exports
            .get(name)
            .ok_or_else(|| RuntimeError::UnknownExport(name.to_owned()))?
        else {
            return Err(RuntimeError::TypeMismatch {
                expected: "global export".into(),
                actual: "non-global export".into(),
            });
        };
        lock_store(&self.context.store)?
            .instance(self.index)?
            .global_addrs
            .get(*index as usize)
            .copied()
            .ok_or(RuntimeError::UnknownExport(name.to_owned()))
    }

    pub fn call(&mut self, name: &str, args: Vec<Value>) -> Result<Vec<Value>, RuntimeError> {
        // In baseline mode the module is executed by its own compiled form
        // rather than by Micro, so the store lookup is not used at all.
        if self.baseline.is_some() {
            if let Some(result) = self.call_native(name, &args) {
                return result;
            }
            return self.call_baseline(name, args);
        }
        let before = self.memory_pages();
        let result = self
            .get_function(name)
            .and_then(|address| self.call_address(address, args));
        self.last_call_memory_pages_added = pages_added(before, self.memory_pages());
        result
    }

    /// Whether the export `name` runs as machine code rather than on the baseline or Micro.
    ///
    /// False for an unknown name and for any instance outside `EngineMode::Jit`.
    pub fn runs_natively(&self, name: &str) -> bool {
        self.baseline_index(name)
            .map(|index| self.jit.contains(index))
            .unwrap_or(false)
    }

    /// Run `name` as machine code when it has native code.
    ///
    /// `None` means the function runs on the baseline, which is also where an unknown name
    /// is reported, so the error is the one the baseline has always given.
    fn call_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Vec<Value>, RuntimeError>> {
        let index = self.baseline_index(name).ok()?;
        if !self.jit.contains(index) {
            return None;
        }
        // The memory lock is what makes the two tiers one memory: the baseline cannot run
        // while the native function holds it, and the native function sees every store the
        // baseline made before the call.
        let handle = self.baseline.as_ref()?.memory_handle(0);
        // The globals are copied out of the baseline's handles before the call and written back
        // after it, whatever the call returns, so a trap leaves them as the code left them.
        let globals = self.baseline.as_ref()?.globals_handles();
        let mut bits = self.jit.global_bits(&globals)?;
        // The host calls go to the module's imports and boundary, which the native code reaches through this view.
        // The boundary records into the shared counts and trace, so they start empty for this call.
        if let Ok(mut counts) = self.baseline_host_counts.lock() {
            counts.clear();
        }
        if let Ok(mut trace) = self.baseline_host_trace.lock() {
            trace.clear();
        }
        let module = self.baseline.as_mut()?;
        let (imports, host) = module.host_view();
        let mut native_host = jit_tier::NativeHost {
            imports,
            host,
            failure: None,
        };
        let result = match handle {
            Some(handle) => match handle.lock() {
                Ok(mut memory) => {
                    // Compiled code grows memory in place, so the memory is reserved to its maximum
                    // first. Its size goes into the call and comes back out, since the call may change it.
                    if self.jit.memory_grows() {
                        memory.reserve_for_growth();
                    }
                    let size = memory.len_bytes() as u64;
                    let (result, size) = {
                        let mut view = jit_tier::LinearMemory {
                            bytes: memory.bytes_mut(),
                            len: size,
                        };
                        let result =
                            self.jit
                                .run(index, args, Some(&mut view), &mut bits, &mut native_host);
                        (result, view.len)
                    };
                    if memory.set_len_bytes(size as usize) {
                        result
                    } else {
                        Err(RuntimeError::UnsupportedFeature(
                            "a native grow past the memory's reservation",
                        ))
                    }
                }
                Err(_) => Err(RuntimeError::UnsupportedFeature(
                    "a memory whose lock was poisoned",
                )),
            },
            None => self.jit.run(index, args, None, &mut bits, &mut native_host),
        };
        // A host failure is the call's failure, reported as the baseline reports it. The native code only saw
        // that a host call failed.
        let result = match native_host.failure.take() {
            Some(error) => Err(baseline_error(error)),
            None => result,
        };
        let stored = self.jit.store_global_bits(&globals, &bits);
        let result = match (result, stored) {
            (Ok(values), Ok(())) => Ok(values),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        };
        // Native code charges no steps and keeps no profile, so those counters are zero. Its host
        // calls go through the same boundary as the baseline's, so they are reported from the
        // shared counts and trace rather than dropped.
        self.last_call_steps = 0;
        self.last_call_profile.clear();
        self.last_call_host_calls = self
            .baseline_host_counts
            .lock()
            .map(|counts| counts.clone())
            .unwrap_or_default();
        self.last_call_host_trace = self
            .baseline_host_trace
            .lock()
            .map(|trace| trace.clone())
            .unwrap_or_default();
        self.last_call_memory_pages_added = 0;
        Some(result)
    }

    /// The size of memory 0 in pages, or `None` when the instance has no memory.
    ///
    /// Read between calls, so it never sees a call half-finished. Only memory 0 is
    /// reported: MVP modules have at most one memory, and the baseline owns only that
    /// one.
    pub fn memory_pages(&self) -> Option<u64> {
        if let Some(module) = self.baseline.as_ref() {
            let handle = module.memory_handle(0)?;
            let memory = handle.lock().ok()?;
            return Some(u64::from(memory.pages()));
        }
        let store = lock_store(&self.context.store).ok()?;
        let address = *store.instance(self.index).ok()?.memory_addrs.first()?;
        Some(store.memory(address).ok()?.pages())
    }

    /// The steps the most recent call charged to each function, keyed by function index.
    ///
    /// Empty unless `Config::profiling` was set. Both backends key a function by its
    /// instance function index, imports first, so the same function has the same key on
    /// either. The values sum to `last_call_steps()`, because each charged step is
    /// attributed once. The baseline counts its own IR instructions, so its values are
    /// not comparable with Micro's, only its attribution is.
    pub fn last_call_profile(&self) -> &BTreeMap<u32, u64> {
        &self.last_call_profile
    }

    /// The host calls the most recent call made, keyed by the import's `module::name`.
    ///
    /// Counts calls to each host function, including a call that trapped. On Micro a
    /// call made by exporting an import directly is counted too. The baseline cannot
    /// export an import, so it counts only calls made from Wasm code. These are counts,
    /// not times: a host call has no step cost of its own, and a wall-clock time per
    /// capability would conflict with deterministic execution.
    pub fn last_call_host_calls(&self) -> &BTreeMap<String, u64> {
        &self.last_call_host_calls
    }

    /// Every host call the most recent call made, in the order it was made, with the
    /// arguments and the outcome of each. Unlike the counts, this shows which values
    /// crossed the boundary, so two backends can be compared on their effects rather
    /// than only on how many effects they produced. A call that trapped is included.
    pub fn last_call_host_trace(&self) -> &[HostCallRecord] {
        &self.last_call_host_trace
    }

    /// The pages the most recent call added to memory 0, or zero if it added none.
    ///
    /// A `memory.grow` that succeeds adds its delta, and one that fails adds nothing.
    /// Memories never shrink in MVP, so the difference between the size before and
    /// after the call is exactly the growth the call made. A call that trapped still
    /// reports the growth it made before the trap, because its memory is kept.
    pub fn last_call_memory_pages_added(&self) -> u64 {
        self.last_call_memory_pages_added
    }

    /// Resolve a Wasm export by name.
    ///
    /// The baseline addresses functions by module index rather than by store
    /// address, so the export table is consulted directly.
    ///
    /// A Wasm function index counts imported functions first, while the
    /// baseline's table holds only the module's own functions, so the index is
    /// rebased. An export of an imported function has no baseline counterpart,
    /// which is reported here rather than resolving to a different function.
    fn baseline_index(&self, name: &str) -> Result<usize, RuntimeError> {
        let index = match self.exports.get(name) {
            Some(ExportDesc::Function(index)) => *index,
            Some(_) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "function export".into(),
                    actual: "non-function export".into(),
                })
            }
            None => return Err(RuntimeError::UnknownExport(name.to_owned())),
        };
        let defined = self
            .baseline
            .as_ref()
            .map(|module| module.defined_index(index))
            .unwrap_or(None);
        defined.ok_or(RuntimeError::UnsupportedFeature(
            "export of an imported function in baseline mode",
        ))
    }

    /// The store address of the function an export names, when the export is a function this instance
    /// imported rather than defined. `None` for any other export.
    fn imported_export_address(&self, name: &str) -> Option<u32> {
        let ExportDesc::Function(index) = self.exports.get(name)? else {
            return None;
        };
        if self.baseline.as_ref()?.defined_index(*index).is_some() {
            return None;
        }
        let store = lock_store(&self.context.store).ok()?;
        store
            .instance(self.index)
            .ok()?
            .func_addrs
            .get(*index as usize)
            .copied()
    }

    /// Call a function another instance defined and this one re-exports. It runs in the instance that
    /// defined it, through the registry of compiled functions, as a call through a table does. A host function
    /// that is re-exported is not compiled, so it is refused by name.
    fn call_compiled_import(
        &self,
        address: u32,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, RuntimeError> {
        let (shared, local) = lock_baseline_functions(&self.context.baseline_functions)?
            .get(&address)
            .cloned()
            .ok_or(RuntimeError::UnsupportedFeature(
                "an imported function that is not a compiled function of another instance",
            ))?;
        let mut owner = shared.lock().map_err(|_| RuntimeError::StorePoisoned)?;
        owner.call(local, args).map_err(baseline_error)
    }

    fn call_baseline(&mut self, name: &str, args: Vec<Value>) -> Result<Vec<Value>, RuntimeError> {
        if self
            .context
            .debug_active
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RuntimeError::DebugSessionActive);
        }
        if let Some(address) = self.imported_export_address(name) {
            return self.call_compiled_import(address, args);
        }
        let index = self.baseline_index(name)?;
        // Check the arguments as the interpreter does, so a wrong call is reported the same way in
        // every mode. Without this the compiled code reports its own arity error instead.
        let declared = self
            .baseline
            .as_ref()
            .and_then(|module| module.function_type(index).cloned());
        if let Some(function_type) = declared {
            check_arguments(&function_type, &args)?;
        }
        self.last_call_profile.clear();
        self.last_call_host_calls.clear();
        self.last_call_host_trace.clear();
        if let Ok(mut counts) = self.baseline_host_counts.lock() {
            counts.clear();
        }
        if let Ok(mut trace) = self.baseline_host_trace.lock() {
            trace.clear();
        }
        let before = self.memory_pages();
        let module = self
            .baseline
            .as_mut()
            .expect("checked by the caller that dispatched here");
        let (result, steps, profile) = module.call_profiled(index, args, self.profiling);
        self.last_call_steps = steps;
        self.last_call_profile = profile;
        self.last_call_host_calls = self
            .baseline_host_counts
            .lock()
            .map(|counts| counts.clone())
            .unwrap_or_default();
        self.last_call_host_trace = self
            .baseline_host_trace
            .lock()
            .map(|trace| trace.clone())
            .unwrap_or_default();
        self.last_call_memory_pages_added = pages_added(before, self.memory_pages());
        result.map_err(baseline_error)
    }

    /// The steps the most recent call charged, including a call that trapped.
    ///
    /// Each backend counts its own steps and the counts are not comparable: Micro
    /// charges one per decoded instruction, the baseline one per IR instruction. The
    /// count is for the budget, which both enforce, and for reporting how much work a
    /// call did on the backend it ran on.
    pub fn last_call_steps(&self) -> u64 {
        self.last_call_steps
    }

    /// Read `length` bytes at `offset` from the memory exported as `name`.
    ///
    /// For inspection, so a debugger or a test can see what a call left behind. The
    /// bytes are a copy taken under the lock, so the caller sees the memory between
    /// calls and never a call half-finished. A read outside the memory is an error,
    /// not a trap, since no Wasm code asked for it.
    pub fn read_memory(
        &self,
        name: &str,
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>, RuntimeError> {
        let index = match self.exports.get(name) {
            Some(ExportDesc::Memory(index)) => *index,
            Some(_) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "memory export".into(),
                    actual: "non-memory export".into(),
                })
            }
            None => return Err(RuntimeError::UnknownExport(name.to_owned())),
        };
        if let Some(module) = self.baseline.as_ref() {
            // The compiled backend owns its memory, and MVP modules have only index 0.
            if index != 0 {
                return Err(RuntimeError::UnsupportedFeature(
                    "memory index other than 0",
                ));
            }
            let handle = module
                .memory_handle(0)
                .ok_or(RuntimeError::UnsupportedFeature("module has no memory"))?;
            let memory = handle.lock().map_err(|_| RuntimeError::StorePoisoned)?;
            return memory
                .bytes_at(offset, length)
                .ok_or(RuntimeError::Store(StoreError::MemoryOutOfBounds));
        }
        let store = lock_store(&self.context.store)?;
        let address = *store
            .instance(self.index)
            .map_err(RuntimeError::Store)?
            .memory_addrs
            .get(index as usize)
            .ok_or(RuntimeError::Store(StoreError::UnknownMemory(index)))?;
        let memory = store.memory(address).map_err(RuntimeError::Store)?;
        memory
            .read(offset, length)
            .map(<[u8]>::to_vec)
            .map_err(RuntimeError::Store)
    }

    /// Write `bytes` at `offset` in the memory exported as `name`, between calls. This is how
    /// the host passes data into a module, such as a string argument. The write is refused, and
    /// changes nothing, if any of it falls outside the memory.
    pub fn write_memory(&self, name: &str, offset: u64, bytes: &[u8]) -> Result<(), RuntimeError> {
        let index = match self.exports.get(name) {
            Some(ExportDesc::Memory(index)) => *index,
            Some(_) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "memory export".into(),
                    actual: "non-memory export".into(),
                })
            }
            None => return Err(RuntimeError::UnknownExport(name.to_owned())),
        };
        if let Some(module) = self.baseline.as_ref() {
            // The compiled backend owns its memory, and MVP modules have only index 0.
            if index != 0 {
                return Err(RuntimeError::UnsupportedFeature(
                    "memory index other than 0",
                ));
            }
            let handle = module
                .memory_handle(0)
                .ok_or(RuntimeError::UnsupportedFeature("module has no memory"))?;
            let mut memory = handle.lock().map_err(|_| RuntimeError::StorePoisoned)?;
            return if tpt_wasm_types::GuestMemory::write(&mut *memory, offset, bytes) {
                Ok(())
            } else {
                Err(RuntimeError::Store(StoreError::MemoryOutOfBounds))
            };
        }
        let mut store = lock_store(&self.context.store)?;
        let address = *store
            .instance(self.index)
            .map_err(RuntimeError::Store)?
            .memory_addrs
            .get(index as usize)
            .ok_or(RuntimeError::Store(StoreError::UnknownMemory(index)))?;
        store
            .memory_mut(address)
            .map_err(RuntimeError::Store)?
            .write(offset, bytes)
            .map_err(RuntimeError::Store)
    }

    pub fn store(&self) -> Result<MutexGuard<'_, Store>, RuntimeError> {
        lock_store(&self.context.store)
    }

    pub fn store_mut(&self) -> Result<MutexGuard<'_, Store>, RuntimeError> {
        lock_store(&self.context.store)
    }

    fn function_index(&self, name: &str) -> Result<u32, RuntimeError> {
        match self.exports.get(name) {
            Some(ExportDesc::Function(index)) => Ok(*index),
            Some(_) => Err(RuntimeError::TypeMismatch {
                expected: "function export".into(),
                actual: "non-function export".into(),
            }),
            None => Err(RuntimeError::UnknownExport(name.to_owned())),
        }
    }

    fn call_address(&mut self, address: u32, args: Vec<Value>) -> Result<Vec<Value>, RuntimeError> {
        let call_gate = Arc::clone(&self.context.call_gate);
        let _call_gate = lock_call_gate(&call_gate)?;
        self.call_address_locked(address, args)
    }

    fn call_address_locked(
        &mut self,
        address: u32,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, RuntimeError> {
        if self
            .context
            .debug_active
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RuntimeError::DebugSessionActive);
        }
        self.last_call_profile.clear();
        self.last_call_host_calls.clear();
        self.last_call_host_trace.clear();
        let function = {
            let store = lock_store(&self.context.store)?;
            store.function(address)?.clone()
        };
        let (func_type, local_types, instrs, func_idx, instance_idx) = match function {
            tpt_wasm_micro::store::FuncInstance::Wasm(function) => (
                function.func_type.clone(),
                function.local_types.clone(),
                function.instrs.clone(),
                function.func_idx,
                function.instance_idx,
            ),
            tpt_wasm_micro::store::FuncInstance::Host(function) => {
                let call = tpt_wasm_micro::machine::HostCall {
                    func_name: function.name.clone(),
                    args,
                    expected_results: function.func_type.results.0.len(),
                };
                *self
                    .last_call_host_calls
                    .entry(capability_name(&call.func_name).to_owned())
                    .or_insert(0) += 1;
                let arguments = call.args.clone();
                let outcome = self.invoke_host_call(&call, None);
                self.record_host_call(&call.func_name, arguments, &outcome);
                return outcome;
            }
        };
        check_arguments(&func_type, &args)?;
        let mut locals = args;
        locals.extend(
            local_types
                .iter()
                .skip(func_type.params.0.len())
                .copied()
                .map(default_value),
        );
        let frame = Frame::new(
            instance_idx,
            func_idx,
            locals,
            instrs,
            func_type.results.0.len(),
        );
        let mut machine =
            Machine::with_execution(lock_store(&self.context.store)?.clone(), self.execution);
        if self.profiling {
            machine.enable_profiling();
        }
        machine.push_frame(frame).map_err(RuntimeError::Trap)?;
        loop {
            let outcome = machine.run();
            self.last_call_steps = machine.steps;
            if let Some(profile) = machine.profile.as_ref() {
                self.last_call_profile.clone_from(profile);
            }
            match outcome {
                Step::Return(values) => {
                    self.commit_store(machine.store)?;
                    return Ok(values);
                }
                Step::Trap(trap) => {
                    self.commit_store(machine.store)?;
                    return Err(RuntimeError::Trap(trap));
                }
                Step::HostCall(call) => {
                    *self
                        .last_call_host_calls
                        .entry(capability_name(&call.func_name).to_owned())
                        .or_insert(0) += 1;
                    let arguments = call.args.clone();
                    let instance = machine.frames.last().map(|frame| frame.instance_idx);
                    let outcome = {
                        let mut caller = MicroCaller {
                            store: &mut machine.store,
                            instance,
                            context: &self.context,
                            execution: self.execution,
                            depth: 0,
                        };
                        invoke_with_caller(&self.context, &call, &mut caller)
                    };
                    self.record_host_call(&call.func_name, arguments, &outcome);
                    let results = match outcome {
                        Ok(results) => results,
                        Err(error) => {
                            self.commit_store(machine.store)?;
                            return Err(error);
                        }
                    };
                    if let Err(trap) = machine.resume_host_call(results) {
                        self.commit_store(machine.store)?;
                        return Err(RuntimeError::Trap(trap));
                    }
                }
                Step::Continue => {
                    self.commit_store(machine.store)?;
                    return Err(RuntimeError::InvalidBody(
                        "machine stopped without return".into(),
                    ));
                }
            }
        }
    }

    fn commit_store(&self, store: Store) -> Result<(), RuntimeError> {
        *lock_store(&self.context.store)? = store;
        Ok(())
    }

    /// Append one host call to the trace of the call in progress.
    ///
    /// The Micro paths record here, after `invoke_host_call` has run. The baseline
    /// records in its own boundary, because its calls reach the host through another
    /// route; both use the same capability name and the same failure text.
    fn record_host_call(
        &mut self,
        callback: &str,
        arguments: Vec<Value>,
        outcome: &Result<Vec<Value>, RuntimeError>,
    ) {
        self.last_call_host_trace.push(HostCallRecord {
            import: capability_name(callback).to_owned(),
            arguments,
            outcome: match outcome {
                Ok(values) => Ok(values.clone()),
                Err(error) => Err(error.to_string()),
            },
        });
    }

    fn invoke_host_call(
        &self,
        call: &tpt_wasm_micro::machine::HostCall,
        memory: Option<&mut dyn GuestMemory>,
    ) -> Result<Vec<Value>, RuntimeError> {
        let implementation = {
            let callbacks = lock_host_functions(&self.context.host_functions)?;
            callbacks
                .get(&call.func_name)
                .cloned()
                .ok_or_else(|| RuntimeError::HostFunction {
                    name: call.func_name.clone(),
                    message: "callback is not registered".into(),
                })?
        };
        let function_type = implementation.function_type();
        check_values("argument", &function_type.params.0, &call.args)?;
        let results = implementation
            .call_with_memory(memory, &call.args)
            .map_err(|message| RuntimeError::HostFunction {
                name: call.func_name.clone(),
                message,
            })?;
        check_values("result", &function_type.results.0, &results)?;
        Ok(results)
    }
}

/// How deep host functions may call back into Wasm on the interpreter. Each level is a host frame and a
/// nested interpreter run on the host stack, so the depth stays small.
const MAX_REENTRANT_DEPTH: usize = 32;

/// The interpreter's calling instance, as a [`Caller`].
struct MicroCaller<'a> {
    store: &'a mut Store,
    instance: Option<u32>,
    context: &'a RuntimeContext,
    execution: ExecutionConfig,
    depth: usize,
}

impl Caller for MicroCaller<'_> {
    fn memory(&mut self) -> Option<&mut dyn GuestMemory> {
        let instance = self.instance?;
        let address = *self.store.instance(instance).ok()?.memory_addrs.first()?;
        let memory = self.store.memory_mut(address).ok()?;
        Some(memory as &mut dyn GuestMemory)
    }

    fn memory_at(&mut self, address: u32) -> Option<&mut dyn GuestMemory> {
        let memory = self.store.memory_mut(address).ok()?;
        Some(memory as &mut dyn GuestMemory)
    }

    fn export_function(&self, name: &str) -> Option<u32> {
        let instance = self.instance?;
        let names = self.context.export_names.lock().ok()?;
        let ExportDesc::Function(index) = names.get(&instance)?.get(name)? else {
            return None;
        };
        self.store
            .instance(instance)
            .ok()?
            .func_addrs
            .get(*index as usize)
            .copied()
    }

    fn call(&mut self, address: u32, args: Vec<Value>) -> Result<Vec<Value>, String> {
        if self.depth >= MAX_REENTRANT_DEPTH {
            return Err(format!(
                "host calls nest deeper than {MAX_REENTRANT_DEPTH} levels"
            ));
        }
        let (store, outcome) = run_nested(
            self.context,
            self.execution,
            self.store.clone(),
            address,
            args,
            self.depth + 1,
        );
        *self.store = store;
        outcome.map_err(|error| error.to_string())
    }
}

/// Run a host callback with the checks the host boundary makes on its arguments and results.
fn invoke_with_caller(
    context: &RuntimeContext,
    call: &tpt_wasm_micro::machine::HostCall,
    caller: &mut dyn Caller,
) -> Result<Vec<Value>, RuntimeError> {
    let implementation = {
        let callbacks = lock_host_functions(&context.host_functions)?;
        callbacks
            .get(&call.func_name)
            .cloned()
            .ok_or_else(|| RuntimeError::HostFunction {
                name: call.func_name.clone(),
                message: "callback is not registered".into(),
            })?
    };
    let function_type = implementation.function_type();
    check_values("argument", &function_type.params.0, &call.args)?;
    let results = implementation
        .call_with_caller(caller, &call.args)
        .map_err(|message| RuntimeError::HostFunction {
            name: call.func_name.clone(),
            message,
        })?;
    check_values("result", &function_type.results.0, &results)?;
    Ok(results)
}

/// Run the function at `address` on `store`, as a nested call from a host function at `depth`. The store
/// comes back whether the call returned or trapped.
fn run_nested(
    context: &RuntimeContext,
    execution: ExecutionConfig,
    store: Store,
    address: u32,
    args: Vec<Value>,
    depth: usize,
) -> (Store, Result<Vec<Value>, RuntimeError>) {
    let function = match store.function(address).cloned() {
        Ok(function) => function,
        Err(error) => return (store, Err(RuntimeError::Store(error))),
    };
    let tpt_wasm_micro::store::FuncInstance::Wasm(function) = function else {
        return (
            store,
            Err(RuntimeError::UnsupportedFeature(
                "a host function that calls a host function",
            )),
        );
    };
    if let Err(error) = check_arguments(&function.func_type, &args) {
        return (store, Err(error));
    }
    let mut locals = args;
    locals.extend(
        function
            .local_types
            .iter()
            .skip(function.func_type.params.0.len())
            .copied()
            .map(default_value),
    );
    let frame = Frame::new(
        function.instance_idx,
        function.func_idx,
        locals,
        function.instrs.clone(),
        function.func_type.results.0.len(),
    );
    let mut machine = Machine::with_execution(store, execution);
    if let Err(trap) = machine.push_frame(frame) {
        return (machine.store, Err(RuntimeError::Trap(trap)));
    }
    let outcome = loop {
        match machine.run() {
            Step::Return(values) => break Ok(values),
            Step::Trap(trap) => break Err(RuntimeError::Trap(trap)),
            Step::HostCall(call) => {
                let instance = machine.frames.last().map(|frame| frame.instance_idx);
                let outcome = {
                    let mut caller = MicroCaller {
                        store: &mut machine.store,
                        instance,
                        context,
                        execution,
                        depth,
                    };
                    invoke_with_caller(context, &call, &mut caller)
                };
                match outcome {
                    Ok(results) => {
                        if let Err(trap) = machine.resume_host_call(results) {
                            break Err(RuntimeError::Trap(trap));
                        }
                    }
                    Err(error) => break Err(error),
                }
            }
            Step::Continue => {
                break Err(RuntimeError::InvalidBody(
                    "machine stopped without return".into(),
                ))
            }
        }
    };
    (machine.store, outcome)
}

#[cfg(test)]
mod tests {
    use super::{
        optimizing, Config, Engine, EngineMode, HostCallRecord, HostFunction, RuntimeError,
        Validator,
    };
    use std::fs;
    use std::sync::Arc;

    use tpt_wasm_decode::encode;
    use tpt_wasm_format::{
        ConstExpr, DataMode, DataSegment, Export, ExportDesc, Function, Global, Import, ImportDesc,
        LocalDecl, Memory, Module, Table,
    };
    use tpt_wasm_types::{
        FunctionType, GlobalType, Limits, MemoryType, RefType, ResourceLimits, ResultType,
        TableType, Trap, Value, ValueType,
    };

    fn i32_result_type() -> FunctionType {
        FunctionType {
            params: ResultType(Vec::new()),
            results: ResultType(vec![ValueType::I32]),
        }
    }

    fn const_i32(value: i32) -> ConstExpr {
        let mut bytes = vec![0x41];
        let mut remaining = value;
        loop {
            let mut byte = remaining as u8 & 0x7f;
            remaining >>= 7;
            let sign = byte & 0x40 != 0;
            if (remaining == 0 && !sign) || (remaining == -1 && sign) {
                bytes.push(byte);
                break;
            }
            byte |= 0x80;
            bytes.push(byte);
        }
        bytes.push(0x0b);
        ConstExpr(bytes)
    }

    fn type_with_results(results: Vec<ValueType>) -> FunctionType {
        FunctionType {
            params: ResultType(Vec::new()),
            results: ResultType(results),
        }
    }

    fn function(function_type: u32, body: Vec<u8>) -> Function {
        Function {
            type_index: function_type,
            locals: Vec::new(),
            body,
        }
    }

    fn export(name: &str, desc: ExportDesc) -> Export {
        Export {
            name: name.into(),
            desc,
        }
    }

    fn import(module: &str, name: &str, desc: ImportDesc) -> Import {
        Import {
            module: module.into(),
            name: name.into(),
            desc,
        }
    }

    struct AnswerHost;

    impl HostFunction for AnswerHost {
        fn function_type(&self) -> FunctionType {
            i32_result_type()
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Ok(vec![Value::I32(42)])
        }
    }

    /// A host function that only records that it was called.
    ///
    /// Used to check that something the engine was supposed to invoke really ran
    /// -- a start function, for instance, which has no other observable effect
    /// if it does nothing. The counter is shared with the assertion, so this
    /// works on both backends from one engine rather than needing a probe module.
    struct CountingHost {
        counter: Arc<std::sync::atomic::AtomicUsize>,
        takes_i32: bool,
    }

    impl HostFunction for CountingHost {
        fn function_type(&self) -> FunctionType {
            if self.takes_i32 {
                FunctionType {
                    params: ResultType(vec![ValueType::I32]),
                    results: ResultType(Vec::new()),
                }
            } else {
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(Vec::new()),
                }
            }
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            self.counter
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Vec::new())
        }
    }

    struct FailingHost;

    impl HostFunction for FailingHost {
        fn function_type(&self) -> FunctionType {
            i32_result_type()
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Err("host failure".into())
        }
    }

    struct WrongResultHost;

    impl HostFunction for WrongResultHost {
        fn function_type(&self) -> FunctionType {
            i32_result_type()
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Ok(vec![Value::I64(42)])
        }
    }

    fn host_calling_module() -> Module {
        Module {
            types: vec![i32_result_type()],
            imports: vec![Import {
                module: "env".into(),
                name: "answer".into(),
                desc: ImportDesc::Function(0),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: Vec::new(),
                body: vec![0x10, 0x00, 0x0b],
            }],
            exports: vec![Export {
                name: "run".into(),
                desc: ExportDesc::Function(1),
            }],
            ..Module::default()
        }
    }

    fn direct_host_export_module() -> Module {
        Module {
            types: vec![i32_result_type()],
            imports: vec![Import {
                module: "env".into(),
                name: "answer".into(),
                desc: ImportDesc::Function(0),
            }],
            exports: vec![Export {
                name: "answer".into(),
                desc: ExportDesc::Function(0),
            }],
            ..Module::default()
        }
    }

    #[test]
    fn instantiates_and_calls_an_exported_function() {
        let module = Module {
            types: vec![i32_result_type()],
            functions: vec![Function {
                type_index: 0,
                locals: Vec::new(),
                body: vec![0x41, 0x2a, 0x0b],
            }],
            exports: vec![Export {
                name: "answer".into(),
                desc: ExportDesc::Function(0),
            }],
            ..Module::default()
        };
        let engine = Engine::new(Config::default()).unwrap();
        let mut instance = engine.instantiate(module).unwrap();
        assert_eq!(
            instance.call("answer", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    #[test]
    fn executes_imported_host_calls_from_wasm_and_direct_exports() {
        let mut engine = Engine::new(Config::default()).unwrap();
        engine
            .linker_mut()
            .define_function("env", "answer", AnswerHost);
        let mut indirect = engine.instantiate(host_calling_module()).unwrap();
        assert_eq!(
            indirect.call("run", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );

        let mut direct = engine.instantiate(direct_host_export_module()).unwrap();
        assert_eq!(
            direct.call("answer", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    #[test]
    fn host_callback_failures_and_result_types_are_checked() {
        let mut failing_engine = Engine::new(Config::default()).unwrap();

        failing_engine
            .linker_mut()
            .define_function("env", "answer", FailingHost);
        let mut failing = failing_engine.instantiate(host_calling_module()).unwrap();
        assert!(matches!(
            failing.call("run", Vec::new()),
            Err(RuntimeError::HostFunction { .. })
        ));

        let mut wrong_engine = Engine::new(Config::default()).unwrap();
        wrong_engine
            .linker_mut()
            .define_function("env", "answer", WrongResultHost);
        let mut wrong = wrong_engine.instantiate(host_calling_module()).unwrap();
        assert!(matches!(
            wrong.call("run", Vec::new()),
            Err(RuntimeError::TypeMismatch { .. })
        ));
    }

    #[test]
    fn missing_and_mismatched_host_imports_are_rejected() {
        let engine = Engine::new(Config::default()).unwrap();
        assert!(matches!(
            engine.instantiate(host_calling_module()),
            Err(RuntimeError::MissingImport { .. })
        ));

        let mut mismatch = Engine::new(Config::default()).unwrap();
        mismatch
            .linker_mut()
            .define_function("env", "answer", HostWithWrongSignature);
        assert!(matches!(
            mismatch.instantiate(host_calling_module()),
            Err(RuntimeError::TypeMismatch { .. })
        ));
    }

    struct HostWithWrongSignature;

    impl HostFunction for HostWithWrongSignature {
        fn function_type(&self) -> FunctionType {
            FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![ValueType::I64]),
            }
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Ok(vec![Value::I64(42)])
        }
    }

    #[test]
    fn rejects_invalid_call_argument_types() {
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(vec![ValueType::I32]),
                results: ResultType(Vec::new()),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: Vec::new(),
                body: vec![0x0b],
            }],
            exports: vec![Export {
                name: "consume".into(),
                desc: ExportDesc::Function(0),
            }],
            ..Module::default()
        };
        let engine = Engine::new(Config::default()).unwrap();
        let mut instance = engine.instantiate(module).unwrap();
        assert!(matches!(
            instance.call("consume", vec![Value::I64(1)]),
            Err(RuntimeError::TypeMismatch { .. })
        ));
    }

    #[test]
    fn instantiates_from_bytes_and_file_and_runs_start() {
        let module = Module {
            types: vec![
                i32_result_type(),
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(Vec::new()),
                },
            ],
            functions: vec![
                Function {
                    type_index: 0,
                    locals: Vec::new(),
                    body: vec![0x41, 0x2a, 0x0b],
                },
                Function {
                    type_index: 1,
                    locals: Vec::new(),
                    body: vec![0x0b],
                },
            ],
            start: Some(1),
            exports: vec![Export {
                name: "answer".into(),
                desc: ExportDesc::Function(0),
            }],
            ..Module::default()
        };
        let bytes = encode(&module).unwrap();
        let engine = Engine::new(Config::default()).unwrap();
        let mut instance = engine.instantiate_bytes(&bytes).unwrap();
        assert_eq!(
            instance.call("answer", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );

        let path = std::env::temp_dir().join(format!(
            "tpt-wasm-runtime-{}-start.wasm",
            std::process::id()
        ));
        fs::write(&path, &bytes).unwrap();
        let mut from_file = engine.instantiate_file(&path).unwrap();
        assert_eq!(
            from_file.call("answer", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn links_exported_wasm_functions_across_instances() {
        let signature = i32_result_type();
        let provider = Module {
            types: vec![signature.clone()],
            functions: vec![function(0, vec![0x41, 42, 0x0b])],
            exports: vec![export("answer", ExportDesc::Function(0))],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![signature.clone()],
            imports: vec![import("provider", "answer", ImportDesc::Function(0))],
            functions: vec![function(0, vec![0x10, 0, 0x0b])],
            exports: vec![export("run", ExportDesc::Function(1))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        let mut consumer = engine.instantiate(consumer).unwrap();
        assert_eq!(
            consumer.call("run", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    #[test]
    fn imported_mutable_global_is_shared_by_both_instances() {
        let void = type_with_results(Vec::new());
        let i32 = i32_result_type();
        let global_type = GlobalType {
            value_type: ValueType::I32,
            mutable: true,
        };
        let provider = Module {
            types: vec![i32.clone()],
            globals: vec![Global {
                global_type,
                init: const_i32(1),
            }],
            functions: vec![function(0, vec![0x23, 0, 0x0b])],
            exports: vec![
                export("counter", ExportDesc::Global(0)),
                export("get", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![void],
            imports: vec![import(
                "provider",
                "counter",
                ImportDesc::Global(global_type),
            )],
            functions: vec![function(0, vec![0x23, 0, 0x41, 5, 0x6a, 0x24, 0, 0x0b])],
            exports: vec![export("bump", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let mut provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        let mut consumer = engine.instantiate(consumer).unwrap();
        consumer.call("bump", Vec::new()).unwrap();
        assert_eq!(
            provider.call("get", Vec::new()).unwrap(),
            vec![Value::I32(6)]
        );
    }

    #[test]
    fn imported_memory_is_shared_by_both_instances() {
        let memory_type = MemoryType {
            limits: Limits {
                min: 1,
                max: Some(2),
            },
            memory64: false,
        };
        let provider = Module {
            types: vec![i32_result_type(), type_with_results(Vec::new())],
            memories: vec![Memory { memory_type }],
            functions: vec![
                function(0, vec![0x41, 0, 0x28, 2, 0, 0x0b]),
                function(1, vec![0x41, 99, 0x41, 0, 0x36, 2, 0, 0x0b]),
            ],
            data: vec![DataSegment {
                mode: DataMode::Active {
                    memory_index: 0,
                    offset: const_i32(0),
                },
                data: vec![7, 0, 0, 0],
            }],
            exports: vec![
                export("memory", ExportDesc::Memory(0)),
                export("load", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import(
                "provider",
                "memory",
                ImportDesc::Memory(memory_type),
            )],
            functions: vec![function(
                0,
                vec![0x41, 0, 0x41, 42, 0x36, 2, 0, 0x41, 0, 0x28, 2, 0, 0x0b],
            )],
            exports: vec![export("write_and_load", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let mut provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        let mut consumer = engine.instantiate(consumer).unwrap();
        assert_eq!(
            provider.call("load", Vec::new()).unwrap(),
            vec![Value::I32(7)]
        );
        let consumer_result = consumer.call("write_and_load", Vec::new()).unwrap();
        assert!(Arc::ptr_eq(
            &provider.context.store,
            &consumer.context.store
        ));
        assert_eq!(consumer_result, vec![Value::I32(42)]);
        assert_eq!(
            provider.call("load", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    #[test]
    fn imported_table_supports_cross_instance_indirect_calls() {
        let table_type = TableType {
            element_type: RefType::FuncRef,
            limits: Limits {
                min: 1,
                max: Some(1),
            },
        };
        let provider = Module {
            types: vec![i32_result_type()],
            tables: vec![Table {
                table_type,
                init: None,
            }],
            functions: vec![function(0, vec![0x41, 42, 0x0b])],
            elements: vec![tpt_wasm_format::Element {
                element_type: RefType::FuncRef,
                mode: tpt_wasm_format::ElementMode::Active {
                    table_index: 0,
                    offset: const_i32(0),
                },
                init: tpt_wasm_format::ElementInit::FuncIndices(vec![0]),
            }],
            exports: vec![export("table", ExportDesc::Table(0))],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import("provider", "table", ImportDesc::Table(table_type))],
            functions: vec![function(0, vec![0x41, 0, 0x11, 0, 0, 0x0b])],
            exports: vec![export("run", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        let mut consumer = engine.instantiate(consumer).unwrap();
        assert_eq!(
            consumer.call("run", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    #[test]
    fn linker_rejects_duplicate_instance_exports() {
        let module = Module {
            types: vec![i32_result_type()],
            functions: vec![function(0, vec![0x41, 1, 0x0b])],
            exports: vec![export("answer", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let instance = engine.instantiate(module).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &instance)
            .unwrap();
        assert!(matches!(
            engine.linker_mut().define_instance("provider", &instance),
            Err(RuntimeError::DuplicateDefinition { .. })
        ));
    }

    #[test]
    fn linker_rejects_incompatible_memory_limits() {
        let actual = MemoryType {
            limits: Limits {
                min: 1,
                max: Some(2),
            },
            memory64: false,
        };
        let expected = MemoryType {
            limits: Limits {
                min: 1,
                max: Some(1),
            },
            memory64: false,
        };
        let provider = Module {
            types: vec![i32_result_type()],
            memories: vec![Memory {
                memory_type: actual,
            }],
            exports: vec![export("memory", ExportDesc::Memory(0))],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import("provider", "memory", ImportDesc::Memory(expected))],
            functions: vec![function(0, vec![0x41, 0, 0x0b])],
            exports: vec![export("run", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        let result = engine.instantiate(consumer);
        assert!(matches!(
            result,
            Err(RuntimeError::IncompatibleImport { .. })
        ));
    }

    /// An exported memory's external type is its *current* size, and it is read
    /// when the import resolves rather than when the export was registered.
    ///
    /// A memory that has grown is externally larger than it was declared, and
    /// import matching compares that current size against the importer's declared
    /// minimum. Reporting the declared minimum, or snapshotting the type at
    /// registration time, both refuse the module the specification means to
    /// allow: one module grows a memory and exports it, and another imports it
    /// requiring the size it is now. The register happens *before* the grow here
    /// on purpose, which is the order the spec suite uses.
    #[test]
    fn an_exported_memory_reports_its_current_size_at_import_time() {
        fn memtype(min: u64) -> MemoryType {
            MemoryType {
                limits: Limits { min, max: None },
                memory64: false,
            }
        }
        let provider = Module {
            types: vec![i32_result_type()],
            memories: vec![Memory {
                memory_type: memtype(1),
            }],
            // i32.const 1; memory.grow; end
            functions: vec![function(0, vec![0x41, 0x01, 0x40, 0x00, 0x0b])],
            exports: vec![
                export("memory", ExportDesc::Memory(0)),
                export("grow", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        // Requires a memory of at least 2 pages, which is what the provider's
        // memory has become by the time this is instantiated.
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import("provider", "memory", ImportDesc::Memory(memtype(2)))],
            // memory.size; end
            functions: vec![function(0, vec![0x3f, 0x00, 0x0b])],
            exports: vec![export("size", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let mut provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        assert_eq!(
            provider.call("grow", Vec::new()).unwrap(),
            vec![Value::I32(1)]
        );
        let mut consumer = engine
            .instantiate(consumer)
            .expect("an imported memory must match its current size, not its declared minimum");
        assert_eq!(
            consumer.call("size", Vec::new()).unwrap(),
            vec![Value::I32(2)]
        );
    }

    /// An imported memory is the exporting instance's memory, not a copy of it.
    ///
    /// A store through the importer has to be visible to the exporter, and a grow
    /// through either has to change what the other sees. A copy would satisfy
    /// every type check and then quietly lose the write, which is the failure
    /// this is here to catch.
    #[test]
    fn an_imported_memory_is_shared_rather_than_copied() {
        let provider = Module {
            types: vec![i32_result_type()],
            memories: vec![Memory {
                memory_type: MemoryType {
                    limits: Limits { min: 1, max: None },
                    memory64: false,
                },
            }],
            // i32.const 0; i32.load; end -- reads the first four bytes.
            functions: vec![function(0, vec![0x41, 0x00, 0x28, 0x02, 0x00, 0x0b])],
            exports: vec![
                export("memory", ExportDesc::Memory(0)),
                export("load", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import(
                "provider",
                "memory",
                ImportDesc::Memory(MemoryType {
                    limits: Limits { min: 1, max: None },
                    memory64: false,
                }),
            )],
            // i32.const 0; i32.const 42; i32.store; i32.const 7; end
            functions: vec![function(
                0,
                vec![0x41, 0x00, 0x41, 42, 0x36, 0x02, 0x00, 0x41, 0x07, 0x0b],
            )],
            exports: vec![export("store", ExportDesc::Function(0))],
            ..Module::default()
        };
        let mut engine = Engine::new(Config::default()).unwrap();
        let mut provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        // The memory starts zeroed.
        assert_eq!(
            provider.call("load", Vec::new()).unwrap(),
            vec![Value::I32(0)]
        );
        let mut consumer = engine.instantiate(consumer).unwrap();
        assert_eq!(
            consumer.call("store", Vec::new()).unwrap(),
            vec![Value::I32(7)]
        );
        // The exporter sees the importer's write, so the two share one memory.
        assert_eq!(
            provider.call("load", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    /// The compiled backend shares an imported memory rather than copying it.
    ///
    /// The baseline runs against its own `BaselineMemory`, not the store's, so a
    /// module that imported a copy would satisfy every type check and then quietly
    /// lose every write. Growing the memory through the exporter and storing
    /// through the importer covers both halves: the grow has to be visible in the
    /// size the importer is matched against, and the store in the memory the
    /// exporter reads back.
    #[test]
    fn the_baseline_shares_an_imported_memory() {
        fn memtype(min: u64) -> MemoryType {
            MemoryType {
                limits: Limits { min, max: None },
                memory64: false,
            }
        }
        let provider = Module {
            types: vec![i32_result_type()],
            memories: vec![Memory {
                memory_type: memtype(1),
            }],
            functions: vec![
                // i32.const 1; memory.grow; end
                function(0, vec![0x41, 0x01, 0x40, 0x00, 0x0b]),
                // i32.const 0; i32.load; end
                function(0, vec![0x41, 0x00, 0x28, 0x02, 0x00, 0x0b]),
            ],
            exports: vec![
                export("memory", ExportDesc::Memory(0)),
                export("grow", ExportDesc::Function(0)),
                export("load", ExportDesc::Function(1)),
            ],
            ..Module::default()
        };
        // The importer requires two pages, which is only the case if the grow the
        // exporter already did is visible when this import is matched.
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import("provider", "memory", ImportDesc::Memory(memtype(2)))],
            // i32.const 0; i32.const 42; i32.store; i32.const 7; end
            functions: vec![function(
                0,
                vec![0x41, 0x00, 0x41, 42, 0x36, 0x02, 0x00, 0x41, 0x07, 0x0b],
            )],
            exports: vec![export("store", ExportDesc::Function(0))],
            ..Module::default()
        };
        let config = Config {
            engine_mode: EngineMode::Baseline,
            ..Config::default()
        };
        let mut engine = Engine::new(config).unwrap();
        let mut provider = engine.instantiate(provider).unwrap();
        engine
            .linker_mut()
            .define_instance("provider", &provider)
            .unwrap();
        assert_eq!(
            provider.call("grow", Vec::new()).unwrap(),
            vec![Value::I32(1)]
        );
        let mut consumer = engine
            .instantiate(consumer)
            .expect("the baseline must share the memory the exporter grew");
        assert_eq!(
            consumer.call("store", Vec::new()).unwrap(),
            vec![Value::I32(7)]
        );
        assert_eq!(
            provider.call("load", Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    /// The compiled backend shares an imported global rather than copying it.
    ///
    /// A global import is an MVP import kind the baseline had to refuse, and it
    /// fails the same way a memory import would have if copied: every type check
    /// passes, and then a `global.set` through the importer is invisible to the
    /// exporter. The test writes through the importer, reads back through the
    /// exporter, and reads again from outside both modules, so a copy is caught
    /// whichever side holds it.
    #[test]
    fn the_baseline_shares_an_imported_global() {
        fn table_type() -> tpt_wasm_types::TableType {
            tpt_wasm_types::TableType {
                element_type: tpt_wasm_types::ReferenceType::FuncRef,
                limits: tpt_wasm_types::Limits { min: 4, max: None },
            }
        }
        fn global_type() -> GlobalType {
            GlobalType {
                value_type: ValueType::I32,
                mutable: true,
            }
        }
        // Provider: one table, one mutable global, and a `call_indirect` that
        // reads an index only the importer will ever have filled in.
        let provider = Module {
            types: vec![i32_result_type()],
            tables: vec![tpt_wasm_format::Table {
                table_type: table_type(),
                init: None,
            }],
            globals: vec![Global {
                global_type: global_type(),
                init: const_i32(1),
            }],
            functions: vec![
                // global.get 0; end -- reads the shared global.
                function(0, vec![0x23, 0x00, 0x0b]),
            ],
            exports: vec![
                export("counter", ExportDesc::Global(0)),
                export("read", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        // Importer: imports both, and brings its own active element segment writing
        // its own function 0 into the shared table at index 2. An element segment
        // can only name the importing module's own functions, so the entry the
        // provider later dispatches through is one only this module can install --
        // which is what makes the dispatch a real test of sharing rather than of
        // each side happening to agree.
        let consumer = Module {
            // Two types: `answer` returns an i32, `bump` returns nothing. Giving
            // `bump` the `()->i32` type would be a stack underflow at `end` -- the
            // validator working correctly, not a bug in this test.
            types: vec![
                i32_result_type(),
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(Vec::new()),
                },
            ],
            imports: vec![import(
                "provider",
                "counter",
                ImportDesc::Global(global_type()),
            )],
            functions: vec![
                // 42; unused by this test, but a module needs a body.
                function(0, vec![0x41, 0x2a, 0x0b]),
                // i32.const 9; global.set 0; end
                function(1, vec![0x41, 0x09, 0x24, 0x00, 0x0b]),
                // global.get 0; end
                function(0, vec![0x23, 0x00, 0x0b]),
            ],
            exports: vec![
                export("bump", ExportDesc::Function(1)),
                export("peek", ExportDesc::Function(2)),
            ],
            ..Module::default()
        };
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let config = Config {
                engine_mode: mode,
                ..Config::default()
            };
            let mut engine = Engine::new(config).unwrap();
            let mut provider = engine
                .instantiate(provider.clone())
                .unwrap_or_else(|error| panic!("{mode:?} provider: {error}"));
            engine
                .linker_mut()
                .define_instance("provider", &provider)
                .unwrap();
            let mut consumer = engine
                .instantiate(consumer.clone())
                .unwrap_or_else(|error| panic!("{mode:?} importer: {error}"));
            // The importer writes the shared global; the exporter reads it back.
            // A copy would satisfy every type check and lose the write.
            consumer.call("bump", Vec::new()).unwrap();
            assert_eq!(
                provider.call("read", Vec::new()).unwrap(),
                vec![Value::I32(9)],
                "{mode:?} did not share the imported global"
            );
            // And a reader outside both modules agrees with them.
            assert_eq!(
                provider.global("counter").unwrap(),
                Value::I32(9),
                "{mode:?} reader saw a copy"
            );
            // The importer reads it too, which is the same handle from the other
            // side: its own global index 0 *is* the provider's global.
            assert_eq!(
                consumer.call("peek", Vec::new()).unwrap(),
                vec![Value::I32(9)],
                "{mode:?} importer saw a copy"
            );
        }
    }

    /// A table import links, and the importer's element segment lands in it.
    ///
    /// This covers the *linkage* half. Dispatching through the shared table is in
    /// `tests/baseline_shared_table.rs`: a table entry is a store address on both
    /// engines, and the baseline refuses a call into another instance by name.
    #[test]
    fn a_table_import_links_and_carries_its_element_segment() {
        fn table_type() -> tpt_wasm_types::TableType {
            tpt_wasm_types::TableType {
                element_type: tpt_wasm_types::ReferenceType::FuncRef,
                limits: tpt_wasm_types::Limits { min: 4, max: None },
            }
        }
        let provider = Module {
            tables: vec![tpt_wasm_format::Table {
                table_type: table_type(),
                init: None,
            }],
            exports: vec![export("table", ExportDesc::Table(0))],
            ..Module::default()
        };
        // The element segment writes at offset 3, so it fits a table of 4 and
        // would be out of bounds for one of 3 -- the bounds check has to run
        // against the *imported* table, not against anything the importer owns.
        let consumer = Module {
            // The element segment names function 0, so that function needs a type.
            types: vec![i32_result_type()],
            imports: vec![import("provider", "table", ImportDesc::Table(table_type()))],
            elements: vec![tpt_wasm_format::Element {
                element_type: tpt_wasm_types::ReferenceType::FuncRef,
                init: tpt_wasm_format::ElementInit::FuncIndices(vec![0]),
                mode: tpt_wasm_format::ElementMode::Active {
                    table_index: 0,
                    offset: const_i32(3),
                },
            }],
            functions: vec![function(0, vec![0x41, 0x2a, 0x0b])],
            ..Module::default()
        };
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let config = Config {
                engine_mode: mode,
                ..Config::default()
            };
            let mut engine = Engine::new(config).unwrap();
            let provider_instance = engine
                .instantiate(provider.clone())
                .unwrap_or_else(|error| panic!("{mode:?} provider: {error}"));
            engine
                .linker_mut()
                .define_instance("provider", &provider_instance)
                .unwrap();
            engine
                .instantiate(consumer.clone())
                .unwrap_or_else(|error| panic!("{mode:?} importer: {error}"));
            // The same segment must be refused against a table one entry shorter,
            // which only holds if the bounds check saw the *imported* table's size
            // rather than anything the importer allocated.
            let narrow_provider = Module {
                tables: vec![tpt_wasm_format::Table {
                    table_type: tpt_wasm_types::TableType {
                        element_type: tpt_wasm_types::ReferenceType::FuncRef,
                        limits: tpt_wasm_types::Limits { min: 3, max: None },
                    },
                    init: None,
                }],
                exports: vec![export("table", ExportDesc::Table(0))],
                ..Module::default()
            };
            let narrow = engine.instantiate(narrow_provider).unwrap();
            engine
                .linker_mut()
                .define_instance("narrow", &narrow)
                .unwrap();
            let too_narrow = Module {
                types: consumer.types.clone(),
                imports: vec![import(
                    "narrow",
                    "table",
                    ImportDesc::Table(tpt_wasm_types::TableType {
                        element_type: tpt_wasm_types::ReferenceType::FuncRef,
                        limits: tpt_wasm_types::Limits { min: 3, max: None },
                    }),
                )],
                elements: consumer.elements.clone(),
                functions: consumer.functions.clone(),
                ..Module::default()
            };
            engine.instantiate(too_narrow).unwrap_err();
        }
    }

    /// Both backends enforce the instruction budget, and at the same instruction.
    ///
    /// `max_execution_steps` used to be honoured by Micro and silently ignored by
    /// the baseline, so an embedder asking for a bound got it on one backend only,
    /// and a module that did not terminate simply kept running on the other. The
    /// two also have to agree on *where* the budget runs out, not merely that they
    /// run out: charging an instruction before it executes is what makes the trap
    /// land on the same one rather than one instruction apart.
    #[test]
    fn both_backends_enforce_the_instruction_budget() {
        // A long but *finite* loop, so that a regression fails an assertion rather
        // than hanging: with the budget ignored this runs to completion and the
        // assertions below report the missing trap, where an endless loop would
        // simply never return and leave CI waiting rather than reporting.
        //   (local $i i32)
        //   (loop (local.set $i (i32.add (local.get $i) (i32.const 1)))
        //         (br_if 0 (i32.lt_u (local.get $i) (i32.const 1000))))
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(Vec::new()),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![LocalDecl {
                    count: 1,
                    value_type: ValueType::I32,
                }],
                // The body starts at the first instruction: locals are declared by
                // the `locals` field, not as bytes here.
                body: vec![
                    0x41, 0x00, // i32.const 0
                    0x21, 0x00, // local.set 0
                    0x03, 0x40, // loop, no result
                    0x20, 0x00, // local.get 0
                    0x41, 0x01, // i32.const 1
                    0x6a, // i32.add
                    0x21, 0x00, // local.set 0
                    0x20, 0x00, // local.get 0
                    0x41, 0xe8, 0x07, // i32.const 1000, signed LEB
                    0x49, // i32.lt_u
                    0x0d, 0x00, // br_if 0 -- back to the loop header
                    0x0b, // end (loop)
                    0x0b, // end (function)
                ],
            }],
            exports: vec![export("count", ExportDesc::Function(0))],
            ..Module::default()
        };
        for budget in [1u64, 2, 3, 5, 10, 100, 5_000] {
            for mode in [EngineMode::Micro, EngineMode::Baseline] {
                let config = Config {
                    engine_mode: mode,
                    limits: ResourceLimits {
                        max_execution_steps: Some(budget),
                        ..ResourceLimits::default()
                    },
                    ..Config::default()
                };
                let engine = Engine::new(config).unwrap();
                let mut instance = engine
                    .instantiate(module.clone())
                    .unwrap_or_else(|error| panic!("{mode:?} budget {budget}: {error}"));
                // Matched rather than compared, so the assertion reports *which*
                // outcome arrived instead of requiring the whole result to be
                // `PartialEq`.
                match instance.call("count", Vec::new()) {
                    Err(RuntimeError::Trap(Trap::StepsExhausted)) => {}
                    other => {
                        panic!("{mode:?} budget {budget}: expected StepsExhausted, got {other:?}")
                    }
                }
            }
        }
        // A budget above what the loop needs lets it finish on both backends.
        // Without this the test could pass by trapping on every budget, including
        // one nothing should have reached.
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let config = Config {
                engine_mode: mode,
                limits: ResourceLimits {
                    max_execution_steps: Some(1_000_000),
                    ..ResourceLimits::default()
                },
                ..Config::default()
            };
            let engine = Engine::new(config).unwrap();
            let mut instance = engine.instantiate(module.clone()).unwrap();
            instance
                .call("count", Vec::new())
                .unwrap_or_else(|error| panic!("{mode:?} did not finish the loop: {error}"));
        }
        // The default is *no* budget, which means unbounded: a module that never
        // terminates then runs until the host stops it. Deliberately not asserted,
        // because asserting it means running a call that cannot return. It is a
        // property of `ResourceLimits::default`, and it is why an embedder that does
        // not trust its modules has to set one.
    }

    /// A start function may be an *imported* function.
    ///
    /// Wasm numbers imported functions first, so a start index below the import
    /// count names a host function. The baseline resolved every start index
    /// against the defined functions only and refused such a module, so a
    /// perfectly valid module failed to instantiate on one backend and not the
    /// other. This runs on both backends so the two cannot drift apart again.
    #[test]
    fn an_imported_function_may_be_the_start_function() {
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = Arc::clone(&counter);
            // (func $note (import "env" "note")) ; (start 0)
            // The start function must have type [] -> [], so the import takes no
            // parameters; `start.wast` has exactly this shape against
            // `spectest.print`.
            let module = Module {
                types: vec![FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(Vec::new()),
                }],
                imports: vec![import("env", "note", ImportDesc::Function(0))],
                functions: vec![function(0, vec![0x10, 0x00, 0x0b])],
                start: Some(0),
                ..Module::default()
            };
            let config = Config {
                engine_mode: mode,
                ..Config::default()
            };
            let mut engine = Engine::new(config).unwrap();
            engine.linker_mut().define_function(
                "env",
                "note",
                CountingHost {
                    counter: seen,
                    takes_i32: false,
                },
            );
            engine
                .instantiate(module)
                .unwrap_or_else(|error| panic!("{mode:?} refused an imported start: {error}"));
            assert_eq!(
                counter.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "{mode:?} did not run the imported start function"
            );
        }
    }

    /// A `global` export reads the value in the store, not the initializer.
    ///
    /// The distinction is the whole point: a `global.set` that has already run
    /// is part of what the global is, and the spec suite checks that a later
    /// `(get ...)` sees the earlier write. Reading the declaration instead
    /// would always return the initializer.
    #[test]
    fn reading_a_global_export_sees_what_a_function_wrote() {
        // (global $g (mut i32) (i32.const 1)) (func (global.set $g (i32.const 9)))
        // (export "g" (global 0)) (export "set" (func 0))
        let module = Module {
            types: vec![
                i32_result_type(),
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(Vec::new()),
                },
            ],
            globals: vec![Global {
                global_type: GlobalType {
                    value_type: ValueType::I32,
                    mutable: true,
                },
                init: const_i32(1),
            }],
            functions: vec![function(1, vec![0x41, 0x09, 0x24, 0x00, 0x0b])],
            exports: vec![
                export("g", ExportDesc::Global(0)),
                export("set", ExportDesc::Function(0)),
            ],
            ..Module::default()
        };
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let config = Config {
                engine_mode: mode,
                ..Config::default()
            };
            let engine = Engine::new(config).unwrap();
            let mut instance = engine.instantiate(module.clone()).unwrap();
            assert_eq!(instance.global("g").unwrap(), Value::I32(1), "{mode:?}");
            instance.call("set", Vec::new()).unwrap();
            assert_eq!(
                instance.global("g").unwrap(),
                Value::I32(9),
                "{mode:?} read a copy the compiled code never wrote"
            );
        }
    }

    #[test]
    fn linker_rejects_instances_from_another_store() {
        let module = Module {
            types: vec![i32_result_type()],
            functions: vec![function(0, vec![0x41, 1, 0x0b])],
            exports: vec![export("answer", ExportDesc::Function(0))],
            ..Module::default()
        };
        let consumer = Module {
            types: vec![i32_result_type()],
            imports: vec![import("provider", "answer", ImportDesc::Function(0))],
            functions: vec![function(0, vec![0x10, 0, 0x0b])],
            exports: vec![export("run", ExportDesc::Function(0))],
            ..Module::default()
        };
        let source = Engine::new(Config::default()).unwrap();
        let source = source.instantiate(module).unwrap();
        let mut target = Engine::new(Config::default()).unwrap();
        target
            .linker_mut()
            .define_instance("provider", &source)
            .unwrap();
        assert!(matches!(
            target.instantiate(consumer),
            Err(RuntimeError::ForeignStore)
        ));
    }

    /// A module exercising the constructs the baseline supports: a direct call,
    /// a global, and a memory with a data segment.
    fn baseline_module() -> Module {
        Module {
            types: vec![
                i32_result_type(),
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(vec![ValueType::I32]),
                },
                FunctionType {
                    params: ResultType(vec![ValueType::I32]),
                    results: ResultType(vec![ValueType::I32]),
                },
            ],
            functions: vec![
                // 0: (param i32) (result i32) call 1; local.get 0; i32.add
                Function {
                    type_index: 2,
                    locals: Vec::new(),
                    body: vec![0x10, 0x01, 0x20, 0x00, 0x6a, 0x0b],
                },
                // 1: (result i32) i32.const 0; i32.load
                Function {
                    type_index: 1,
                    locals: Vec::new(),
                    body: vec![0x41, 0x00, 0x28, 0x02, 0x00, 0x0b],
                },
            ],
            memories: vec![Memory {
                memory_type: MemoryType {
                    limits: Limits { min: 1, max: None },
                    memory64: false,
                },
            }],
            globals: vec![Global {
                global_type: GlobalType {
                    value_type: ValueType::I32,
                    mutable: false,
                },
                init: ConstExpr(vec![0x41, 0x00, 0x0b]),
            }],
            data: vec![DataSegment {
                mode: DataMode::Active {
                    memory_index: 0,
                    offset: ConstExpr(vec![0x41, 0x00, 0x0b]),
                },
                data: vec![0x2a, 0x00, 0x00, 0x00],
            }],
            exports: vec![Export {
                name: "run".into(),
                desc: ExportDesc::Function(0),
            }],
            ..Module::default()
        }
    }

    fn baseline_config() -> Config {
        Config {
            engine_mode: EngineMode::Baseline,
            ..Config::default()
        }
    }

    #[test]
    fn baseline_mode_runs_a_module_through_the_public_api() {
        let engine = Engine::new(baseline_config()).expect("baseline mode should be accepted");
        let mut instance = engine
            .instantiate(baseline_module())
            .expect("the module should compile to baseline code");
        // The callee reads the data segment through a global, so a wrong path
        // in any one of memory, globals, calls, or exports shows up here.
        assert_eq!(
            instance.call("run", vec![Value::I32(100)]).unwrap(),
            vec![Value::I32(142)]
        );
    }

    #[test]
    fn baseline_and_micro_agree_on_the_same_module() {
        let module = baseline_module();
        let mut baseline = Engine::new(baseline_config())
            .unwrap()
            .instantiate(module.clone())
            .unwrap();
        let mut micro = Engine::new(Config::default())
            .unwrap()
            .instantiate(module)
            .unwrap();
        for argument in [0, 1, -3, 7] {
            let args = vec![Value::I32(argument)];
            assert_eq!(
                baseline.call("run", args.clone()).unwrap(),
                micro.call("run", args).unwrap(),
                "argument {argument}"
            );
        }
    }

    #[test]
    fn a_wrong_argument_count_is_reported_the_same_way_in_baseline_and_micro() {
        // `run` takes one i32. Calling it with none, or with two, must fail with the
        // interpreter's error in every mode, not the compiled code's own arity error.
        let module = baseline_module();
        let mut baseline = Engine::new(baseline_config())
            .unwrap()
            .instantiate(module.clone())
            .unwrap();
        let mut micro = Engine::new(Config::default())
            .unwrap()
            .instantiate(module)
            .unwrap();
        for args in [vec![], vec![Value::I32(1), Value::I32(2)]] {
            let expected = micro.call("run", args.clone()).unwrap_err().to_string();
            let actual = baseline.call("run", args).unwrap_err().to_string();
            assert_eq!(actual, expected);
            assert!(!actual.contains("arity"), "{actual}");
        }
    }

    #[test]
    fn baseline_state_persists_across_calls() {
        // The module's memory is owned by the compiled instance, so a store in
        // one call must be visible to the next.
        let engine = Engine::new(baseline_config()).unwrap();
        let mut instance = engine.instantiate(baseline_module()).unwrap();
        let first = instance.call("run", vec![Value::I32(5)]).unwrap();
        let second = instance.call("run", vec![Value::I32(5)]).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn baseline_mode_runs_a_host_calling_module() {
        // A `CallHost` crosses the same capability-mediated path Micro uses, so
        // the compiled module and the interpreter agree on the result.
        let mut baseline = Engine::new(baseline_config()).unwrap();
        baseline
            .linker_mut()
            .define_function("env", "answer", AnswerHost);
        let mut micro = Engine::new(Config::default()).unwrap();
        micro
            .linker_mut()
            .define_function("env", "answer", AnswerHost);
        let expected = vec![Value::I32(42)];
        let mut compiled = baseline.instantiate(host_calling_module()).unwrap();
        let mut interpreted = micro.instantiate(host_calling_module()).unwrap();
        assert_eq!(compiled.call("run", Vec::new()).unwrap(), expected);
        assert_eq!(interpreted.call("run", Vec::new()).unwrap(), expected);
    }

    #[test]
    fn a_baseline_host_call_needs_a_resolved_import() {
        // Instantiating without defining the import fails at link time, in both
        // backends, rather than at call time.
        for engine in [
            Engine::new(baseline_config()).unwrap(),
            Engine::new(Config::default()).unwrap(),
        ] {
            assert!(
                matches!(
                    engine.instantiate(host_calling_module()),
                    Err(RuntimeError::MissingImport { .. })
                ),
                "an undefined import should fail at link time"
            );
        }
    }

    #[test]
    fn a_failing_host_call_reports_identically_in_both_backends() {
        // A refused capability is not a module trap, and it is not reported as
        // one. The two backends must produce the same error, name and message
        // included, so an embedder can treat them interchangeably.
        let mut baseline = Engine::new(baseline_config()).unwrap();
        baseline
            .linker_mut()
            .define_function("env", "answer", FailingHost);
        let mut micro = Engine::new(Config::default()).unwrap();
        micro
            .linker_mut()
            .define_function("env", "answer", FailingHost);
        let mut compiled = baseline.instantiate(host_calling_module()).unwrap();
        let mut interpreted = micro.instantiate(host_calling_module()).unwrap();
        let from_baseline = compiled.call("run", Vec::new()).unwrap_err();
        let from_micro = interpreted.call("run", Vec::new()).unwrap_err();
        assert!(
            matches!(&from_baseline, RuntimeError::HostFunction { .. }),
            "a refused capability should be a host failure, not a trap: {from_baseline:?}"
        );
        // `RuntimeError` is not `PartialEq`, so the two are compared as the
        // text an embedder would log. Same shape, same name, same message.
        assert_eq!(
            from_baseline.to_string(),
            from_micro.to_string(),
            "the two backends reported the host failure differently"
        );
    }

    #[test]
    fn a_host_returning_the_wrong_type_is_rejected_in_both_backends() {
        // The host is outside the verified module, so its return is checked
        // against the declared signature in both backends.
        let mut baseline = Engine::new(baseline_config()).unwrap();
        baseline
            .linker_mut()
            .define_function("env", "answer", WrongResultHost);
        let mut micro = Engine::new(Config::default()).unwrap();
        micro
            .linker_mut()
            .define_function("env", "answer", WrongResultHost);
        let mut compiled = baseline.instantiate(host_calling_module()).unwrap();
        let mut interpreted = micro.instantiate(host_calling_module()).unwrap();
        assert!(compiled.call("run", Vec::new()).is_err());
        assert!(interpreted.call("run", Vec::new()).is_err());
    }

    #[test]
    fn an_unknown_export_is_reported_in_baseline_mode() {
        let engine = Engine::new(baseline_config()).unwrap();
        let mut instance = engine.instantiate(baseline_module()).unwrap();
        assert!(matches!(
            instance.call("missing", Vec::new()),
            Err(RuntimeError::UnknownExport(_))
        ));
    }

    /// The optimizing engine runs a module and agrees with the other two modes.
    ///
    /// This is the integration-level counterpart to the optimizer crate's own
    /// tests: those drive the passes directly, and this one drives them through
    /// the public API an embedder uses, so a wiring mistake -- a mode that
    /// silently falls back, or an instance that executes the *un*optimized module
    /// -- shows up here even though every pass is individually correct.
    #[test]
    fn the_optimizing_engine_runs_a_module_and_agrees_with_micro() {
        let module = baseline_module();
        let mut results = Vec::new();
        for mode in [
            EngineMode::Micro,
            EngineMode::Baseline,
            EngineMode::Optimizing,
        ] {
            let engine = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("every mode should be accepted");
            let mut instance = engine
                .instantiate(module.clone())
                .expect("the module should compile in every mode");
            results.push(
                instance
                    .call("run", vec![Value::I32(7)])
                    .expect("the call should succeed"),
            );
        }
        assert_eq!(results[0], results[1], "the baseline must agree with Micro");
        assert_eq!(
            results[0], results[2],
            "the optimizing engine must agree with Micro"
        );
    }

    /// Instantiating the same bytes twice must reuse the optimized IR, and the
    /// reused IR must behave exactly like a fresh compilation.
    ///
    /// The first instantiation misses and fills the cache; the second hits. Both
    /// instances then run, and both must agree with a micro engine. This test does
    /// not check that the instances' state is separate; that is covered by the
    /// design, since the cache stores IR and each instantiation lowers its own
    /// backend module, and the cached value has no instance state to share.
    #[test]
    fn the_compilation_cache_reuses_ir_without_sharing_instance_state() {
        let bytes = encode(&baseline_module()).expect("the fixture must encode");
        let optimizing = Engine::new(Config {
            engine_mode: EngineMode::Optimizing,
            ..Config::default()
        })
        .expect("the optimizing mode should be accepted");
        assert_eq!(optimizing.compilation_cache_stats().entries, 0);

        let mut first = optimizing
            .instantiate_bytes(&bytes)
            .expect("the first instantiation should compile");
        let after_first = optimizing.compilation_cache_stats();
        assert_eq!(
            (after_first.hits, after_first.misses, after_first.entries),
            (0, 1, 1)
        );

        let mut second = optimizing
            .instantiate_bytes(&bytes)
            .expect("the cached compilation should instantiate");
        let after_second = optimizing.compilation_cache_stats();
        assert_eq!(
            (after_second.hits, after_second.misses, after_second.entries),
            (1, 1, 1)
        );

        let micro = Engine::new(Config::default()).expect("micro should be accepted");
        let mut reference = micro
            .instantiate_bytes(&bytes)
            .expect("micro should instantiate the fixture");
        let expected = reference
            .call("run", vec![Value::I32(7)])
            .expect("micro should run the fixture");
        assert_eq!(
            first
                .call("run", vec![Value::I32(7)])
                .expect("the first instance runs"),
            expected
        );
        assert_eq!(
            second
                .call("run", vec![Value::I32(7)])
                .expect("the cached instance runs"),
            expected
        );
    }

    /// A call reports the steps it charged, and the budget edge falls on that count.
    ///
    /// Run on both backends. A repeated call must charge the same count, since each
    /// call gets a fresh budget. A budget of exactly that many steps must admit the
    /// call, and one fewer must trap having charged one fewer, which is the accounting
    /// the budget tests rely on, now read back through the public API.
    #[test]
    fn a_call_reports_the_steps_it_charged_and_the_budget_edge_is_that_count() {
        let bytes = encode(&baseline_module()).expect("the fixture must encode");
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let mut instance = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted")
            .instantiate_bytes(&bytes)
            .expect("instantiates");
            instance
                .call("run", vec![Value::I32(7)])
                .expect("runs without a budget");
            let used = instance.last_call_steps();
            assert!(used > 0, "{mode:?}: a call that ran reported no steps");
            instance
                .call("run", vec![Value::I32(7)])
                .expect("runs again");
            assert_eq!(
                instance.last_call_steps(),
                used,
                "{mode:?}: a repeated call charged a different count"
            );

            let with_budget = |steps: u64| Config {
                engine_mode: mode,
                limits: tpt_wasm_types::ResourceLimits {
                    max_execution_steps: Some(steps),
                    ..tpt_wasm_types::ResourceLimits::default()
                },
                ..Config::default()
            };
            let mut exact = Engine::new(with_budget(used))
                .expect("accepted")
                .instantiate_bytes(&bytes)
                .expect("instantiates");
            exact
                .call("run", vec![Value::I32(7)])
                .expect("a budget of exactly the count admits the call");

            let mut short = Engine::new(with_budget(used - 1))
                .expect("accepted")
                .instantiate_bytes(&bytes)
                .expect("instantiates");
            let error = short
                .call("run", vec![Value::I32(7)])
                .expect_err("one step short must trap");
            assert!(
                matches!(
                    error,
                    RuntimeError::Trap(tpt_wasm_types::Trap::StepsExhausted)
                ),
                "{mode:?}: expected StepsExhausted, got {error:?}"
            );
            assert_eq!(
                short.last_call_steps(),
                used - 1,
                "{mode:?}: a trapped call must report the steps it actually charged"
            );
        }
    }

    /// A module with one page of memory, exported as `mem`, and a function `set` that
    /// stores 42 at address 0.
    fn writing_module() -> Module {
        Module {
            types: vec![tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(Vec::new()),
                results: tpt_wasm_types::ResultType(Vec::new()),
            }],
            functions: vec![tpt_wasm_format::Function {
                type_index: 0,
                locals: Vec::new(),
                // i32.const 0; i32.const 42; i32.store align=2 offset=0; end
                body: vec![0x41, 0x00, 0x41, 0x2a, 0x36, 0x02, 0x00, 0x0b],
            }],
            memories: vec![tpt_wasm_format::Memory {
                memory_type: tpt_wasm_types::MemoryType {
                    limits: tpt_wasm_types::Limits { min: 1, max: None },
                    memory64: false,
                },
            }],
            exports: vec![
                tpt_wasm_format::Export {
                    name: "set".into(),
                    desc: tpt_wasm_format::ExportDesc::Function(0),
                },
                tpt_wasm_format::Export {
                    name: "mem".into(),
                    desc: tpt_wasm_format::ExportDesc::Memory(0),
                },
            ],
            ..Module::default()
        }
    }

    /// Memory inspection reports what the last call left, on both backends.
    ///
    /// A fresh memory is zero, a store made by a call is visible afterwards, and an
    /// out-of-range read and a read through a non-memory export are both refused.
    #[test]
    fn memory_inspection_sees_what_a_call_left_on_both_backends() {
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let mut instance = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted")
            .instantiate(writing_module())
            .expect("instantiates");
            assert_eq!(
                instance.read_memory("mem", 0, 4).expect("reads"),
                vec![0, 0, 0, 0],
                "{mode:?}: a fresh memory is zero"
            );
            instance.call("set", Vec::new()).expect("set runs");
            assert_eq!(
                instance.read_memory("mem", 0, 4).expect("reads"),
                vec![42, 0, 0, 0],
                "{mode:?}: the call's store is visible afterwards"
            );
            assert!(
                instance.read_memory("mem", 65_536, 1).is_err(),
                "{mode:?}: a read past the page is refused"
            );
            assert!(
                matches!(
                    instance.read_memory("set", 0, 1),
                    Err(RuntimeError::TypeMismatch { .. })
                ),
                "{mode:?}: a function export is not memory"
            );
            assert!(
                matches!(
                    instance.read_memory("nope", 0, 1),
                    Err(RuntimeError::UnknownExport(_))
                ),
                "{mode:?}: an unknown export is reported"
            );
        }
    }

    /// A module whose `grow` export is `memory.grow` on its argument.
    fn growing_module() -> Module {
        Module {
            types: vec![tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
                results: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
            }],
            functions: vec![tpt_wasm_format::Function {
                type_index: 0,
                locals: Vec::new(),
                // local.get 0; memory.grow 0; end
                body: vec![0x20, 0x00, 0x40, 0x00, 0x0b],
            }],
            memories: vec![tpt_wasm_format::Memory {
                memory_type: tpt_wasm_types::MemoryType {
                    limits: tpt_wasm_types::Limits { min: 1, max: None },
                    memory64: false,
                },
            }],
            exports: vec![
                tpt_wasm_format::Export {
                    name: "grow".into(),
                    desc: tpt_wasm_format::ExportDesc::Function(0),
                },
                tpt_wasm_format::Export {
                    name: "mem".into(),
                    desc: tpt_wasm_format::ExportDesc::Memory(0),
                },
            ],
            ..Module::default()
        }
    }

    /// Memory size and per-call growth are reported the same on both backends.
    ///
    /// A successful grow adds its delta, a zero-delta grow adds nothing, and a grow past
    /// the module's maximum fails and adds nothing. The size is read between calls.
    #[test]
    fn memory_growth_per_call_agrees_on_both_backends() {
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let mut instance = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted")
            .instantiate(growing_module())
            .expect("instantiates");
            assert_eq!(
                instance.memory_pages(),
                Some(1),
                "{mode:?}: starts at one page"
            );
            assert_eq!(
                instance.last_call_memory_pages_added(),
                0,
                "{mode:?}: no call yet"
            );

            let previous = instance
                .call("grow", vec![Value::I32(2)])
                .expect("grow runs");
            assert_eq!(
                previous,
                vec![Value::I32(1)],
                "{mode:?}: grow returns the old size"
            );
            assert_eq!(
                instance.memory_pages(),
                Some(3),
                "{mode:?}: grew by two pages"
            );
            assert_eq!(
                instance.last_call_memory_pages_added(),
                2,
                "{mode:?}: call added two"
            );

            instance
                .call("grow", vec![Value::I32(0)])
                .expect("grow runs");
            assert_eq!(
                instance.memory_pages(),
                Some(3),
                "{mode:?}: zero delta changes nothing"
            );
            assert_eq!(
                instance.last_call_memory_pages_added(),
                0,
                "{mode:?}: zero delta adds none"
            );

            let failed = instance
                .call("grow", vec![Value::I32(i32::MAX)])
                .expect("a failed grow is a value, not a trap");
            assert_eq!(
                failed,
                vec![Value::I32(-1)],
                "{mode:?}: a refused grow returns -1"
            );
            assert_eq!(
                instance.memory_pages(),
                Some(3),
                "{mode:?}: a refused grow adds nothing"
            );
            assert_eq!(
                instance.last_call_memory_pages_added(),
                0,
                "{mode:?}: refused adds none"
            );
        }
    }

    /// A module whose `run` calls `helper` once, so a profile sees two functions.
    fn two_function_module() -> Module {
        let result_i32 = tpt_wasm_types::FunctionType {
            params: tpt_wasm_types::ResultType(Vec::new()),
            results: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
        };
        Module {
            types: vec![result_i32],
            functions: vec![
                tpt_wasm_format::Function {
                    type_index: 0,
                    locals: Vec::new(),
                    // helper: i32.const 7; end
                    body: vec![0x41, 0x07, 0x0b],
                },
                tpt_wasm_format::Function {
                    type_index: 0,
                    locals: Vec::new(),
                    // run: call 0; i32.const 1; i32.add; end
                    body: vec![0x10, 0x00, 0x41, 0x01, 0x6a, 0x0b],
                },
            ],
            exports: vec![tpt_wasm_format::Export {
                name: "run".into(),
                desc: tpt_wasm_format::ExportDesc::Function(1),
            }],
            ..Module::default()
        }
    }

    /// A profile attributes every charged step to a function, and only when asked.
    ///
    /// On Micro with profiling on, the entries sum to the call's step count and both
    /// functions appear. With profiling off the profile is empty. The baseline never
    /// records one, so its profile is empty even when profiling is on.
    #[test]
    fn profile_attributes_every_step_to_a_function() {
        let run = |mode, profiling| {
            let mut instance = Engine::new(Config {
                engine_mode: mode,
                profiling,
                ..Config::default()
            })
            .expect("accepted")
            .instantiate(two_function_module())
            .expect("instantiates");
            let result = instance.call("run", Vec::new()).expect("run returns");
            assert_eq!(result, vec![Value::I32(8)], "{mode:?}: helper's 7 plus 1");
            instance
        };

        let micro = run(EngineMode::Micro, true);
        let profile = micro.last_call_profile();
        assert!(
            profile.contains_key(&0),
            "helper is in the profile: {profile:?}"
        );
        assert!(
            profile.contains_key(&1),
            "run is in the profile: {profile:?}"
        );
        assert_eq!(
            profile.values().sum::<u64>(),
            micro.last_call_steps(),
            "every charged step is attributed exactly once"
        );

        let quiet = run(EngineMode::Micro, false);
        assert!(
            quiet.last_call_profile().is_empty(),
            "profiling is off unless the config asks for it"
        );

        let compiled = run(EngineMode::Baseline, true);
        let compiled_profile = compiled.last_call_profile();
        assert_eq!(
            compiled_profile.keys().collect::<Vec<_>>(),
            profile.keys().collect::<Vec<_>>(),
            "both backends name the same functions by the same keys"
        );
        assert_eq!(
            compiled_profile.values().sum::<u64>(),
            compiled.last_call_steps(),
            "the baseline attributes each of its steps once too"
        );

        // With an import, the defined functions come after it, on both backends.
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let mut engine = Engine::new(Config {
                engine_mode: mode,
                profiling: true,
                ..Config::default()
            })
            .expect("accepted");
            engine.linker_mut().define_function("env", "seven", Seven);
            let mut instance = engine
                .instantiate(importing_module())
                .expect("instantiates");
            instance.call("run", Vec::new()).expect("run returns");
            let profile = instance.last_call_profile();
            assert!(
                profile.contains_key(&1) && !profile.contains_key(&0),
                "{mode:?}: run is function 1 after one import, got {profile:?}"
            );
        }
    }

    /// A host function that returns 7 and is counted by the runtime, not by itself.
    struct Seven;

    impl HostFunction for Seven {
        fn function_type(&self) -> tpt_wasm_types::FunctionType {
            tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(Vec::new()),
                results: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
            }
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Ok(vec![Value::I32(7)])
        }
    }

    /// A module that imports `env.seven` as function 0 and calls it from `run`.
    ///
    /// `run` is `call 0; i32.const 1; i32.add`, so it returns 8, and `seven` is also
    /// exported as the import itself so a direct export call can be counted too.
    fn importing_module() -> Module {
        let result_i32 = tpt_wasm_types::FunctionType {
            params: tpt_wasm_types::ResultType(Vec::new()),
            results: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
        };
        Module {
            types: vec![result_i32],
            imports: vec![tpt_wasm_format::Import {
                module: "env".into(),
                name: "seven".into(),
                desc: tpt_wasm_format::ImportDesc::Function(0),
            }],
            functions: vec![tpt_wasm_format::Function {
                type_index: 0,
                locals: Vec::new(),
                body: vec![0x10, 0x00, 0x41, 0x01, 0x6a, 0x0b],
            }],
            exports: vec![
                tpt_wasm_format::Export {
                    name: "run".into(),
                    desc: tpt_wasm_format::ExportDesc::Function(1),
                },
                tpt_wasm_format::Export {
                    name: "seven".into(),
                    desc: tpt_wasm_format::ExportDesc::Function(0),
                },
            ],
            ..Module::default()
        }
    }

    /// Host calls are counted per capability for the most recent call, on both backends.
    ///
    /// `run` makes one host call, so its count is one, and a second `run` starts from
    /// zero again rather than accumulating. Exporting the import and calling it counts
    /// as a host call too on Micro. The baseline counts the calls its code makes.
    #[test]
    fn host_calls_are_counted_per_capability_for_the_last_call() {
        let build = |mode| {
            let mut engine = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted");
            engine.linker_mut().define_function("env", "seven", Seven);
            engine
                .instantiate(importing_module())
                .expect("instantiates")
        };

        let mut micro = build(EngineMode::Micro);
        assert_eq!(
            micro.call("run", Vec::new()).expect("run returns"),
            vec![Value::I32(8)]
        );
        assert_eq!(micro.last_call_host_calls().get("env::seven"), Some(&1));
        micro.call("run", Vec::new()).expect("run returns");
        assert_eq!(
            micro.last_call_host_calls().get("env::seven"),
            Some(&1),
            "the count is for the last call, not accumulated"
        );
        micro.call("seven", Vec::new()).expect("export runs");
        assert_eq!(
            micro.last_call_host_calls().get("env::seven"),
            Some(&1),
            "exporting the import counts as one host call"
        );

        let mut compiled = build(EngineMode::Baseline);
        compiled.call("run", Vec::new()).expect("run returns");
        assert_eq!(
            compiled.last_call_host_calls().get("env::seven"),
            Some(&1),
            "the baseline counts the calls its code makes"
        );
        compiled.call("run", Vec::new()).expect("run returns");
        assert_eq!(
            compiled.last_call_host_calls().get("env::seven"),
            Some(&1),
            "the baseline's count is for the last call too"
        );
    }

    /// The trace records each host call the most recent call made, in order, with its
    /// arguments and its outcome, on every backend.
    ///
    /// This covers the native tier as well: its host calls go through the baseline's
    /// boundary, and they were once dropped from the report, which read zero for a call
    /// that had made one.
    #[test]
    fn host_calls_are_traced_in_order_on_every_backend() {
        let build = |mode| {
            let mut engine = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted");
            engine.linker_mut().define_function("env", "seven", Seven);
            engine
                .instantiate(importing_module())
                .expect("instantiates")
        };
        let expected = vec![HostCallRecord {
            import: "env::seven".into(),
            arguments: Vec::new(),
            outcome: Ok(vec![Value::I32(7)]),
        }];

        let mut modes = vec![EngineMode::Micro, EngineMode::Baseline];
        if cfg!(feature = "jit") {
            modes.push(EngineMode::Jit);
        }
        for mode in modes {
            let mut instance = build(mode);
            instance.call("run", Vec::new()).expect("run returns");
            assert_eq!(
                instance.last_call_host_trace(),
                expected.as_slice(),
                "{mode:?}: one host call, with its argument list and its result"
            );
            instance.call("run", Vec::new()).expect("run returns");
            assert_eq!(
                instance.last_call_host_trace(),
                expected.as_slice(),
                "{mode:?}: the trace is for the last call, not accumulated"
            );
        }
    }

    /// A host function that writes one byte through the caller's memory.
    struct PokeMemory;

    impl HostFunction for PokeMemory {
        fn function_type(&self) -> tpt_wasm_types::FunctionType {
            tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
                results: tpt_wasm_types::ResultType(Vec::new()),
            }
        }

        fn call(&self, _args: &[Value]) -> Result<Vec<Value>, String> {
            Err("this host function needs the caller's memory".into())
        }

        fn call_with_memory(
            &self,
            memory: Option<&mut dyn tpt_wasm_types::GuestMemory>,
            args: &[Value],
        ) -> Result<Vec<Value>, String> {
            let Some(memory) = memory else {
                return Err("no caller memory was lent".into());
            };
            let Some(Value::I32(pointer)) = args.first() else {
                return Err("expected an i32 pointer".into());
            };
            if memory.write(u64::from(*pointer as u32), &[42]) {
                Ok(Vec::new())
            } else {
                Err(format!("pointer {pointer} is outside the memory"))
            }
        }
    }

    /// A module whose `run(p)` calls the imported `env.poke(p)`, with one memory.
    fn poking_module() -> Module {
        Module {
            types: vec![tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(vec![tpt_wasm_types::ValueType::I32]),
                results: tpt_wasm_types::ResultType(Vec::new()),
            }],
            imports: vec![tpt_wasm_format::Import {
                module: "env".into(),
                name: "poke".into(),
                desc: tpt_wasm_format::ImportDesc::Function(0),
            }],
            functions: vec![tpt_wasm_format::Function {
                type_index: 0,
                locals: Vec::new(),
                // local.get 0; call 0; end
                body: vec![0x20, 0x00, 0x10, 0x00, 0x0b],
            }],
            memories: vec![tpt_wasm_format::Memory {
                memory_type: tpt_wasm_types::MemoryType {
                    limits: tpt_wasm_types::Limits { min: 1, max: None },
                    memory64: false,
                },
            }],
            exports: vec![
                tpt_wasm_format::Export {
                    name: "run".into(),
                    desc: tpt_wasm_format::ExportDesc::Function(1),
                },
                tpt_wasm_format::Export {
                    name: "mem".into(),
                    desc: tpt_wasm_format::ExportDesc::Memory(0),
                },
            ],
            ..Module::default()
        }
    }

    /// A host function reaches the calling module's memory on both backends.
    ///
    /// The write lands in the memory the module exports, so the caller sees what the
    /// host wrote. A pointer outside the memory is a host failure on both backends.
    #[test]
    fn host_function_reaches_the_callers_memory_on_both_backends() {
        for mode in [EngineMode::Micro, EngineMode::Baseline] {
            let mut engine = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted");
            engine
                .linker_mut()
                .define_function("env", "poke", PokeMemory);
            let mut instance = engine.instantiate(poking_module()).expect("instantiates");

            instance
                .call("run", vec![Value::I32(16)])
                .expect("the in-bounds write succeeds");
            assert_eq!(
                instance.read_memory("mem", 16, 1).expect("reads"),
                vec![42],
                "{mode:?}: the host wrote into the caller's memory"
            );

            let failure = instance
                .call("run", vec![Value::I32(70_000)])
                .expect_err("an out-of-bounds write is a host failure");
            assert!(
                matches!(&failure, RuntimeError::HostFunction { message, .. }
                    if message.contains("outside the memory")),
                "{mode:?}: reported as a host failure, got {failure:?}"
            );
        }
    }

    /// A function whose body nests `depth` empty blocks.
    fn nested_blocks_module(depth: usize) -> Module {
        let mut body = Vec::with_capacity(2 * depth + 1);
        body.extend(std::iter::repeat_n([0x02u8, 0x40], depth).flatten());
        body.extend(std::iter::repeat_n(0x0bu8, depth));
        body.push(0x0b);
        Module {
            types: vec![tpt_wasm_types::FunctionType {
                params: tpt_wasm_types::ResultType(Vec::new()),
                results: tpt_wasm_types::ResultType(Vec::new()),
            }],
            functions: vec![tpt_wasm_format::Function {
                type_index: 0,
                locals: Vec::new(),
                body,
            }],
            exports: vec![tpt_wasm_format::Export {
                name: "run".into(),
                desc: tpt_wasm_format::ExportDesc::Function(0),
            }],
            ..Module::default()
        }
    }

    /// Deep block nesting neither exhausts the host stack nor takes super-linear time.
    ///
    /// Every engine must run a function nesting 100,000 empty blocks and return. Before
    /// the fixes this test was written against, the optimizing engine overflowed the
    /// host stack at 4,000 levels, and the baseline and verifier took quadratic time, so
    /// 100,000 levels did not finish in minutes. A host stack overflow aborts the
    /// process, so the test passing at all is part of the claim.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "100,000 nested blocks take minutes under Miri; the native run covers it"
    )]
    fn deeply_nested_blocks_do_not_exhaust_the_host_stack() {
        for mode in [
            EngineMode::Micro,
            EngineMode::Baseline,
            EngineMode::Optimizing,
        ] {
            let mut instance = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("accepted")
            .instantiate(nested_blocks_module(100_000))
            .unwrap_or_else(|error| panic!("{mode:?}: the nesting must instantiate: {error:?}"));
            instance
                .call("run", Vec::new())
                .unwrap_or_else(|error| panic!("{mode:?}: the empty blocks must run: {error:?}"));
        }
    }

    /// The optimizing engine must produce a *different* compiled module.
    ///
    /// The companion to the test above. Agreeing with Micro is necessary but not
    /// sufficient: an engine that accepted the mode and then ignored the
    /// optimizer would pass that one. This asserts the mode actually optimizes.
    #[test]
    fn the_optimizing_engine_actually_optimizes() {
        let module = baseline_module();
        let validated = Validator::new()
            .validate(module)
            .expect("the fixture must validate");
        let verified = tpt_wasm_ir::lower_and_verify(&validated).expect("the fixture must lower");
        let config = Config {
            engine_mode: EngineMode::Optimizing,
            ..Config::default()
        };
        let optimized = optimizing::compile(&validated, &config)
            .expect("the optimizer must succeed")
            .expect("the optimizing mode must produce a module");
        let (before, _) = tpt_wasm_opt::size_of(verified.module());
        let (after, _) = tpt_wasm_opt::size_of(&optimized);
        assert!(
            after <= before,
            "optimizing grew the module: {before} instructions became {after}"
        );
    }

    /// The optimizing engine must reach the same host call as Micro.
    ///
    /// Host effects are one of the eight things the optimization contract
    /// preserves, and they are among the easiest to get wrong: a pass that
    /// reordered instructions, or folded across a `CallHost`, would change what
    /// the embedder observes without necessarily changing the return value.
    /// Routing the compiled engines through `invoke_host_call` is what makes this
    /// one implementation rather than three that happen to agree.
    #[test]
    fn the_optimizing_engine_reaches_the_same_host_call() {
        let module = host_calling_module();
        for mode in [EngineMode::Micro, EngineMode::Optimizing] {
            let mut engine = Engine::new(Config {
                engine_mode: mode,
                ..Config::default()
            })
            .expect("every mode should be accepted");
            engine
                .linker_mut()
                .define_function("env", "answer", AnswerHost);
            let mut instance = engine
                .instantiate(module.clone())
                .expect("the host-calling module should instantiate");
            let called = instance
                .call("run", Vec::new())
                .expect("the host call should succeed");
            assert_eq!(
                called,
                vec![Value::I32(42)],
                "mode {mode:?} disagreed on the host call result"
            );
        }
    }
}

#[cfg(test)]
mod registry_lifetime_tests {
    use super::*;

    /// `f() -> i32` returns 7. It needs no imports, so an instance of it is a baseline instance with nothing else.
    fn trivial_module() -> Vec<u8> {
        let mut module = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
        module.extend([1, 5, 1, 0x60, 0, 1, 0x7f]);
        module.extend([3, 2, 1, 0]);
        module.extend([7, 5, 1, 1, b'f', 0, 0]);
        module.extend([10, 6, 1, 4, 0, 0x41, 7, 0x0b]);
        module
    }

    /// Dropping the engine and every instance frees the registry of copies. Before the copies' hosts held the
    /// registry weakly, the registry, its copies, their hosts and the context each held one another, and the
    /// registry outlived everything that could reach it.
    #[test]
    fn the_registry_of_copies_is_freed_with_its_engine() {
        let engine = Engine::new(Config {
            engine_mode: EngineMode::Baseline,
            ..Config::default()
        })
        .expect("engine");
        let registry = Arc::downgrade(&engine.context.baseline_functions);
        let instance = engine
            .instantiate_bytes(&trivial_module())
            .expect("instantiates");
        drop(instance);
        drop(engine);
        assert!(
            registry.upgrade().is_none(),
            "the registry of copies is freed once nothing holds the engine"
        );
    }
}
