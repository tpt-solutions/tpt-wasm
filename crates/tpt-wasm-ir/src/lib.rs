// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! TPT intermediate representation.
//!
//! The IR is deliberately independent of the Micro Interpreter.
//!
//! Wasm → ValidatedWasm → TPT-Wasm IR → { baseline, optimizing, verification }
//!
//! The implemented lowering slice is deliberately conservative: it accepts
//! straight-line code with stable local slots and defined direct calls, and
//! rejects constructs that are not yet represented by this IR version.

use tpt_wasm_types::{FunctionType, ReferenceType, Trap, Value, ValueType};

mod const_expr;
mod lower;
#[cfg(test)]
mod tests;
mod verify;

/// Values an instruction defines, exported so a backend can allocate slots for
/// every result before lowering any block.
///
/// A backend needs this in advance because a branch edge may name a value defined
/// in a later block; without a pre-pass, the backend accepts only the block order
/// the lowering happened to produce, which is a constraint on layout rather than
/// on semantics.
pub use const_expr::{eval_const, reads_globals, ConstExprError};
pub use verify::{instruction_operands, instruction_results, terminator_operands};

pub use lower::{const_expr_i32, lower_module, LoweringError};
pub use verify::{
    lower_and_verify, lower_and_verify_within, verify_module, verify_module_within,
    IrVerificationCertificate, LowerAndVerifyError, VerificationError, VerifiedIrModule,
    DEFAULT_VERIFICATION_WORK,
};

/// A lowered module.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IrModule {
    pub functions: Vec<IrFunction>,
    /// Imported functions, in the order the module declares them.
    ///
    /// Wasm numbers imported functions before defined ones, so a Wasm function
    /// index below this length names an import rather than a module function.
    /// The lowerer resolves that split, so `Call` and `RefFunc` index
    /// `functions` alone.
    pub imports: Vec<IrImport>,
    /// Module-level globals, in index order. Keeping them here lets the verifier
    /// check a `global.get`/`global.set` against the declaration without the
    /// original Wasm module.
    pub globals: Vec<IrGlobal>,
    /// The linear memories, in index order: imported ones first, then defined ones, as Wasm numbers them.
    /// Every memory instruction names one of these by index.
    pub memories: Vec<IrMemory>,
    /// Each data segment's bytes, in data-index order: `Some` for a passive segment, which the bulk memory
    /// instructions read, and `None` for an active one, which is applied at instantiation.
    pub passive_data: Vec<Option<Vec<u8>>>,
    /// Each element segment's initial contents, in element-index order: `Some` for a passive segment, which
    /// the table instructions read, and `None` for an active or declarative one, which is dropped at
    /// instantiation and so reads as empty.
    pub passive_elements: Vec<Option<IrElementInit>>,
    /// Tables, in index order. MVP allows at most one table.
    ///
    /// An *imported* table occupies its own Wasm index here, before any defined
    /// one, exactly as an imported function occupies a function index. Keeping
    /// the list in Wasm index order is what lets `CallIndirect` name a table with
    /// the index the module already used, with no rebasing anywhere.
    pub tables: Vec<IrTable>,
    /// The module's function types, in index order. A `call_indirect` names one
    /// of these rather than a function, so the signature is checked against the
    /// table entry's type at run time.
    pub types: Vec<FunctionType>,
}

/// One imported function: the host boundary a compiled module calls out through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrImport {
    /// The module name the import resolves against, such as `env`.
    pub module: String,
    /// The field name within that module.
    pub name: String,
    /// The declared signature, which the call site and the embedder both check.
    pub function_type: FunctionType,
}

/// One module-level table declaration and its initial contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrTable {
    /// MVP tables hold function references.
    pub element_type: ReferenceType,
    pub min: u64,
    pub max: Option<u64>,
    /// The active element segments that seed this table, in module order. A later segment overwrites an
    /// earlier one at the same index, so they cannot be applied out of order.
    pub segments: Vec<IrElementSegment>,
    /// The table's initial entry, from a table with an initializer (`0x40 0x00`). `None` means no
    /// initializer, so every slot starts null. `Some(None)` initializes every slot to null, and
    /// `Some(Some(index))` to the defined function `index`.
    pub init: Option<Option<u32>>,
    /// The initializer's expression, when it reads a global. `init` is then a null placeholder until the
    /// baseline resolves the expression once the imports are installed.
    pub init_expr: Option<Vec<u8>>,
    /// Where this table is imported from, when it is imported rather than defined.
    ///
    /// `Some` means the table belongs to the exporting instance and nothing is
    /// allocated here: `min`/`max` are then the *import's* declaration, already
    /// matched against the exporter, not what the table is sized from. An active
    /// element segment addressing it still applies, to the exporter's table, in
    /// this module's order.
    pub import: Option<IrImportSource>,
}

/// Where a non-function import resolves: the module and field it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrImportSource {
    pub module: String,
    pub name: String,
}

/// One module-level global declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrGlobal {
    pub value_type: ValueType,
    pub mutable: bool,
    /// The value a *defined* global starts with, from its constant initializer.
    ///
    /// `None` for an imported global, which has no initializer: the value lives
    /// in the exporting instance. There is deliberately no placeholder value, so
    /// a bug that reads it cannot look like a global legitimately holding zero.
    pub init: Option<Value>,
    /// The initializer's constant expression, when it reads a global. Its value is known only once the
    /// module's imports are installed, so it is resolved then.
    pub init_expr: Option<Vec<u8>>,
    /// Where this global is imported from, when it is imported rather than
    /// defined. `None` for a defined global, and the two are always exclusive.
    pub import: Option<IrImportSource>,
}

/// The module's linear memory declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrMemory {
    /// Initial size in 64 KiB pages.
    pub min_pages: u64,
    /// Declared maximum, or `None` when the module sets no maximum.
    pub max_pages: Option<u64>,
    /// Initial contents, in the order the active data segments write them.
    ///
    /// Applied at instantiation, before any function runs, so a later segment
    /// overwrites an earlier one at the same address.
    pub segments: Vec<IrDataSegment>,
    /// True when the module imports its memory rather than defining it.
    ///
    /// The declared limits above are then the *import's* declaration, which the
    /// import check has already matched against the exporting instance; they are
    /// not what the memory is sized from. Nothing is allocated here: the embedder
    /// supplies the memory, and it has to be the same one the exporter holds so
    /// that a store through either is visible to both.
    pub imported: bool,
}

/// One active data segment: bytes written at `offset` when the module starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrDataSegment {
    /// The byte offset in memory. Ignored when `offset_expr` is set.
    pub offset: u32,
    /// The offset's constant expression, when it reads a global. Its value is known only once the module's
    /// imports are installed, so the segment is applied then.
    pub offset_expr: Option<Vec<u8>>,
    pub bytes: Vec<u8>,
}

/// A function in the TPT IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrFunction {
    pub function_type: FunctionType,
    pub params: Vec<ValueId>,
    pub locals: Vec<ValueId>,
    pub values: Vec<IrValue>,
    pub entry: BlockId,
    pub blocks: Vec<BasicBlock>,
}

/// A typed SSA-ready value definition or entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrValue {
    pub id: ValueId,
    pub value_type: ValueType,
}

/// A basic block in the control flow graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicBlock {
    pub id: BlockId,
    /// Values entering this block from a predecessor, in the order the
    /// predecessor supplies them. This is the block-parameter form of a phi.
    pub params: Vec<ValueId>,
    pub instrs: Vec<IrInstr>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub u32);

/// The typed instruction subset implemented by the first lowering pass.
///
/// Every instruction that produces a value names that value explicitly. The
/// lowering pass supplies an SSA definition; local variables are represented by
/// their stable value IDs until a later control-flow lowering pass introduces
/// block parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrInstr {
    ConstI32 {
        result: ValueId,
        value: i32,
    },
    ConstI64 {
        result: ValueId,
        value: i64,
    },
    ConstF32 {
        result: ValueId,
        value: u32,
    },
    ConstF64 {
        result: ValueId,
        value: u64,
    },
    Drop {
        value: ValueId,
    },
    Select {
        result: ValueId,
        condition: ValueId,
        left: ValueId,
        right: ValueId,
    },
    LocalGet {
        result: ValueId,
        local: ValueId,
    },
    LocalSet {
        local: ValueId,
        value: ValueId,
    },
    LocalTee {
        result: ValueId,
        local: ValueId,
        value: ValueId,
    },
    I32Add {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Sub {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Mul {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32DivS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32DivU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32RemS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32RemU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32And {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Or {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Xor {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Shl {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32ShrS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32ShrU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Rotl {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I32Rotr {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Add {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Sub {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Mul {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64DivS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64DivU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64RemS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64RemU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64And {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Or {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Xor {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Shl {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64ShrS {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64ShrU {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Rotl {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    I64Rotr {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Add {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Sub {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Mul {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Div {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Add {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Sub {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Mul {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Div {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Min {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Max {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Copysign {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Min {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Max {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F64Copysign {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    F32Compare {
        result: ValueId,
        left: ValueId,
        right: ValueId,
        comparison: FloatComparison,
    },
    F64Compare {
        result: ValueId,
        left: ValueId,
        right: ValueId,
        comparison: FloatComparison,
    },
    I32Eqz {
        result: ValueId,
        value: ValueId,
    },
    I32Compare {
        result: ValueId,
        left: ValueId,
        right: ValueId,
        comparison: IntComparison,
    },
    I64Eqz {
        result: ValueId,
        value: ValueId,
    },
    I64Compare {
        result: ValueId,
        left: ValueId,
        right: ValueId,
        comparison: IntComparison,
    },
    I32Unary {
        result: ValueId,
        value: ValueId,
        operation: IntUnary,
    },
    I64Unary {
        result: ValueId,
        value: ValueId,
        operation: IntUnary,
    },
    F32Unary {
        result: ValueId,
        value: ValueId,
        operation: FloatUnary,
    },
    F64Unary {
        result: ValueId,
        value: ValueId,
        operation: FloatUnary,
    },
    IntConvert {
        result: ValueId,
        value: ValueId,
        operation: IntConversion,
    },
    Reinterpret {
        result: ValueId,
        value: ValueId,
        operation: Reinterpret,
    },
    /// Sign-extend a narrower stored width to the operand's full width,
    /// leaving the type unchanged (`i32.extend8_s` and friends).
    SignExtend {
        result: ValueId,
        value: ValueId,
        operation: SignExtend,
    },
    FloatConvert {
        result: ValueId,
        value: ValueId,
        operation: FloatConversion,
    },
    FloatTrunc {
        result: ValueId,
        value: ValueId,
        operation: FloatTrunc,
    },
    Call {
        function: u32,
        arguments: Vec<ValueId>,
        results: Vec<ValueId>,
    },
    /// Call an imported function, crossing the host boundary.
    ///
    /// This is the only way a compiled module reaches a host capability, so the
    /// boundary is explicit in the IR rather than implied by a target index. The
    /// signature is checked against the import's declared type, and the embedder
    /// decides at run time whether to grant the call.
    CallHost {
        /// Index into `IrModule::imports`.
        import: u32,
        arguments: Vec<ValueId>,
        results: Vec<ValueId>,
    },
    /// Read `width` bytes little-endian from `address + offset` in memory `memory`.
    Load {
        result: ValueId,
        address: ValueId,
        memory: u32,
        offset: u32,
        operation: MemoryLoad,
        bounds: BoundsCheck,
    },
    /// Write the low `width` bytes of `value` at `address + offset` in memory `memory`.
    Store {
        address: ValueId,
        value: ValueId,
        memory: u32,
        offset: u32,
        operation: MemoryStore,
        bounds: BoundsCheck,
    },
    /// Current size of memory `memory`, in pages.
    MemorySize {
        result: ValueId,
        memory: u32,
    },
    /// Grow memory `memory` by `delta` pages, yielding the previous size or -1.
    MemoryGrow {
        result: ValueId,
        delta: ValueId,
        memory: u32,
    },
    /// `memory.init`: copy `length` bytes from offset `source` of passive data segment `data` to
    /// `destination` in memory `memory`.
    MemoryInit {
        data: u32,
        memory: u32,
        destination: ValueId,
        source: ValueId,
        length: ValueId,
    },
    /// `data.drop`: discard a passive data segment, which is empty from then on.
    DataDrop {
        data: u32,
    },
    /// `memory.copy`: copy from memory `source_memory` to memory `destination_memory`, which may be the same.
    MemoryCopy {
        destination_memory: u32,
        source_memory: u32,
        destination: ValueId,
        source: ValueId,
        length: ValueId,
    },
    /// `memory.fill` within memory `memory`.
    MemoryFill {
        memory: u32,
        destination: ValueId,
        value: ValueId,
        length: ValueId,
    },
    GlobalGet {
        result: ValueId,
        global: u32,
    },
    GlobalSet {
        global: u32,
        value: ValueId,
    },
    /// Indirect call through table 0, dispatching on the function's type.
    CallIndirect {
        /// The expected signature, as a module type index.
        type_index: u32,
        /// The table the index operand reads.
        table: u32,
        /// The `i32` table index, the last operand popped.
        operand: ValueId,
        arguments: Vec<ValueId>,
        results: Vec<ValueId>,
    },
    /// A null reference of the given kind.
    ///
    /// The kind is kept because `ref.null` names one, and a `funcref` null is
    /// not interchangeable with an `externref` null at a typed boundary.
    RefNull {
        result: ValueId,
        reference_type: ReferenceType,
    },
    /// A reference to the function at this index in the module's function table.
    ///
    /// The index names the function in the module's full index space, imports first, as a table entry does.
    /// A direct `Call` numbers only the module's own functions, so the two differ by the import count.
    RefFunc {
        result: ValueId,
        function: u32,
    },
    /// 1 when `value` is a null reference, 0 when it is not.
    RefIsNull {
        result: ValueId,
        value: ValueId,
    },
    /// `table.get`: the reference at `index` in table `table`. An index past the
    /// table's length traps, and an empty slot reads as the null reference of the
    /// table's element type.
    TableGet {
        result: ValueId,
        table: u32,
        index: ValueId,
    },
    /// `table.set`: store `value` at `index` in table `table`. An index past the
    /// table's length traps.
    TableSet {
        table: u32,
        index: ValueId,
        value: ValueId,
    },
    /// `table.init`: copy `len` entries from offset `src` of passive element segment `elem` to offset `dst`
    /// of table `table`. Both ranges are checked before anything is written.
    TableInit {
        table: u32,
        elem: u32,
        dst: ValueId,
        src: ValueId,
        len: ValueId,
    },
    /// `elem.drop`: discard element segment `elem`, after which it is empty.
    ElemDrop {
        elem: u32,
    },
    /// `table.copy`: copy `len` entries from offset `src` of table `src_table` to offset `dst` of table
    /// `dst_table`. The two may overlap, and either range leaving its table traps before anything is written.
    TableCopy {
        dst_table: u32,
        src_table: u32,
        dst: ValueId,
        src: ValueId,
        len: ValueId,
    },
    /// `table.grow`: grow table `table` by `delta`, filling the new slots with `value`. `result` is the old
    /// size, or -1 when the table cannot grow.
    TableGrow {
        result: ValueId,
        table: u32,
        value: ValueId,
        delta: ValueId,
    },
    /// `table.size`: the number of elements in table `table`.
    TableSize {
        result: ValueId,
        table: u32,
    },
    /// `table.fill`: write `value` over `len` entries of table `table`, from offset `index`. The range is
    /// checked before anything is written.
    TableFill {
        table: u32,
        index: ValueId,
        value: ValueId,
        len: ValueId,
    },
}

/// A passive element segment's contents, as the table instructions read them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrElementInit {
    /// The reference type of the segment, which the entries and any null they read take.
    pub element_type: ReferenceType,
    /// As in [`IrElementSegment::elements`].
    pub elements: Vec<Option<u32>>,
    /// As in [`IrElementSegment::entry_exprs`].
    pub entry_exprs: Vec<(u32, Vec<u8>)>,
}

/// One active element segment, as the table it seeds receives it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IrElementSegment {
    /// Where the entries start in the table.
    pub offset: u32,
    /// The offset's constant expression, when it reads a global. Its value is known only once the module's
    /// imports are installed, so the baseline resolves it then, and `offset` is unused.
    pub offset_expr: Option<Vec<u8>>,
    /// The entries whose expression reads a global, as (position, expression). Each such entry is a null
    /// placeholder in `elements` until the baseline resolves it.
    pub entry_exprs: Vec<(u32, Vec<u8>)>,
    /// The entries. `Some` is a `ref.func` naming a function by its index in the module's full function index
    /// space, imports first, and `None` is a
    /// `ref.null`. A segment spelled as plain indices lowers to all `Some`; one spelled as expressions may
    /// contain either, which is the whole reason the two families cannot share one representation.
    pub elements: Vec<Option<u32>>,
}

/// Whether a memory access still needs a run-time bounds check.
///
/// The lowerer always emits [`BoundsCheck::Checked`], because at that point the
/// only thing known about an address is that it is an `i32`, and an `i32` can
/// name any byte in a four-gigabyte space. An optimization pass may replace that
/// with [`BoundsCheck::Proven`] once it has *proved* the access lies inside the
/// memory's declared minimum size, which is a lower bound the memory can never
/// drop below -- `memory.grow` only ever adds pages. A backend is then free to
/// omit the range check, and a backend that does not understand the proof must
/// still perform the check rather than trust it.
///
/// This is deliberately a *claim to be verified*, not a hint: the IR verifier
/// re-checks a `Proven` access against the memory's minimum size and rejects a
/// claim it cannot confirm, so a buggy or hostile optimizer cannot use it to
/// reach outside the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BoundsCheck {
    /// The access must be range-checked at run time.
    #[default]
    Checked,
    /// An optimization pass proved the access is within the memory's minimum
    /// size, so it cannot be out of bounds and needs no check.
    Proven,
}

impl BoundsCheck {
    /// Does this access still need a run-time bounds check?
    pub fn needs_check(self) -> bool {
        matches!(self, Self::Checked)
    }
}

/// The width, signedness, and result type of one Wasm memory load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryLoad {
    /// `i32.load`: 4 bytes, sign-extended into the low 32 bits of an `i32`.
    I32,
    /// `i64.load`: 8 bytes, a full `i64`.
    I64,
    /// `f32.load`: 4 bytes, raw bits reinterpreted as `f32`.
    F32,
    /// `f64.load`: 8 bytes, raw bits reinterpreted as `f64`.
    F64,
    I32_8S,
    I32_8U,
    I32_16S,
    I32_16U,
    I64_8S,
    I64_8U,
    I64_16S,
    I64_16U,
    I64_32S,
    I64_32U,
}

impl MemoryLoad {
    /// Bytes touched by this load.
    pub fn width(self) -> u32 {
        match self {
            MemoryLoad::I32 | MemoryLoad::F32 | MemoryLoad::I64_32S | MemoryLoad::I64_32U => 4,
            MemoryLoad::I64 | MemoryLoad::F64 => 8,
            MemoryLoad::I32_8S | MemoryLoad::I32_8U | MemoryLoad::I64_8S | MemoryLoad::I64_8U => 1,
            MemoryLoad::I32_16S
            | MemoryLoad::I32_16U
            | MemoryLoad::I64_16S
            | MemoryLoad::I64_16U => 2,
        }
    }

    /// The value type this load produces.
    pub fn result_type(self) -> ValueType {
        match self {
            MemoryLoad::I32
            | MemoryLoad::I32_8S
            | MemoryLoad::I32_8U
            | MemoryLoad::I32_16S
            | MemoryLoad::I32_16U => ValueType::I32,
            MemoryLoad::F32 => ValueType::F32,
            MemoryLoad::F64 => ValueType::F64,
            MemoryLoad::I64
            | MemoryLoad::I64_8S
            | MemoryLoad::I64_8U
            | MemoryLoad::I64_16S
            | MemoryLoad::I64_16U
            | MemoryLoad::I64_32S
            | MemoryLoad::I64_32U => ValueType::I64,
        }
    }
}

/// Which bytes of a value one Wasm memory store writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryStore {
    I32,
    I64,
    F32,
    F64,
    I32_8,
    I32_16,
    I64_8,
    I64_16,
    I64_32,
}

impl MemoryStore {
    /// Bytes written by this store.
    pub fn width(self) -> u32 {
        match self {
            MemoryStore::I32 | MemoryStore::F32 | MemoryStore::I64_32 => 4,
            MemoryStore::I64 | MemoryStore::F64 => 8,
            MemoryStore::I32_8 | MemoryStore::I64_8 => 1,
            MemoryStore::I32_16 | MemoryStore::I64_16 => 2,
        }
    }

    /// The value type this store consumes.
    pub fn operand_type(self) -> ValueType {
        match self {
            MemoryStore::I32 | MemoryStore::I32_8 | MemoryStore::I32_16 => ValueType::I32,
            MemoryStore::F32 => ValueType::F32,
            MemoryStore::F64 => ValueType::F64,
            MemoryStore::I64 | MemoryStore::I64_8 | MemoryStore::I64_16 | MemoryStore::I64_32 => {
                ValueType::I64
            }
        }
    }
}

/// A signed or unsigned integer comparison operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntComparison {
    Eq,
    Ne,
    LtS,
    LtU,
    GtS,
    GtU,
    LeS,
    LeU,
    GeS,
    GeU,
}

impl IntComparison {
    fn from_i32_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0x46 => Ok(Self::Eq),
            0x47 => Ok(Self::Ne),
            0x48 => Ok(Self::LtS),
            0x49 => Ok(Self::LtU),
            0x4a => Ok(Self::GtS),
            0x4b => Ok(Self::GtU),
            0x4c => Ok(Self::LeS),
            0x4d => Ok(Self::LeU),
            0x4e => Ok(Self::GeS),
            0x4f => Ok(Self::GeU),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn from_i64_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0x51 => Ok(Self::Eq),
            0x52 => Ok(Self::Ne),
            0x53 => Ok(Self::LtS),
            0x54 => Ok(Self::LtU),
            0x55 => Ok(Self::GtS),
            0x56 => Ok(Self::GtU),
            0x57 => Ok(Self::LeS),
            0x58 => Ok(Self::LeU),
            0x59 => Ok(Self::GeS),
            0x5a => Ok(Self::GeU),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatComparison {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

impl FloatComparison {
    fn from_f32_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0x5b => Ok(Self::Eq),
            0x5c => Ok(Self::Ne),
            0x5d => Ok(Self::Lt),
            0x5e => Ok(Self::Gt),
            0x5f => Ok(Self::Le),
            0x60 => Ok(Self::Ge),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn from_f64_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0x61 => Ok(Self::Eq),
            0x62 => Ok(Self::Ne),
            0x63 => Ok(Self::Lt),
            0x64 => Ok(Self::Gt),
            0x65 => Ok(Self::Le),
            0x66 => Ok(Self::Ge),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }
}

/// A unary integer bit-count operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntUnary {
    Clz,
    Ctz,
    Popcnt,
}

impl IntUnary {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0x67 | 0x79 => Ok(Self::Clz),
            0x68 | 0x7a => Ok(Self::Ctz),
            0x69 | 0x7b => Ok(Self::Popcnt),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }
}

/// A non-trapping integer width or signedness conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntConversion {
    I32WrapI64,
    I64ExtendI32S,
    I64ExtendI32U,
}

impl IntConversion {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0xa7 => Ok(Self::I32WrapI64),
            0xac => Ok(Self::I64ExtendI32S),
            0xad => Ok(Self::I64ExtendI32U),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn source_type(self) -> ValueType {
        match self {
            Self::I32WrapI64 => ValueType::I64,
            Self::I64ExtendI32S | Self::I64ExtendI32U => ValueType::I32,
        }
    }

    fn result_type(self) -> ValueType {
        match self {
            Self::I32WrapI64 => ValueType::I32,
            Self::I64ExtendI32S | Self::I64ExtendI32U => ValueType::I64,
        }
    }
}

/// A non-trapping raw-bit reinterpretation between same-width numeric types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reinterpret {
    I32FromF32,
    I64FromF64,
    F32FromI32,
    F64FromI64,
}

impl Reinterpret {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0xbc => Ok(Self::I32FromF32),
            0xbd => Ok(Self::I64FromF64),
            0xbe => Ok(Self::F32FromI32),
            0xbf => Ok(Self::F64FromI64),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn source_type(self) -> ValueType {
        match self {
            Self::I32FromF32 => ValueType::F32,
            Self::I64FromF64 => ValueType::F64,
            Self::F32FromI32 => ValueType::I32,
            Self::F64FromI64 => ValueType::I64,
        }
    }

    fn result_type(self) -> ValueType {
        match self {
            Self::I32FromF32 => ValueType::I32,
            Self::I64FromF64 => ValueType::I64,
            Self::F32FromI32 => ValueType::F32,
            Self::F64FromI64 => ValueType::F64,
        }
    }
}

/// A sign extension from a narrower stored width to the operand's own width.
///
/// Unlike [`IntUnary`], the operand and result width differ between `i32` and
/// `i64` forms, and `Extend32S` has no `i32` counterpart, so this is its own
/// enum rather than a variant shared across both `I32Unary` and `I64Unary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignExtend {
    I32Extend8S,
    I32Extend16S,
    I64Extend8S,
    I64Extend16S,
    I64Extend32S,
}

impl SignExtend {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0xc0 => Ok(Self::I32Extend8S),
            0xc1 => Ok(Self::I32Extend16S),
            0xc2 => Ok(Self::I64Extend8S),
            0xc3 => Ok(Self::I64Extend16S),
            0xc4 => Ok(Self::I64Extend32S),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn value_type(self) -> ValueType {
        match self {
            Self::I32Extend8S | Self::I32Extend16S => ValueType::I32,
            Self::I64Extend8S | Self::I64Extend16S | Self::I64Extend32S => ValueType::I64,
        }
    }
}

/// A non-trapping IEEE 754 conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatConversion {
    F32FromI32S,
    F32FromI32U,
    F32FromI64S,
    F32FromI64U,
    F32FromF64,
    F64FromI32S,
    F64FromI32U,
    F64FromI64S,
    F64FromI64U,
    F64FromF32,
}

impl FloatConversion {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0xb2 => Ok(Self::F32FromI32S),
            0xb3 => Ok(Self::F32FromI32U),
            0xb4 => Ok(Self::F32FromI64S),
            0xb5 => Ok(Self::F32FromI64U),
            0xb6 => Ok(Self::F32FromF64),
            0xb7 => Ok(Self::F64FromI32S),
            0xb8 => Ok(Self::F64FromI32U),
            0xb9 => Ok(Self::F64FromI64S),
            0xba => Ok(Self::F64FromI64U),
            0xbb => Ok(Self::F64FromF32),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn source_type(self) -> ValueType {
        match self {
            Self::F32FromI32S | Self::F32FromI32U => ValueType::I32,
            Self::F32FromI64S | Self::F32FromI64U => ValueType::I64,
            Self::F32FromF64 => ValueType::F64,
            Self::F64FromI32S | Self::F64FromI32U => ValueType::I32,
            Self::F64FromI64S | Self::F64FromI64U => ValueType::I64,
            Self::F64FromF32 => ValueType::F32,
        }
    }

    fn result_type(self) -> ValueType {
        match self {
            Self::F32FromI32S
            | Self::F32FromI32U
            | Self::F32FromI64S
            | Self::F32FromI64U
            | Self::F32FromF64 => ValueType::F32,
            Self::F64FromI32S
            | Self::F64FromI32U
            | Self::F64FromI64S
            | Self::F64FromI64U
            | Self::F64FromF32 => ValueType::F64,
        }
    }
}

/// A trapping conversion from floating point to an integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatTrunc {
    I32FromF32S,
    I32FromF32U,
    I32FromF64S,
    I32FromF64U,
    I64FromF32S,
    I64FromF32U,
    I64FromF64S,
    I64FromF64U,
}

impl FloatTrunc {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        match opcode {
            0xa8 => Ok(Self::I32FromF32S),
            0xa9 => Ok(Self::I32FromF32U),
            0xaa => Ok(Self::I32FromF64S),
            0xab => Ok(Self::I32FromF64U),
            0xae => Ok(Self::I64FromF32S),
            0xaf => Ok(Self::I64FromF32U),
            0xb0 => Ok(Self::I64FromF64S),
            0xb1 => Ok(Self::I64FromF64U),
            _ => Err(LoweringError::InvalidOpcode(opcode)),
        }
    }

    fn source_type(self) -> ValueType {
        match self {
            Self::I32FromF32S | Self::I32FromF32U | Self::I64FromF32S | Self::I64FromF32U => {
                ValueType::F32
            }
            Self::I32FromF64S | Self::I32FromF64U | Self::I64FromF64S | Self::I64FromF64U => {
                ValueType::F64
            }
        }
    }

    fn result_type(self) -> ValueType {
        match self {
            Self::I32FromF32S | Self::I32FromF32U | Self::I32FromF64S | Self::I32FromF64U => {
                ValueType::I32
            }
            Self::I64FromF32S | Self::I64FromF32U | Self::I64FromF64S | Self::I64FromF64U => {
                ValueType::I64
            }
        }
    }
}

/// A unary IEEE 754 operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatUnary {
    Abs,
    Neg,
    Ceil,
    Floor,
    Trunc,
    Nearest,
    Sqrt,
}

impl FloatUnary {
    fn from_opcode(opcode: u8) -> Result<Self, LoweringError> {
        let operation = match opcode {
            0x8b | 0x99 => Self::Abs,
            0x8c | 0x9a => Self::Neg,
            0x8d | 0x9b => Self::Ceil,
            0x8e | 0x9c => Self::Floor,
            0x8f | 0x9d => Self::Trunc,
            0x90 | 0x9e => Self::Nearest,
            0x91 | 0x9f => Self::Sqrt,
            _ => return Err(LoweringError::InvalidOpcode(opcode)),
        };
        Ok(operation)
    }
}

/// A basic block terminator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminator {
    Return(Vec<ValueId>),
    Trap(Trap),
    Unreachable,
    /// Unconditional branch, passing `values` to the target block's parameters.
    Branch {
        target: BlockId,
        values: Vec<ValueId>,
    },
    /// Two-way branch. `then_values` feed the `then_target` block parameters and
    /// `else_values` feed the `else_target` block parameters.
    CondBranch {
        condition: ValueId,
        then_target: BlockId,
        then_values: Vec<ValueId>,
        else_target: BlockId,
        else_values: Vec<ValueId>,
    },
    /// `return_call`: replace the current frame with a call to the defined
    /// function `function`, passing `arguments`. The callee's results are the
    /// function's own results, so nothing is returned here. Imported callees
    /// are lowered as a host call followed by a `Return`, not as this.
    TailCall {
        function: u32,
        arguments: Vec<ValueId>,
    },
    /// `return_call_indirect`: as `TailCall`, through `table` at `operand`.
    TailCallIndirect {
        type_index: u32,
        table: u32,
        operand: ValueId,
        arguments: Vec<ValueId>,
    },
}

impl Terminator {
    /// The blocks this terminator transfers control to.
    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Self::Return(_)
            | Self::Trap(_)
            | Self::Unreachable
            | Self::TailCall { .. }
            | Self::TailCallIndirect { .. } => Vec::new(),
            Self::Branch { target, .. } => vec![*target],
            Self::CondBranch {
                then_target,
                else_target,
                ..
            } => vec![*then_target, *else_target],
        }
    }
}
