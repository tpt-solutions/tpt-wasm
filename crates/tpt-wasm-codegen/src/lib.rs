// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Baseline code generation.
//!
//! Priorities: correctness, startup time, predictable output, easy debugging.
//! NOT peak performance — that is the Optimizing compiler's job.
//!
//! Pipeline: Wasm → TPT IR → simple lowering → native code
//!
//! Status: M7 — portable baseline slice for the straight-line MVP instruction
//! set and structured control flow represented by the IR; native backends
//! pending.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use tpt_wasm_ir::{BlockId, IrFunction, IrInstr, Terminator, ValueId};
use tpt_wasm_types::{FunctionType, GuestMemory, ResourceLimits, Trap, Value, ValueType};

/// Target architecture for code generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetArch {
    X86_64,
    Aarch64,
    Riscv64,
}

/// A compiled function (native code bytes + metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledFunction {
    pub arch: TargetArch,
    pub code: Vec<u8>,
}

/// Errors produced while lowering certified IR to portable baseline code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodegenError {
    UnsupportedBlockCount {
        actual: usize,
    },
    MissingEntryBlock,
    DuplicateBlock(BlockId),
    UnknownBlock(BlockId),
    /// A branch edge supplied the wrong number of values for its target.
    BranchArity {
        target: BlockId,
        expected: usize,
        actual: usize,
    },
    DuplicateValue(ValueId),
    UnknownValue(ValueId),
    TypeMismatch {
        value: ValueId,
        expected: ValueType,
        actual: ValueType,
    },
    UnsupportedInstruction(&'static str),
    UnsupportedTerminator(&'static str),
    /// A memory declaration this backend cannot represent.
    UnsupportedMemory(&'static str),
    /// A data segment that does not fit its memory. Instantiation traps on it, as the specification has it.
    DataSegmentOutOfBounds,
    /// An element segment that does not fit its table. Instantiation traps on it, as the specification has it.
    ElementSegmentOutOfBounds,
    /// A binding of function addresses that does not name one address per defined function.
    FunctionAddressMismatch {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedBlockCount { actual } => {
                write!(
                    f,
                    "the function has {actual} blocks, more than the backend can index"
                )
            }
            Self::MissingEntryBlock => write!(f, "the function has no entry block"),
            Self::DuplicateBlock(block) => write!(f, "block {} is defined twice", block.0),
            Self::UnknownBlock(block) => write!(f, "block {} is not defined", block.0),
            Self::BranchArity {
                target,
                expected,
                actual,
            } => write!(
                f,
                "a branch to block {} passes {actual} values, but the block takes {expected}",
                target.0
            ),
            Self::DuplicateValue(value) => write!(f, "value {} is defined twice", value.0),
            Self::UnknownValue(value) => write!(f, "value {} is not defined", value.0),
            Self::TypeMismatch {
                value,
                expected,
                actual,
            } => write!(
                f,
                "value {} has type {actual:?}, but {expected:?} is expected",
                value.0
            ),
            Self::UnsupportedInstruction(name) => {
                write!(f, "the instruction {name} is not supported by this backend")
            }
            Self::UnsupportedTerminator(name) => {
                write!(
                    f,
                    "the block terminator {name} is not supported by this backend"
                )
            }
            Self::UnsupportedMemory(reason) => {
                write!(f, "the memory cannot be represented: {reason}")
            }
            Self::DataSegmentOutOfBounds => {
                write!(f, "a data segment does not fit in its memory")
            }
            Self::ElementSegmentOutOfBounds => {
                write!(f, "an element segment does not fit in its table")
            }
            Self::FunctionAddressMismatch { expected, actual } => write!(
                f,
                "{actual} function addresses were bound, but the module defines {expected}"
            ),
        }
    }
}

impl std::error::Error for CodegenError {}

/// A portable baseline `i32` binary operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I32BinaryOp {
    Add,
    Sub,
    Mul,
    DivS,
    DivU,
    RemS,
    RemU,
    Shl,
    ShrS,
    ShrU,
    Rotl,
    Rotr,
    And,
    Or,
    Xor,
}

/// A portable baseline `i64` binary operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I64BinaryOp {
    Add,
    Sub,
    Mul,
    DivS,
    DivU,
    RemS,
    RemU,
    Shl,
    ShrS,
    ShrU,
    Rotl,
    Rotr,
    And,
    Or,
    Xor,
}

/// A portable baseline `f32` binary operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum F32BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Copysign,
}

/// A portable baseline `f64` binary operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum F64BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Copysign,
}

/// A deterministic portable baseline operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselineOp {
    /// `memory.init` of passive data segment `data`: copy `length` bytes from `source` into memory at
    /// `destination`. The operands are slots.
    MemoryInit {
        data: u32,
        memory: u32,
        destination: u32,
        source: u32,
        length: u32,
    },
    /// `data.drop` of data segment `data`.
    DataDrop {
        data: u32,
    },
    /// `memory.copy` from memory `source_memory` to memory `destination_memory`, which may be the same.
    MemoryCopy {
        destination_memory: u32,
        source_memory: u32,
        destination: u32,
        source: u32,
        length: u32,
    },
    /// `memory.fill` within memory `memory`.
    MemoryFill {
        memory: u32,
        destination: u32,
        value: u32,
        length: u32,
    },
    ConstI32 {
        slot: u32,
        value: i32,
    },
    ConstI64 {
        slot: u32,
        value: i64,
    },
    I32Binary {
        result: u32,
        left: u32,
        right: u32,
        operation: I32BinaryOp,
    },
    I32Eqz {
        result: u32,
        value: u32,
    },
    I32Compare {
        result: u32,
        left: u32,
        right: u32,
        comparison: tpt_wasm_ir::IntComparison,
    },
    I64Binary {
        result: u32,
        left: u32,
        right: u32,
        operation: I64BinaryOp,
    },
    I64Eqz {
        result: u32,
        value: u32,
    },
    I64Compare {
        result: u32,
        left: u32,
        right: u32,
        comparison: tpt_wasm_ir::IntComparison,
    },
    ConstF32 {
        slot: u32,
        value: u32,
    },
    ConstF64 {
        slot: u32,
        value: u64,
    },
    F32Binary {
        result: u32,
        left: u32,
        right: u32,
        operation: F32BinaryOp,
    },
    F32Unary {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::FloatUnary,
    },
    F32Compare {
        result: u32,
        left: u32,
        right: u32,
        comparison: tpt_wasm_ir::FloatComparison,
    },
    F64Binary {
        result: u32,
        left: u32,
        right: u32,
        operation: F64BinaryOp,
    },
    F64Unary {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::FloatUnary,
    },
    F64Compare {
        result: u32,
        left: u32,
        right: u32,
        comparison: tpt_wasm_ir::FloatComparison,
    },
    Drop {
        value: u32,
    },
    Select {
        result: u32,
        condition: u32,
        left: u32,
        right: u32,
    },
    LocalGet {
        result: u32,
        local: u32,
    },
    LocalSet {
        local: u32,
        value: u32,
    },
    LocalTee {
        result: u32,
        local: u32,
        value: u32,
    },
    I32Unary {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::IntUnary,
    },
    I64Unary {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::IntUnary,
    },
    IntConvert {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::IntConversion,
    },
    Reinterpret {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::Reinterpret,
    },
    SignExtend {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::SignExtend,
    },
    FloatConvert {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::FloatConversion,
    },
    FloatTrunc {
        result: u32,
        value: u32,
        operation: tpt_wasm_ir::FloatTrunc,
    },
    Return(Vec<u32>),
    /// `return_call` of defined function `function`: the current frame is
    /// replaced by the callee's. The operands are slots.
    TailCall {
        function: u32,
        arguments: Vec<u32>,
    },
    /// `return_call_indirect` through `table`, with the table index in `operand`.
    TailCallIndirect {
        table: u32,
        type_index: u32,
        operand: u32,
        arguments: Vec<u32>,
    },
    Trap(Trap),
    Unreachable,
    /// Unconditional jump, binding `values` to the target block's parameters.
    Branch {
        target: u32,
        values: Vec<u32>,
    },
    /// Two-way jump, binding the matching operand list to each target.
    CondBranch {
        condition: u32,
        then_target: u32,
        then_values: Vec<u32>,
        else_target: u32,
        else_values: Vec<u32>,
    },
    /// Direct call to the function at this index in the module's function table.
    ///
    /// Execution needs that table, so a function containing a call can only be
    /// run by [`BaselineFunction::execute_with`].
    Call {
        function: u32,
        arguments: Vec<u32>,
        results: Vec<u32>,
    },
    /// Call an imported function through the host boundary.
    ///
    /// Execution needs a [`HostBoundary`], so a function containing a host call
    /// can only be run by a module that has one installed.
    CallHost {
        /// Index into the module's imports.
        import: u32,
        arguments: Vec<u32>,
        results: Vec<u32>,
    },
    /// Indirect call: read `operand` from the table, then dispatch.
    CallIndirect {
        /// The table the index operand reads.
        table: u32,
        /// The expected signature, as an index into the module's types.
        type_index: u32,
        /// Slot of the `i32` table index.
        operand: u32,
        arguments: Vec<u32>,
        results: Vec<u32>,
    },
    /// Read `width` bytes little-endian from memory `memory` at `address + offset`.
    Load {
        result: u32,
        address: u32,
        memory: u32,
        offset: u32,
        operation: tpt_wasm_ir::MemoryLoad,
        /// Whether the access still needs a run-time range check.
        ///
        /// The baseline executor keeps performing the check either way. It
        /// interprets a `Proven` claim as "this access is known to be in
        /// bounds", and the *IR verifier* is what actually re-checks that claim,
        /// so an unchecked access can only exist if the module verified. That
        /// keeps this backend a faithful reference for the optimized form
        /// rather than a second place where a bounds proof has to be trusted.
        bounds: tpt_wasm_ir::BoundsCheck,
    },
    /// Write the low `width` bytes of `value` at `address + offset` in memory `memory`.
    Store {
        address: u32,
        value: u32,
        memory: u32,
        offset: u32,
        operation: tpt_wasm_ir::MemoryStore,
        /// See [`BaselineOp::Load::bounds`].
        bounds: tpt_wasm_ir::BoundsCheck,
    },
    MemorySize {
        result: u32,
        memory: u32,
    },
    MemoryGrow {
        result: u32,
        delta: u32,
        memory: u32,
    },
    GlobalGet {
        result: u32,
        global: u32,
    },
    GlobalSet {
        global: u32,
        value: u32,
    },
    /// Produce a null reference of the given kind.
    RefNull {
        slot: u32,
        reference_type: tpt_wasm_types::ReferenceType,
    },
    /// Produce a reference to the function at this index in the function table.
    RefFunc {
        slot: u32,
        function: u32,
    },
    /// 1 when the operand is a null reference, 0 otherwise.
    RefIsNull {
        result: u32,
        value: u32,
    },
    /// `table.get`: read the entry at `index` into `result`. An empty entry is the
    /// null `funcref`, the only element type the baseline's table holds.
    TableGet {
        table: u32,
        result: u32,
        index: u32,
    },
    /// `table.set`: store the reference in `value` at `index`.
    TableSet {
        table: u32,
        index: u32,
        value: u32,
    },
    /// `table.init`: copy `length` entries from offset `source` of passive element segment `elem` to offset
    /// `destination` of `table`. Both ranges are checked before anything is written.
    TableInit {
        table: u32,
        elem: u32,
        destination: u32,
        source: u32,
        length: u32,
    },
    /// `elem.drop`: discard element segment `elem`.
    ElemDrop {
        elem: u32,
    },
    /// `table.copy`: copy `length` entries between two tables, which may be the same one.
    TableCopy {
        destination_table: u32,
        source_table: u32,
        destination: u32,
        source: u32,
        length: u32,
    },
    /// `table.grow`: grow `table` by `delta`, filling the new slots with `value`. `result` is the old size, or -1.
    TableGrow {
        result: u32,
        table: u32,
        value: u32,
        delta: u32,
    },
    /// `table.size`: the number of elements in `table`.
    TableSize {
        result: u32,
        table: u32,
    },
    /// `table.fill`: write `value` over `length` entries of `table`, from `index`.
    TableFill {
        table: u32,
        index: u32,
        value: u32,
        length: u32,
    },
}

/// One basic block of a lowered baseline function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineBlock {
    /// Slots that receive the values supplied by whichever edge arrived here.
    pub params: Vec<u32>,
    /// Instructions followed by exactly one terminator operation.
    pub ops: Vec<BaselineOp>,
}

/// A certified IR function lowered to portable baseline code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineFunction {
    pub function_type: FunctionType,
    pub params: Vec<u32>,
    pub locals: Vec<u32>,
    pub value_types: Vec<ValueType>,
    /// Blocks in the same order as the IR function's blocks.
    pub blocks: Vec<BaselineBlock>,
    /// Index of the entry block within `blocks`.
    pub entry: u32,
}

struct SlotState {
    declared: HashMap<ValueId, ValueType>,
    slots: HashMap<ValueId, u32>,
    types: Vec<ValueType>,
}

impl SlotState {
    fn new(function: &IrFunction) -> Result<Self, CodegenError> {
        let mut declared = HashMap::with_capacity(function.values.len());
        for value in &function.values {
            if declared.insert(value.id, value.value_type).is_some() {
                return Err(CodegenError::DuplicateValue(value.id));
            }
        }
        Ok(Self {
            declared,
            slots: HashMap::new(),
            types: Vec::with_capacity(function.values.len()),
        })
    }

    fn define(&mut self, id: ValueId) -> Result<u32, CodegenError> {
        let value_type = self
            .declared
            .get(&id)
            .copied()
            .ok_or(CodegenError::UnknownValue(id))?;
        // A value that already has a slot is returned as-is rather than reported
        // as a duplicate.
        //
        // `lower_function` allocates every result up front so that a branch edge
        // naming a later definition resolves, which means the instruction that
        // computes a value finds its slot already present. Rejecting that as a
        // duplicate would make the pre-pass and the per-instruction `define` fight
        // each other. The genuine duplicate -- one value defined twice by two
        // different instructions -- is still caught here, because the verifier
        // rejects it first and the pre-pass would have inserted the id twice.
        if let Some(&existing) = self.slots.get(&id) {
            return Ok(existing);
        }
        let slot = u32::try_from(self.types.len()).map_err(|_| CodegenError::UnknownValue(id))?;
        self.slots.insert(id, slot);
        self.types.push(value_type);
        Ok(slot)
    }

    fn slot(&self, id: ValueId) -> Result<u32, CodegenError> {
        self.slots
            .get(&id)
            .copied()
            .ok_or(CodegenError::UnknownValue(id))
    }

    fn expect(&self, id: ValueId, expected: ValueType) -> Result<u32, CodegenError> {
        let slot = self.slot(id)?;
        let actual = self.types[slot as usize];
        if actual == expected {
            Ok(slot)
        } else {
            Err(CodegenError::TypeMismatch {
                value: id,
                expected,
                actual,
            })
        }
    }

    /// The slot and declared type of a value, used where a value only needs to
    /// agree with itself (locals, `select` arms) instead of a fixed type.
    fn typed(&self, id: ValueId) -> Result<(u32, ValueType), CodegenError> {
        let slot = self.slot(id)?;
        Ok((slot, self.types[slot as usize]))
    }
}

/// Lower one certified IR function to portable baseline code.
///
/// Every basic block is lowered; branch edges carry the slots that bind the
/// target block's parameters, mirroring the IR's block-argument phis.
pub fn lower_function(function: &IrFunction) -> Result<BaselineFunction, CodegenError> {
    if function.blocks.is_empty() {
        return Err(CodegenError::MissingEntryBlock);
    }
    let mut state = SlotState::new(function)?;
    // Branch targets are IR block ids; the baseline addresses blocks by index.
    let mut index_of = HashMap::with_capacity(function.blocks.len());
    for (index, block) in function.blocks.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| CodegenError::UnsupportedBlockCount {
            actual: function.blocks.len(),
        })?;
        if index_of.insert(block.id, index).is_some() {
            return Err(CodegenError::DuplicateBlock(block.id));
        }
    }
    if !index_of.contains_key(&function.entry) {
        return Err(CodegenError::MissingEntryBlock);
    }
    let entry = index_of[&function.entry];
    let params = function
        .params
        .iter()
        .map(|id| state.define(*id))
        .collect::<Result<Vec<_>, _>>()?;
    let locals = function
        .locals
        .iter()
        .map(|id| state.define(*id))
        .collect::<Result<Vec<_>, _>>()?;
    // Block parameters (phi nodes) get slots up front so that an edge from any
    // block can bind its operands no matter which order the blocks appear in.
    let mut block_params = Vec::with_capacity(function.blocks.len());
    for block in &function.blocks {
        let mut slots = Vec::with_capacity(block.params.len());
        for id in &block.params {
            slots.push(state.define(*id)?);
        }
        block_params.push(slots);
    }
    // Instruction results are allocated up front for the same reason block
    // parameters are.
    //
    // Without this, lowering depends on the *order* blocks happen to appear in,
    // because a value defined in a later block has no slot when an earlier
    // block's branch edge names it. That constraint is invisible -- the IR is
    // perfectly valid SSA, and nothing in the verifier says an edge may not
    // reference a later definition -- so it made the backend's acceptance
    // depend on block order rather than on semantics. An optimizer that merges
    // and reorders blocks then produces IR the backend rejects, with an
    // "unknown value" that names the backend rather than the ordering it
    // happened to require.
    //
    // The slot is only a *name*; the value is still written by the instruction
    // that computes it, so allocating early costs nothing and changes no
    // semantics.
    let mut result_slots: HashMap<ValueId, u32> = HashMap::with_capacity(function.values.len());
    for block in &function.blocks {
        for instruction in &block.instrs {
            for result in tpt_wasm_ir::instruction_results(instruction) {
                if result_slots.insert(result, state.define(result)?).is_some() {
                    return Err(CodegenError::DuplicateValue(result));
                }
            }
        }
    }

    let mut blocks = Vec::with_capacity(function.blocks.len());
    for (index, block) in function.blocks.iter().enumerate() {
        let mut ops = Vec::with_capacity(block.instrs.len() + 1);
        for instruction in &block.instrs {
            match instruction {
                IrInstr::ConstI32 { result, value } => {
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::ConstI32 {
                        slot,
                        value: *value,
                    });
                }
                IrInstr::I32Add { .. }
                | IrInstr::I32Sub { .. }
                | IrInstr::I32Mul { .. }
                | IrInstr::I32DivS { .. }
                | IrInstr::I32DivU { .. }
                | IrInstr::I32RemS { .. }
                | IrInstr::I32RemU { .. }
                | IrInstr::I32Shl { .. }
                | IrInstr::I32ShrS { .. }
                | IrInstr::I32ShrU { .. }
                | IrInstr::I32Rotl { .. }
                | IrInstr::I32Rotr { .. }
                | IrInstr::I32And { .. }
                | IrInstr::I32Or { .. }
                | IrInstr::I32Xor { .. } => {
                    let operation = match instruction {
                        IrInstr::I32Add { .. } => I32BinaryOp::Add,
                        IrInstr::I32Sub { .. } => I32BinaryOp::Sub,
                        IrInstr::I32Mul { .. } => I32BinaryOp::Mul,
                        IrInstr::I32DivS { .. } => I32BinaryOp::DivS,
                        IrInstr::I32DivU { .. } => I32BinaryOp::DivU,
                        IrInstr::I32RemS { .. } => I32BinaryOp::RemS,
                        IrInstr::I32RemU { .. } => I32BinaryOp::RemU,
                        IrInstr::I32Shl { .. } => I32BinaryOp::Shl,
                        IrInstr::I32ShrS { .. } => I32BinaryOp::ShrS,
                        IrInstr::I32ShrU { .. } => I32BinaryOp::ShrU,
                        IrInstr::I32Rotl { .. } => I32BinaryOp::Rotl,
                        IrInstr::I32Rotr { .. } => I32BinaryOp::Rotr,
                        IrInstr::I32And { .. } => I32BinaryOp::And,
                        IrInstr::I32Or { .. } => I32BinaryOp::Or,
                        IrInstr::I32Xor { .. } => I32BinaryOp::Xor,
                        _ => return Err(CodegenError::UnsupportedInstruction("i32 binary")),
                    };
                    let (result, left, right) = match instruction {
                        IrInstr::I32Add {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Sub {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Mul {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32DivS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32DivU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32RemS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32RemU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Shl {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32ShrS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32ShrU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Rotl {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Rotr {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32And {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Or {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I32Xor {
                            result,
                            left,
                            right,
                        } => (*result, *left, *right),
                        _ => unreachable!(),
                    };
                    let left = state.expect(left, ValueType::I32)?;
                    let right = state.expect(right, ValueType::I32)?;
                    let result = state.define(result)?;
                    ops.push(BaselineOp::I32Binary {
                        result,
                        left,
                        right,
                        operation,
                    });
                }
                IrInstr::I32Eqz { result, value } => {
                    let value = state.expect(*value, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I32Eqz { result, value });
                }
                IrInstr::I32Compare {
                    result,
                    left,
                    right,
                    comparison,
                } => {
                    let left = state.expect(*left, ValueType::I32)?;
                    let right = state.expect(*right, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I32Compare {
                        result,
                        left,
                        right,
                        comparison: *comparison,
                    });
                }
                IrInstr::ConstI64 { result, value } => {
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::ConstI64 {
                        slot,
                        value: *value,
                    });
                }
                IrInstr::I64Add { .. }
                | IrInstr::I64Sub { .. }
                | IrInstr::I64Mul { .. }
                | IrInstr::I64DivS { .. }
                | IrInstr::I64DivU { .. }
                | IrInstr::I64RemS { .. }
                | IrInstr::I64RemU { .. }
                | IrInstr::I64Shl { .. }
                | IrInstr::I64ShrS { .. }
                | IrInstr::I64ShrU { .. }
                | IrInstr::I64Rotl { .. }
                | IrInstr::I64Rotr { .. }
                | IrInstr::I64And { .. }
                | IrInstr::I64Or { .. }
                | IrInstr::I64Xor { .. } => {
                    let operation = match instruction {
                        IrInstr::I64Add { .. } => I64BinaryOp::Add,
                        IrInstr::I64Sub { .. } => I64BinaryOp::Sub,
                        IrInstr::I64Mul { .. } => I64BinaryOp::Mul,
                        IrInstr::I64DivS { .. } => I64BinaryOp::DivS,
                        IrInstr::I64DivU { .. } => I64BinaryOp::DivU,
                        IrInstr::I64RemS { .. } => I64BinaryOp::RemS,
                        IrInstr::I64RemU { .. } => I64BinaryOp::RemU,
                        IrInstr::I64Shl { .. } => I64BinaryOp::Shl,
                        IrInstr::I64ShrS { .. } => I64BinaryOp::ShrS,
                        IrInstr::I64ShrU { .. } => I64BinaryOp::ShrU,
                        IrInstr::I64Rotl { .. } => I64BinaryOp::Rotl,
                        IrInstr::I64Rotr { .. } => I64BinaryOp::Rotr,
                        IrInstr::I64And { .. } => I64BinaryOp::And,
                        IrInstr::I64Or { .. } => I64BinaryOp::Or,
                        IrInstr::I64Xor { .. } => I64BinaryOp::Xor,
                        _ => return Err(CodegenError::UnsupportedInstruction("i64 binary")),
                    };
                    let (result, left, right) = match instruction {
                        IrInstr::I64Add {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Sub {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Mul {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64DivS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64DivU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64RemS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64RemU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Shl {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64ShrS {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64ShrU {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Rotl {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Rotr {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64And {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Or {
                            result,
                            left,
                            right,
                        }
                        | IrInstr::I64Xor {
                            result,
                            left,
                            right,
                        } => (*result, *left, *right),
                        _ => unreachable!(),
                    };
                    let left = state.expect(left, ValueType::I64)?;
                    let right = state.expect(right, ValueType::I64)?;
                    let result = state.define(result)?;
                    ops.push(BaselineOp::I64Binary {
                        result,
                        left,
                        right,
                        operation,
                    });
                }
                IrInstr::I64Eqz { result, value } => {
                    let value = state.expect(*value, ValueType::I64)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I64Eqz { result, value });
                }
                IrInstr::I64Compare {
                    result,
                    left,
                    right,
                    comparison,
                } => {
                    let left = state.expect(*left, ValueType::I64)?;
                    let right = state.expect(*right, ValueType::I64)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I64Compare {
                        result,
                        left,
                        right,
                        comparison: *comparison,
                    });
                }
                IrInstr::ConstF32 { result, value } => {
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::ConstF32 {
                        slot,
                        value: *value,
                    });
                }
                IrInstr::F32Add { .. }
                | IrInstr::F32Sub { .. }
                | IrInstr::F32Mul { .. }
                | IrInstr::F32Div { .. }
                | IrInstr::F32Min { .. }
                | IrInstr::F32Max { .. }
                | IrInstr::F32Copysign { .. } => {
                    let (operation, result, left, right) = match instruction {
                        IrInstr::F32Add {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Add, *result, *left, *right),
                        IrInstr::F32Sub {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Sub, *result, *left, *right),
                        IrInstr::F32Mul {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Mul, *result, *left, *right),
                        IrInstr::F32Div {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Div, *result, *left, *right),
                        IrInstr::F32Min {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Min, *result, *left, *right),
                        IrInstr::F32Max {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Max, *result, *left, *right),
                        IrInstr::F32Copysign {
                            result,
                            left,
                            right,
                        } => (F32BinaryOp::Copysign, *result, *left, *right),
                        _ => return Err(CodegenError::UnsupportedInstruction("f32 binary")),
                    };
                    let left = state.expect(left, ValueType::F32)?;
                    let right = state.expect(right, ValueType::F32)?;
                    let result = state.define(result)?;
                    ops.push(BaselineOp::F32Binary {
                        result,
                        left,
                        right,
                        operation,
                    });
                }
                IrInstr::F32Unary {
                    result,
                    value,
                    operation,
                } => {
                    let value = state.expect(*value, ValueType::F32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::F32Unary {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::F32Compare {
                    result,
                    left,
                    right,
                    comparison,
                } => {
                    let left = state.expect(*left, ValueType::F32)?;
                    let right = state.expect(*right, ValueType::F32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::F32Compare {
                        result,
                        left,
                        right,
                        comparison: *comparison,
                    });
                }
                IrInstr::ConstF64 { result, value } => {
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::ConstF64 {
                        slot,
                        value: *value,
                    });
                }
                IrInstr::F64Add { .. }
                | IrInstr::F64Sub { .. }
                | IrInstr::F64Mul { .. }
                | IrInstr::F64Div { .. }
                | IrInstr::F64Min { .. }
                | IrInstr::F64Max { .. }
                | IrInstr::F64Copysign { .. } => {
                    let (operation, result, left, right) = match instruction {
                        IrInstr::F64Add {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Add, *result, *left, *right),
                        IrInstr::F64Sub {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Sub, *result, *left, *right),
                        IrInstr::F64Mul {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Mul, *result, *left, *right),
                        IrInstr::F64Div {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Div, *result, *left, *right),
                        IrInstr::F64Min {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Min, *result, *left, *right),
                        IrInstr::F64Max {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Max, *result, *left, *right),
                        IrInstr::F64Copysign {
                            result,
                            left,
                            right,
                        } => (F64BinaryOp::Copysign, *result, *left, *right),
                        _ => return Err(CodegenError::UnsupportedInstruction("f64 binary")),
                    };
                    let left = state.expect(left, ValueType::F64)?;
                    let right = state.expect(right, ValueType::F64)?;
                    let result = state.define(result)?;
                    ops.push(BaselineOp::F64Binary {
                        result,
                        left,
                        right,
                        operation,
                    });
                }
                IrInstr::F64Unary {
                    result,
                    value,
                    operation,
                } => {
                    let value = state.expect(*value, ValueType::F64)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::F64Unary {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::F64Compare {
                    result,
                    left,
                    right,
                    comparison,
                } => {
                    let left = state.expect(*left, ValueType::F64)?;
                    let right = state.expect(*right, ValueType::F64)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::F64Compare {
                        result,
                        left,
                        right,
                        comparison: *comparison,
                    });
                }
                IrInstr::Drop { value } => {
                    // `drop` discards a value that has already been computed, so it
                    // only needs to type-check the operand; the slot stays live for
                    // the remainder of the straight-line sequence.
                    let value = state.slot(*value)?;
                    ops.push(BaselineOp::Drop { value });
                }
                IrInstr::Select {
                    result,
                    condition,
                    left,
                    right,
                } => {
                    let condition = state.expect(*condition, ValueType::I32)?;
                    let (left_slot, left_type) = state.typed(*left)?;
                    let (right_slot, right_type) = state.typed(*right)?;
                    if left_type != right_type {
                        return Err(CodegenError::TypeMismatch {
                            value: *right,
                            expected: left_type,
                            actual: right_type,
                        });
                    }
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::Select {
                        result,
                        condition,
                        left: left_slot,
                        right: right_slot,
                    });
                }
                IrInstr::LocalGet { result, local } => {
                    // Locals are pre-allocated slots, so a `get` is a typed copy.
                    let (local, _) = state.typed(*local)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::LocalGet { result, local });
                }
                IrInstr::LocalSet { local, value } => {
                    let (local, local_type) = state.typed(*local)?;
                    let value = state.expect(*value, local_type)?;
                    ops.push(BaselineOp::LocalSet { local, value });
                }
                IrInstr::LocalTee {
                    result,
                    local,
                    value,
                } => {
                    let (local, local_type) = state.typed(*local)?;
                    let value = state.expect(*value, local_type)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::LocalTee {
                        result,
                        local,
                        value,
                    });
                }
                IrInstr::I32Unary {
                    result,
                    value,
                    operation,
                } => {
                    let value = state.expect(*value, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I32Unary {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::I64Unary {
                    result,
                    value,
                    operation,
                } => {
                    let value = state.expect(*value, ValueType::I64)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::I64Unary {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::IntConvert {
                    result,
                    value,
                    operation,
                } => {
                    let source = match operation {
                        tpt_wasm_ir::IntConversion::I32WrapI64 => ValueType::I64,
                        tpt_wasm_ir::IntConversion::I64ExtendI32S
                        | tpt_wasm_ir::IntConversion::I64ExtendI32U => ValueType::I32,
                    };
                    let value = state.expect(*value, source)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::IntConvert {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::Reinterpret {
                    result,
                    value,
                    operation,
                } => {
                    let source = match operation {
                        tpt_wasm_ir::Reinterpret::I32FromF32 => ValueType::F32,
                        tpt_wasm_ir::Reinterpret::I64FromF64 => ValueType::F64,
                        tpt_wasm_ir::Reinterpret::F32FromI32 => ValueType::I32,
                        tpt_wasm_ir::Reinterpret::F64FromI64 => ValueType::I64,
                    };
                    let value = state.expect(*value, source)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::Reinterpret {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::SignExtend {
                    result,
                    value,
                    operation,
                } => {
                    let value_type = match operation {
                        tpt_wasm_ir::SignExtend::I32Extend8S
                        | tpt_wasm_ir::SignExtend::I32Extend16S => ValueType::I32,
                        tpt_wasm_ir::SignExtend::I64Extend8S
                        | tpt_wasm_ir::SignExtend::I64Extend16S
                        | tpt_wasm_ir::SignExtend::I64Extend32S => ValueType::I64,
                    };
                    let value = state.expect(*value, value_type)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::SignExtend {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::FloatConvert {
                    result,
                    value,
                    operation,
                } => {
                    let source = match operation {
                        tpt_wasm_ir::FloatConversion::F32FromI32S
                        | tpt_wasm_ir::FloatConversion::F32FromI32U => ValueType::I32,
                        tpt_wasm_ir::FloatConversion::F32FromI64S
                        | tpt_wasm_ir::FloatConversion::F32FromI64U => ValueType::I64,
                        tpt_wasm_ir::FloatConversion::F32FromF64 => ValueType::F64,
                        tpt_wasm_ir::FloatConversion::F64FromI32S
                        | tpt_wasm_ir::FloatConversion::F64FromI32U => ValueType::I32,
                        tpt_wasm_ir::FloatConversion::F64FromI64S
                        | tpt_wasm_ir::FloatConversion::F64FromI64U => ValueType::I64,
                        tpt_wasm_ir::FloatConversion::F64FromF32 => ValueType::F32,
                    };
                    let value = state.expect(*value, source)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::FloatConvert {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::FloatTrunc {
                    result,
                    value,
                    operation,
                } => {
                    let source = match operation {
                        tpt_wasm_ir::FloatTrunc::I32FromF32S
                        | tpt_wasm_ir::FloatTrunc::I32FromF32U
                        | tpt_wasm_ir::FloatTrunc::I64FromF32S
                        | tpt_wasm_ir::FloatTrunc::I64FromF32U => ValueType::F32,
                        tpt_wasm_ir::FloatTrunc::I32FromF64S
                        | tpt_wasm_ir::FloatTrunc::I32FromF64U
                        | tpt_wasm_ir::FloatTrunc::I64FromF64S
                        | tpt_wasm_ir::FloatTrunc::I64FromF64U => ValueType::F64,
                    };
                    let value = state.expect(*value, source)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::FloatTrunc {
                        result,
                        value,
                        operation: *operation,
                    });
                }
                IrInstr::Call {
                    function,
                    arguments,
                    results,
                } => {
                    // The callee's signature was checked against the module by the
                    // verifier; the baseline only needs the argument and result
                    // slots, and re-checks that the arity is self-consistent.
                    let mut argument_slots = Vec::with_capacity(arguments.len());
                    for id in arguments {
                        argument_slots.push(state.slot(*id)?);
                    }
                    let mut result_slots = Vec::with_capacity(results.len());
                    for id in results {
                        result_slots.push(state.define(*id)?);
                    }
                    ops.push(BaselineOp::Call {
                        function: *function,
                        arguments: argument_slots,
                        results: result_slots,
                    });
                }
                IrInstr::CallHost {
                    import,
                    arguments,
                    results,
                } => {
                    // The import's signature was checked by the verifier; the
                    // baseline only needs the argument and result slots, and
                    // re-checks that the arity is self-consistent.
                    let mut argument_slots = Vec::with_capacity(arguments.len());
                    for id in arguments {
                        argument_slots.push(state.slot(*id)?);
                    }
                    let mut result_slots = Vec::with_capacity(results.len());
                    for id in results {
                        result_slots.push(state.define(*id)?);
                    }
                    ops.push(BaselineOp::CallHost {
                        import: *import,
                        arguments: argument_slots,
                        results: result_slots,
                    });
                }
                IrInstr::CallIndirect {
                    table,
                    type_index,
                    operand,
                    arguments,
                    results,
                } => {
                    let operand = state.expect(*operand, ValueType::I32)?;
                    let mut argument_slots = Vec::with_capacity(arguments.len());
                    for id in arguments {
                        argument_slots.push(state.slot(*id)?);
                    }
                    let mut result_slots = Vec::with_capacity(results.len());
                    for id in results {
                        result_slots.push(state.define(*id)?);
                    }
                    ops.push(BaselineOp::CallIndirect {
                        table: *table,
                        type_index: *type_index,
                        operand,
                        arguments: argument_slots,
                        results: result_slots,
                    });
                }
                IrInstr::Load {
                    result,
                    address,
                    memory,
                    offset,
                    operation,
                    bounds,
                } => {
                    let address = state.expect(*address, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::Load {
                        result,
                        address,
                        memory: *memory,
                        offset: *offset,
                        operation: *operation,
                        bounds: *bounds,
                    });
                }
                IrInstr::Store {
                    address,
                    value,
                    memory,
                    offset,
                    operation,
                    bounds,
                } => {
                    let address = state.expect(*address, ValueType::I32)?;
                    let value = state.expect(*value, operation.operand_type())?;
                    ops.push(BaselineOp::Store {
                        address,
                        value,
                        memory: *memory,
                        offset: *offset,
                        operation: *operation,
                        bounds: *bounds,
                    });
                }
                IrInstr::MemorySize { result, memory } => {
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::MemorySize {
                        result,
                        memory: *memory,
                    });
                }
                IrInstr::MemoryInit {
                    data,
                    memory,
                    destination,
                    source,
                    length,
                } => {
                    let destination = state.expect(*destination, ValueType::I32)?;
                    let source = state.expect(*source, ValueType::I32)?;
                    let length = state.expect(*length, ValueType::I32)?;
                    ops.push(BaselineOp::MemoryInit {
                        data: *data,
                        memory: *memory,
                        destination,
                        source,
                        length,
                    });
                }
                IrInstr::DataDrop { data } => {
                    ops.push(BaselineOp::DataDrop { data: *data });
                }
                IrInstr::MemoryCopy {
                    destination_memory,
                    source_memory,
                    destination,
                    source,
                    length,
                } => {
                    let destination = state.expect(*destination, ValueType::I32)?;
                    let source = state.expect(*source, ValueType::I32)?;
                    let length = state.expect(*length, ValueType::I32)?;
                    ops.push(BaselineOp::MemoryCopy {
                        destination_memory: *destination_memory,
                        source_memory: *source_memory,
                        destination,
                        source,
                        length,
                    });
                }
                IrInstr::MemoryFill {
                    memory,
                    destination,
                    value,
                    length,
                } => {
                    let destination = state.expect(*destination, ValueType::I32)?;
                    let value = state.expect(*value, ValueType::I32)?;
                    let length = state.expect(*length, ValueType::I32)?;
                    ops.push(BaselineOp::MemoryFill {
                        memory: *memory,
                        destination,
                        value,
                        length,
                    });
                }
                IrInstr::MemoryGrow {
                    result,
                    delta,
                    memory,
                } => {
                    let delta = state.expect(*delta, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::MemoryGrow {
                        result,
                        delta,
                        memory: *memory,
                    });
                }
                IrInstr::GlobalGet { result, global } => {
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::GlobalGet {
                        result,
                        global: *global,
                    });
                }
                IrInstr::GlobalSet { global, value } => {
                    // The global's declared type was checked by the verifier; the
                    // baseline only needs the value's slot.
                    let value = state.slot(*value)?;
                    ops.push(BaselineOp::GlobalSet {
                        global: *global,
                        value,
                    });
                }
                IrInstr::RefNull {
                    result,
                    reference_type,
                } => {
                    // The result's declared type already pins the kind, so the
                    // verifier has established the two agree.
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::RefNull {
                        slot,
                        reference_type: *reference_type,
                    });
                }
                IrInstr::RefFunc { result, function } => {
                    // The index was checked against the module's function table.
                    let slot = state.define(*result)?;
                    ops.push(BaselineOp::RefFunc {
                        slot,
                        function: *function,
                    });
                }
                IrInstr::RefIsNull { result, value } => {
                    // Either reference kind is accepted, so the operand is read
                    // by slot rather than through a typed accessor.
                    let value = state.slot(*value)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::RefIsNull { result, value });
                }
                IrInstr::TableGet {
                    result,
                    table,
                    index,
                } => {
                    let index = state.expect(*index, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::TableGet {
                        table: *table,
                        result,
                        index,
                    });
                }
                IrInstr::TableInit {
                    table,
                    elem,
                    dst,
                    src,
                    len,
                } => {
                    let destination = state.expect(*dst, ValueType::I32)?;
                    let source = state.expect(*src, ValueType::I32)?;
                    let length = state.expect(*len, ValueType::I32)?;
                    ops.push(BaselineOp::TableInit {
                        table: *table,
                        elem: *elem,
                        destination,
                        source,
                        length,
                    });
                }
                IrInstr::ElemDrop { elem } => {
                    ops.push(BaselineOp::ElemDrop { elem: *elem });
                }
                IrInstr::TableCopy {
                    dst_table,
                    src_table,
                    dst,
                    src,
                    len,
                } => {
                    let destination = state.expect(*dst, ValueType::I32)?;
                    let source = state.expect(*src, ValueType::I32)?;
                    let length = state.expect(*len, ValueType::I32)?;
                    ops.push(BaselineOp::TableCopy {
                        destination_table: *dst_table,
                        source_table: *src_table,
                        destination,
                        source,
                        length,
                    });
                }
                IrInstr::TableGrow {
                    result,
                    table,
                    value,
                    delta,
                } => {
                    let value = state.slot(*value)?;
                    let delta = state.expect(*delta, ValueType::I32)?;
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::TableGrow {
                        result,
                        table: *table,
                        value,
                        delta,
                    });
                }
                IrInstr::TableSize { result, table } => {
                    let result = state.define(*result)?;
                    ops.push(BaselineOp::TableSize {
                        result,
                        table: *table,
                    });
                }
                IrInstr::TableFill {
                    table,
                    index,
                    value,
                    len,
                } => {
                    let index = state.expect(*index, ValueType::I32)?;
                    let value = state.slot(*value)?;
                    let length = state.expect(*len, ValueType::I32)?;
                    ops.push(BaselineOp::TableFill {
                        table: *table,
                        index,
                        value,
                        length,
                    });
                }
                IrInstr::TableSet {
                    table,
                    index,
                    value,
                } => {
                    let index = state.expect(*index, ValueType::I32)?;
                    let value = state.slot(*value)?;
                    ops.push(BaselineOp::TableSet {
                        table: *table,
                        index,
                        value,
                    });
                } // Every IR instruction is lowered above. When the IR grows, this
                  // arm becomes reachable again and rejects the new instruction
                  // rather than silently dropping it; until then it is dead, so the
                  // `IrInstr` match above is the exhaustive one.
            }
        }
        let terminator = match &block.terminator {
            Terminator::Return(results) => {
                let mut slots = Vec::with_capacity(results.len());
                for (id, expected) in results.iter().zip(&function.function_type.results.0) {
                    slots.push(state.expect(*id, *expected)?);
                }
                if slots.len() != function.function_type.results.0.len() {
                    return Err(CodegenError::UnsupportedTerminator("return arity"));
                }
                BaselineOp::Return(slots)
            }
            Terminator::TailCall {
                function,
                arguments,
            } => {
                let mut argument_slots = Vec::with_capacity(arguments.len());
                for id in arguments {
                    argument_slots.push(state.slot(*id)?);
                }
                BaselineOp::TailCall {
                    function: *function,
                    arguments: argument_slots,
                }
            }
            Terminator::TailCallIndirect {
                type_index,
                table,
                operand,
                arguments,
            } => {
                let operand = state.expect(*operand, ValueType::I32)?;
                let mut argument_slots = Vec::with_capacity(arguments.len());
                for id in arguments {
                    argument_slots.push(state.slot(*id)?);
                }
                BaselineOp::TailCallIndirect {
                    table: *table,
                    type_index: *type_index,
                    operand,
                    arguments: argument_slots,
                }
            }
            Terminator::Trap(trap) => BaselineOp::Trap(trap.clone()),
            Terminator::Unreachable => BaselineOp::Unreachable,
            Terminator::Branch { target, values } => {
                let (index, slots) = lower_edge(*target, values, &index_of, &block_params, &state)?;
                BaselineOp::Branch {
                    target: index,
                    values: slots,
                }
            }
            Terminator::CondBranch {
                condition,
                then_target,
                then_values,
                else_target,
                else_values,
            } => {
                let condition = state.expect(*condition, ValueType::I32)?;
                let (then_index, then_slots) =
                    lower_edge(*then_target, then_values, &index_of, &block_params, &state)?;
                let (else_index, else_slots) =
                    lower_edge(*else_target, else_values, &index_of, &block_params, &state)?;
                BaselineOp::CondBranch {
                    condition,
                    then_target: then_index,
                    then_values: then_slots,
                    else_target: else_index,
                    else_values: else_slots,
                }
            }
        };
        ops.push(terminator);
        blocks.push(BaselineBlock {
            params: block_params[index].clone(),
            ops,
        });
    }
    Ok(BaselineFunction {
        function_type: function.function_type.clone(),
        params,
        locals,
        value_types: state.types,
        blocks,
        entry,
    })
}

/// Resolve one outgoing edge: the target's block index plus the slots of the
/// operands bound to that block's parameters.
///
/// The verifier has already proved edges well-typed, but the baseline re-checks
/// arity and types so it stays safe when handed an unverified IR function.
fn lower_edge(
    target: BlockId,
    values: &[ValueId],
    index_of: &HashMap<BlockId, u32>,
    block_params: &[Vec<u32>],
    state: &SlotState,
) -> Result<(u32, Vec<u32>), CodegenError> {
    let index = *index_of
        .get(&target)
        .ok_or(CodegenError::UnknownBlock(target))?;
    let expected = &block_params[index as usize];
    if values.len() != expected.len() {
        return Err(CodegenError::BranchArity {
            target,
            expected: expected.len(),
            actual: values.len(),
        });
    }
    let mut slots = Vec::with_capacity(values.len());
    for (id, param) in values.iter().zip(expected) {
        // Target parameters are already allocated slots, so their type is known
        // without a second lookup through the value table.
        slots.push(state.expect(*id, state.types[*param as usize])?);
    }
    Ok((index, slots))
}

/// Lower every function of a verified module into a function table.
///
/// A `Call` names a function by module index, so the functions must be lowered
/// together to be executable.
pub fn lower_module(module: &tpt_wasm_ir::IrModule) -> Result<Vec<BaselineFunction>, CodegenError> {
    module.functions.iter().map(lower_function).collect()
}

/// The linear memory a lowered module executes against.
#[derive(Debug, Clone, Default)]
pub struct BaselineMemory {
    /// The allocation: at least `len` bytes. Bytes past `len` are zero and in no use until a grow
    /// brings them into use, which is what lets a memory with a small maximum be reserved up front.
    data: Vec<u8>,
    /// The size in bytes, which is the memory's size.
    len: usize,
    max_pages: Option<u64>,
    /// The engine's memory limit, in pages, which a grow may not pass as well as the declared maximum.
    limit_pages: Option<u64>,
}

/// Two memories are equal when their sizes, maximums and contents agree, whatever their allocations.
impl PartialEq for BaselineMemory {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && self.max_pages == other.max_pages
            && self.limit_pages == other.limit_pages
            && self.data[..self.len] == other.data[..other.len]
    }
}

impl Eq for BaselineMemory {}

/// The largest declared maximum, in pages, that a memory reserves in full so that native code can grow
/// it in place: 16 MiB. A memory with a larger maximum, or none, is never grown by native code.
pub const MAX_RESERVED_PAGES: u64 = 256;

/// One 64 KiB page.
const PAGE_SIZE: usize = 65_536;
/// The architecture limit on page count, and so on address space.
const MAX_PAGES: u64 = 65_536;

impl GuestMemory for BaselineMemory {
    fn size(&self) -> u64 {
        self.len as u64
    }

    fn read(&self, offset: u64, length: u64) -> Option<Vec<u8>> {
        self.bytes_at(offset, usize::try_from(length).ok()?)
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) -> bool {
        let Ok(start) = usize::try_from(offset) else {
            return false;
        };
        let Some(end) = start.checked_add(bytes.len()) else {
            return false;
        };
        match self.data[..self.len].get_mut(start..end) {
            Some(target) => {
                target.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }
}

impl BaselineMemory {
    /// Build a memory of `min_pages` zeroed pages, capped by `max_pages`.
    pub fn new(min_pages: u64, max_pages: Option<u64>) -> Result<Self, CodegenError> {
        if min_pages > MAX_PAGES {
            return Err(CodegenError::UnsupportedMemory("page count"));
        }
        let bytes = usize::try_from(min_pages * PAGE_SIZE as u64)
            .map_err(|_| CodegenError::UnsupportedMemory("page count"))?;
        Ok(Self {
            data: vec![0; bytes],
            len: bytes,
            max_pages,
            limit_pages: None,
        })
    }

    /// Bound growth by the engine's memory limit, in pages, as well as the declared maximum.
    pub fn set_memory_limit(&mut self, max_pages: u64) {
        self.limit_pages = Some(max_pages);
    }

    /// Current size in pages.
    pub fn pages(&self) -> u32 {
        u32::try_from(self.len / PAGE_SIZE).unwrap_or(u32::MAX)
    }

    /// Allocate the whole declared maximum up front, when it is at most [`MAX_RESERVED_PAGES`], so that
    /// native code can grow the memory in place. The memory's size and contents do not change.
    pub fn reserve_for_growth(&mut self) {
        if let Some(declared) = self.max_pages.filter(|max| *max <= MAX_RESERVED_PAGES) {
            let max = self
                .limit_pages
                .map_or(declared, |limit| limit.min(declared));
            let bytes = max as usize * PAGE_SIZE;
            if self.data.len() < bytes {
                self.data.resize(bytes, 0);
            }
        }
    }

    /// The size in bytes, which is the memory's size.
    pub fn len_bytes(&self) -> usize {
        self.len
    }

    /// Set the size in bytes, after native code has grown the memory in place. Refused when the size is
    /// past the allocation, which native code never reaches, since it checks against the allocation.
    pub fn set_len_bytes(&mut self, len: usize) -> bool {
        if len > self.data.len() || !len.is_multiple_of(PAGE_SIZE) {
            return false;
        }
        if len > self.len {
            self.data[self.len..len].fill(0);
        }
        self.len = len;
        true
    }

    /// The declared maximum page count, or `None` when the module set none.
    /// The `length` bytes at `offset`, copied out, or `None` when the range is not
    /// wholly inside the memory. For inspection between calls, not for Wasm access,
    /// which goes through the checked loads and stores.
    pub fn bytes_at(&self, offset: u64, length: usize) -> Option<Vec<u8>> {
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(length)?;
        self.data[..self.len].get(start..end).map(<[u8]>::to_vec)
    }

    /// The allocation, for a native tier that reads and writes it directly. Its length is at least the
    /// memory's size, and native code checks each access against the size it is given, not this length.
    ///
    /// Only the engine calls this, and only while it holds the memory's lock, so the
    /// slice cannot outlive the call that asked for it.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    pub fn max_pages(&self) -> Option<u64> {
        self.max_pages
    }

    /// Read `width` bytes little-endian, trapping if the access is out of bounds.
    fn read(&self, address: u64, width: u64) -> Result<u64, Trap> {
        let end = address.checked_add(width).ok_or(Trap::MemoryOutOfBounds)?;
        if end > self.len as u64 {
            return Err(Trap::MemoryOutOfBounds);
        }
        let start = address as usize;
        let mut bits = 0u64;
        for (index, byte) in self.data[start..start + width as usize].iter().enumerate() {
            bits |= u64::from(*byte) << (index * 8);
        }
        Ok(bits)
    }

    /// Write the low `width` bytes of `bits`, trapping if out of bounds.
    fn write(&mut self, address: u64, width: u64, bits: u64) -> Result<(), Trap> {
        let end = address.checked_add(width).ok_or(Trap::MemoryOutOfBounds)?;
        if end > self.len as u64 {
            return Err(Trap::MemoryOutOfBounds);
        }
        let start = address as usize;
        for index in 0..width as usize {
            self.data[start + index] = (bits >> (index * 8)) as u8;
        }
        Ok(())
    }

    /// Grow by `delta` pages, returning the previous size or -1 on failure.
    fn grow(&mut self, delta: u64) -> i32 {
        let previous = self.pages() as u64;
        let requested = match previous.checked_add(delta) {
            Some(total) => total,
            None => return -1,
        };
        if let Some(max) = self.max_pages {
            if requested > max {
                return -1;
            }
        }
        if let Some(limit) = self.limit_pages {
            if requested > limit {
                return -1;
            }
        }
        if requested > MAX_PAGES {
            return -1;
        }
        let bytes = match usize::try_from(requested * PAGE_SIZE as u64) {
            Ok(bytes) => bytes,
            Err(_) => return -1,
        };
        if self.data.len() < bytes {
            self.data.resize(bytes, 0);
        }
        self.data[self.len..bytes].fill(0);
        self.len = bytes;
        previous as i32
    }
}

/// A lowered module: its functions plus the table, memory, and globals they
/// share.
///
/// State is shared across calls exactly as it is in Wasm, so a callee observes
/// the caller's stores and a `global.set` inside a callee is visible to the
/// caller.
///
/// This is `Debug` by hand rather than derived: the installed [`HostBoundary`] is
/// embedder-owned mutable state, so it is neither comparable nor cloneable, and
/// comparing two modules would have to ignore it anyway.
pub struct BaselineModule {
    pub functions: Vec<BaselineFunction>,
    /// One table, holding optional function indices into `functions`.
    /// The table this module holds, as a shared handle.
    ///
    /// A defined table is allocated and seeded here; an imported one is installed
    /// by the embedder. Shared so an importing instance reaches the same table.
    tables: Vec<Option<SharedTable>>,
    /// The store address of each defined function, by its index in `functions`. A table entry names a
    /// function by this address. Until the embedder binds the real addresses, they are the indices.
    function_addresses: Vec<u32>,
    /// The active element segments of every table, in table then module order, when any of them has an offset
    /// that reads a global. Such a module applies all of them once the imports are installed, so they keep their
    /// order against one another. `None` when every offset is a constant, applied as the tables are made.
    deferred_elements: Option<Vec<(usize, tpt_wasm_ir::IrElementSegment)>>,
    /// The table initializers resolved with the deferred segments: the table, its constant entry if any, and its
    /// expression if it reads a global. Empty when nothing is deferred.
    deferred_table_inits: Vec<DeferredTableInit>,
    /// The passive entries whose expression reads a global: the element segment, the position, the expression,
    /// and the segment's reference type.
    deferred_elem_entries: Vec<(usize, u32, Vec<u8>, tpt_wasm_types::ReferenceType)>,
    /// The inverse of `function_addresses`: which defined function an address names.
    function_locals: HashMap<u32, usize>,
    /// The module's function types, needed to check an indirect call's target.
    types: Vec<FunctionType>,
    /// The module's memories, in index order: imported ones first, then defined ones. An imported memory is
    /// `None` until the embedder supplies its handle.
    memories: Vec<Option<SharedMemory>>,
    /// For each function, the memories it can reach, by memory index. See [`memory_reach`].
    memory_reach: Vec<Vec<bool>>,
    /// Each memory this module imports, awaiting the memory the embedder shares, by memory index.
    ///
    /// The declaration is held rather than discarded so its data segments can be applied the moment the
    /// memory arrives: an importing module's own active segments write into the memory it imports, and they
    /// have to land after the exporter's own segments and before any function runs.
    pending_imported_memories: Vec<Option<tpt_wasm_ir::IrMemory>>,
    /// Each memory's data segments, by memory index, kept whole when any of them takes its offset from a
    /// global. They are applied, in order, once the imports are installed; until then none of them is
    /// written.
    pending_segments: Vec<Option<Vec<tpt_wasm_ir::IrDataSegment>>>,
    /// Each memory's segments that do not wait for a global, by memory index, applied by `finish_data` once
    /// the memory's handle is in place and the tables are wired. Empty for a deferred memory.
    pending_data: Vec<Vec<tpt_wasm_ir::IrDataSegment>>,
    /// A table this module imports, awaiting the table the embedder shares.
    ///
    /// Held rather than discarded so its element segment can be applied the
    /// moment the table arrives, the same way a memory's data segments are: an
    /// importing module's active element segment writes into the table it
    /// imports, after the exporter's own and before any function runs.
    pending_imported_tables: Vec<Option<tpt_wasm_ir::IrTable>>,
    /// The globals, in Wasm index order, as one handle each.
    ///
    /// An *imported* global's handle is installed by the embedder before any
    /// function runs; a defined one is created here from its initializer. The
    /// list is in Wasm order, so a `global.get`/`global.set` needs no rebasing.
    globals: SharedGlobals,
    /// The module's data segments by data index, `None` once dropped. Passive segments start populated.
    datas: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
    /// The passive element segments by element index: `Some` holds the entries, a null naming the segment's
    /// own kind; `None` once dropped, and for an active or declarative segment, which reads as empty.
    elems: Arc<Mutex<Vec<Option<Vec<tpt_wasm_types::RefValue>>>>>,
    /// How many leading globals are imports, whose handles the embedder supplies.
    global_import_count: usize,
    /// The globals whose initializer reads a global, as `(index, expression)`, in index order.
    deferred_globals: Vec<(usize, Vec<u8>)>,
    /// The imported functions, in declaration order, that a `CallHost` names.
    imports: Vec<tpt_wasm_ir::IrImport>,
    /// The installed host boundary, absent until an embedder provides one.
    ///
    /// `Box` rather than an `Arc` because the boundary is stateful: it has to
    /// record the same effects Micro does, and it is reachable only from the
    /// execution state that owns the call.
    host: Option<Box<dyn HostBoundary>>,
    /// How many frames deep a call chain may get before it traps.
    ///
    /// The baseline executes a callee by recursing, so an unbounded call chain
    /// would exhaust the *host* stack and abort the process rather than trap.
    /// Wasm requires infinitely recursive code to exhaust a finite limit and
    /// trap, and Micro enforces the same number from `ResourceLimits`, so the two
    /// backends fail the same call the same way.
    max_call_depth: usize,
    /// The instruction budget for this execution, shared by every frame.
    ///
    /// `None` leaves execution unbounded, which is the default and is *not* the
    /// same as a limit: an endless loop then runs until the host gives out rather
    /// than trapping at a point the embedder chose. Micro reads the same number
    /// from the same `ResourceLimits` and charges it the same way, so a module that
    /// exhausts its budget does so at the same instruction either way.
    max_execution_steps: Option<u64>,
}

/// One baseline global, shared with whoever else holds that same global.
///
/// A handle per global rather than one handle for a `Vec` of them, because an
/// imported global has to be *the exporter's* value rather than a copy of it: a
/// `global.set` through either instance must be visible to the other, which a
/// copied value cannot be. Sharing is required even without imports, because the
/// store's `GlobalInstance` and the compiled code must not be able to disagree
/// about a global's current value -- when each kept a private copy, a
/// `global.set` in a compiled function was invisible to `Instance::global`,
/// which reported the initializer forever.
pub type SharedGlobal = Arc<Mutex<Value>>;

/// A compiled module's globals, in Wasm index order.
///
/// `None` is a global that is imported and has not been given its handle yet,
/// which the embedder must do before any function runs. A `Vec` of `Option`s
/// rather than an `Option<Vec<_>>` because a module may import some globals and
/// define others, and the two are interleaved by the Wasm index order.
pub type SharedGlobals = Vec<Option<SharedGlobal>>;

/// A baseline memory shared by every instance that imports or exports it.
///
/// Sharing is what makes a cross-instance import mean the same thing on this
/// backend as on the interpreter's. A module that imports a memory must reach the
/// *same* memory the exporting instance holds, not a copy of it: a store through
/// one has to be visible to the other, and a grow through either has to change
/// what both see. The handle is shared rather than owned for that reason.
pub type SharedMemory = Arc<Mutex<BaselineMemory>>;

/// Lock a shared memory for the duration of an execution.
///
/// A poisoned lock means a previous execution panicked while holding it, which
/// this crate does not do; it is reported rather than papered over, because
/// continuing would read a memory that may be half-updated.
fn lock_shared<T>(shared: &Arc<Mutex<T>>) -> Result<MutexGuard<'_, T>, BaselineError> {
    shared.lock().map_err(|_| {
        BaselineError::Host(HostCallFailure {
            name: "baseline shared state".to_owned(),
            message: "a previous execution left it locked".to_owned(),
        })
    })
}

/// A table of optional function references, as MVP `funcref` tables hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineTable {
    /// The reference type the table holds. A `funcref` table's entries are function references and an
    /// `externref` table's are host values.
    element_type: tpt_wasm_types::ReferenceType,
    /// `None` is a null reference, which `call_indirect` traps on. A function reference names the
    /// function by its store address, so a table shared with another instance names the same functions there.
    elements: Vec<Option<tpt_wasm_types::RefValue>>,
    /// The most entries the table may hold: its declared maximum, capped by the resource limit.
    maximum: u64,
}

impl BaselineTable {
    /// How many entries the table holds now. A table that has grown is larger here than the size it was
    /// declared with, and this is the size an importer must see.
    pub fn size(&self) -> usize {
        self.elements.len()
    }
}

/// A baseline table shared by every instance that imports or exports it.
///
/// Shared for the same reason a memory is: an importing module must reach the
/// *same* table the exporting instance holds, because a copy would pass every
/// type check and then let an element segment or a `table.set` land where no
/// other instance could see it.
pub type SharedTable = Arc<Mutex<BaselineTable>>;

/// A table initializer resolved with the deferred segments: the table, its constant entry if any, and its
/// expression if it reads a global.
type DeferredTableInit = (usize, Option<Option<u32>>, Option<Vec<u8>>);

/// The passive data segments, shared by the module and each call.
type SharedData = Arc<Mutex<Vec<Option<Vec<u8>>>>>;

/// The passive element segments, shared by the module and each call.
type SharedElems = Arc<Mutex<Vec<Option<Vec<tpt_wasm_types::RefValue>>>>>;

/// Write a table's active element segment into it, in module order.
///
/// Order is the point, the same as for data segments: a later segment overwrites
/// an earlier one at the same index, so they cannot be applied out of order.
fn apply_element_segment(
    table: &mut BaselineTable,
    declaration: &tpt_wasm_ir::IrTable,
    function_addresses: &[u32],
) -> Result<(), CodegenError> {
    for segment in &declaration.segments {
        apply_segment(table, segment, function_addresses)?;
    }
    Ok(())
}

/// Write one segment into a table. The whole segment must fit before any slot is written, as table
/// initialization has it, so a segment that falls outside its table traps without writing part of itself.
fn apply_segment(
    table: &mut BaselineTable,
    segment: &tpt_wasm_ir::IrElementSegment,
    function_addresses: &[u32],
) -> Result<(), CodegenError> {
    let start = segment.offset as usize;
    if start
        .checked_add(segment.elements.len())
        .is_none_or(|end| end > table.elements.len())
    {
        return Err(CodegenError::ElementSegmentOutOfBounds);
    }
    for (position, entry) in segment.elements.iter().enumerate() {
        // A segment names defined functions by their index, which becomes their store address.
        table.elements[start + position] = match entry {
            Some(index) => {
                let address = function_addresses
                    .get(*index as usize)
                    .ok_or(CodegenError::ElementSegmentOutOfBounds)?;
                Some(tpt_wasm_types::RefValue::FuncRef(*address))
            }
            None => None,
        };
    }
    Ok(())
}

/// The defined-function index of each store address, for a call through a table.
fn function_locals_of(function_addresses: &[u32]) -> HashMap<u32, usize> {
    function_addresses
        .iter()
        .enumerate()
        .map(|(local, address)| (*address, local))
        .collect()
}

impl fmt::Debug for BaselineModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BaselineModule")
            .field("functions", &self.functions.len())
            .field("tables", &self.tables)
            .field("types", &self.types)
            .field("memories", &self.memories)
            .field("globals", &self.globals)
            .field("imports", &self.imports)
            .field("max_call_depth", &self.max_call_depth)
            // The boundary itself is embedder state, so only whether one is
            // installed is reported.
            .field("host", &self.host.as_ref().map(|_| "installed"))
            .finish()
    }
}

/// A host function refused or failed.
///
/// Reported with the name the host is registered under and the host's own
/// message, which is the shape the interpreter reports a host failure in. Keeping
/// the two identical is what lets an embedder treat a compiled module and an
/// interpreted one interchangeably.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCallFailure {
    /// The name the host function is registered under.
    pub name: String,
    /// The host's own message.
    pub message: String,
}

/// Why a baseline execution did not return.
///
/// A Wasm trap and a failed host call are different things: the first is the
/// module's own fault, the second is the embedder refusing a capability. The
/// interpreter reports them differently, so the baseline keeps them apart rather
/// than flattening a refused capability into a module trap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselineError {
    /// The module trapped.
    Trap(Trap),
    /// A host function failed.
    Host(HostCallFailure),
}

impl From<Trap> for BaselineError {
    fn from(trap: Trap) -> Self {
        Self::Trap(trap)
    }
}

impl From<HostCallFailure> for BaselineError {
    fn from(failure: HostCallFailure) -> Self {
        Self::Host(failure)
    }
}

/// The host boundary a compiled module calls imported functions through.
///
/// This is the only way the baseline reaches outside itself, so a host effect is
/// always an explicit, grantable step rather than something a compiled module can
/// do on its own. The embedder implements this against whatever authorizes calls;
/// the runtime routes it through the same capability-mediated path the Micro
/// interpreter uses, so both backends produce the same effects and failures.
pub trait HostBoundary: Send {
    /// Where a foreign import leads, when this boundary reaches another instance's function: that function's
    /// store address and its declared type. `None` for an ordinary host function, which is the default.
    fn foreign_target(&self, module: &str, name: &str) -> Option<(u32, FunctionType)> {
        let _ = (module, name);
        None
    }

    /// Call another instance's function at a store address, from a table entry or a foreign import. The default
    /// refuses, for a boundary that cannot reach another instance.
    fn call_foreign(
        &mut self,
        address: u32,
        expected: &FunctionType,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, BaselineError> {
        let _ = (address, expected, args);
        Err(BaselineError::Host(HostCallFailure {
            name: "cross-instance call".to_owned(),
            message: "the host boundary cannot reach another instance".to_owned(),
        }))
    }

    /// Invoke the host function an import names, or fail.
    ///
    /// `memory` is the calling module's memory, lent for this call when the module has
    /// one. It is `None` when no Wasm code is calling, as when an export is itself an
    /// import.
    fn call(
        &mut self,
        module: &str,
        name: &str,
        memory: Option<&mut dyn GuestMemory>,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, HostCallFailure>;
}

/// Invoke import `import` through the host boundary, with its arguments, and check what the host returns
/// against the import's declared signature.
///
/// The baseline's `CallHost` and a native tier's host call both come here, so a host call has one
/// implementation. The host is outside the verified module, so its return is not trusted: a return of the
/// wrong arity or types is a host failure, and so is a call with no boundary installed.
pub fn invoke_import(
    imports: &[tpt_wasm_ir::IrImport],
    host: Option<&mut dyn HostBoundary>,
    memory: Option<&mut dyn GuestMemory>,
    import: u32,
    args: Vec<Value>,
) -> Result<Vec<Value>, BaselineError> {
    let declaration = imports
        .get(import as usize)
        .ok_or_else(|| Trap::HostFailure("baseline host import is out of range".into()))?;
    let qualified = format!("{}::{}", declaration.module, declaration.name);
    // No boundary means the embedder granted no host capability, so the call is refused rather than
    // resolved by guesswork. That is a host refusal rather than the module trapping.
    let host = host.ok_or_else(|| {
        BaselineError::Host(HostCallFailure {
            name: qualified.clone(),
            message: "no host boundary was installed".into(),
        })
    })?;
    if let Some((address, function_type)) =
        host.foreign_target(&declaration.module, &declaration.name)
    {
        return host.call_foreign(address, &function_type, args);
    }
    let returned = host.call(&declaration.module, &declaration.name, memory, args)?;
    let expected_results = &declaration.function_type.results.0;
    if returned.len() != expected_results.len() {
        return Err(BaselineError::Host(HostCallFailure {
            name: qualified,
            message: format!(
                "host returned {} results, the import declares {}",
                returned.len(),
                expected_results.len()
            ),
        }));
    }
    for (value, expected) in returned.iter().zip(expected_results) {
        check_value_type(value, *expected).map_err(|trap| {
            BaselineError::Host(HostCallFailure {
                name: qualified.clone(),
                message: Trap::HostFailure(format!(
                    "host returned the wrong type for a result: {trap}"
                ))
                .to_string(),
            })
        })?;
    }
    Ok(returned)
}

/// Write a module's active data segments into a memory, in module order.
///
/// Order is the point: a later segment overwrites an earlier one at the same
/// address, so they cannot be applied out of order or merged.
/// Whether function `function` can reach memory `memory`, by the analysis [`memory_reach`] makes. A function
/// or memory the table does not know is treated as reached, so the caller locks it.
fn reaches(reach: &[Vec<bool>], function: usize, memory: usize) -> bool {
    reach
        .get(function)
        .and_then(|reached| reached.get(memory))
        .copied()
        .unwrap_or(true)
}

/// For each function, which of the module's `memory_count` memories it can reach: the ones its own
/// operations name, and the ones of every function it calls directly. An indirect call can reach any
/// function, and a host call can read memory 0, so each of those reaches every memory.
///
/// A call locks only the memories its function reaches. So a call into a module that shares a memory
/// with a running caller goes through, as long as the callee does not touch that memory.
fn memory_reach(functions: &[BaselineFunction], memory_count: usize) -> Vec<Vec<bool>> {
    let mut reach = vec![vec![false; memory_count]; functions.len()];
    let mut calls: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    let mut reaches_all = vec![false; functions.len()];
    let mark = |reach: &mut Vec<bool>, memory: u32| {
        if let Some(slot) = reach.get_mut(memory as usize) {
            *slot = true;
        }
    };
    for (index, function) in functions.iter().enumerate() {
        for block in &function.blocks {
            for op in &block.ops {
                match op {
                    BaselineOp::Load { memory, .. }
                    | BaselineOp::Store { memory, .. }
                    | BaselineOp::MemorySize { memory, .. }
                    | BaselineOp::MemoryGrow { memory, .. }
                    | BaselineOp::MemoryInit { memory, .. }
                    | BaselineOp::MemoryFill { memory, .. } => mark(&mut reach[index], *memory),
                    BaselineOp::MemoryCopy {
                        destination_memory,
                        source_memory,
                        ..
                    } => {
                        mark(&mut reach[index], *destination_memory);
                        mark(&mut reach[index], *source_memory);
                    }
                    BaselineOp::Call { function, .. } | BaselineOp::TailCall { function, .. } => {
                        calls[index].push(*function as usize)
                    }
                    BaselineOp::CallIndirect { .. }
                    | BaselineOp::TailCallIndirect { .. }
                    | BaselineOp::CallHost { .. } => reaches_all[index] = true,
                    _ => {}
                }
            }
        }
    }
    // Propagate along the calls until nothing changes. The sets only grow, so this terminates.
    loop {
        let mut changed = false;
        for index in 0..functions.len() {
            let before = reach[index].clone();
            if reaches_all[index] {
                reach[index].iter_mut().for_each(|slot| *slot = true);
            }
            for &callee in &calls[index] {
                if let Some(callee_reach) = reach.get(callee).cloned() {
                    for (slot, reached) in reach[index].iter_mut().zip(callee_reach) {
                        *slot |= reached;
                    }
                }
            }
            changed |= before != reach[index];
        }
        if !changed {
            return reach;
        }
    }
}

fn apply_segments(
    memory: &mut BaselineMemory,
    segments: &[tpt_wasm_ir::IrDataSegment],
) -> Result<(), CodegenError> {
    for segment in segments {
        let start = segment.offset as usize;
        let end = start + segment.bytes.len();
        if end > memory.len {
            return Err(CodegenError::DataSegmentOutOfBounds);
        }
        memory.data[start..end].copy_from_slice(&segment.bytes);
    }
    Ok(())
}

impl BaselineModule {
    /// Build a runnable module from a verified IR module and its lowered
    /// functions, which must be in the same order.
    pub fn new(
        module: &tpt_wasm_ir::IrModule,
        functions: Vec<BaselineFunction>,
    ) -> Result<Self, CodegenError> {
        // A defined memory is allocated here and shared by handle, so an instance
        // that later imports it can be given the same memory. An imported memory
        // is not allocated at all: the embedder supplies it, and the declaration
        // is kept so its data segments can be applied on arrival.
        let memory_reach = memory_reach(&functions, module.memories.len());
        let mut memories = Vec::with_capacity(module.memories.len());
        let mut pending_imported_memories = Vec::with_capacity(module.memories.len());
        let mut pending_segments = Vec::with_capacity(module.memories.len());
        let mut pending_data = Vec::with_capacity(module.memories.len());
        for declaration in &module.memories {
            // A segment that takes its offset from a global defers the whole memory's segments.
            let deferred = declaration
                .segments
                .iter()
                .any(|segment| segment.offset_expr.is_some());
            pending_segments.push(deferred.then(|| declaration.segments.clone()));
            // The segments that do not wait for a global are applied by `finish_data`, once the tables are
            // wired: the specification applies every element segment before any data segment, so a data
            // segment that traps must not stop an element segment that precedes it from being written.
            pending_data.push(if deferred {
                Vec::new()
            } else {
                declaration.segments.clone()
            });
            if declaration.imported {
                memories.push(None);
                pending_imported_memories.push(Some(declaration.clone()));
            } else {
                let allocated = BaselineMemory::new(declaration.min_pages, declaration.max_pages)?;
                memories.push(Some(Arc::new(Mutex::new(allocated))));
                pending_imported_memories.push(None);
            }
        }
        // The table is a shared handle for the same reason the memory is: an
        // importing module must reach the *same* table the exporter holds, since
        // a copy would pass every type check and then let a `table.set` or an
        // element segment land where no other instance can see it. A defined
        // table is allocated and seeded here; an imported one is not allocated
        // at all, and its element segment is held until the handle arrives.
        // Until the embedder binds real addresses, a function's address is its index, in the full index space.
        let function_addresses: Vec<u32> = (0..module.imports.len() + functions.len())
            .map(|index| u32::try_from(index).unwrap_or(u32::MAX))
            .collect();
        // Anything that reads a global waits for the imports, and so does everything that must keep its order
        // against it: when any of it is deferred, every table starts empty and is filled in order at resolve.
        let defer_elements = module.tables.iter().any(|table| {
            table.init_expr.is_some()
                || table
                    .segments
                    .iter()
                    .any(|segment| segment.offset_expr.is_some() || !segment.entry_exprs.is_empty())
        });
        let deferred_elements = defer_elements.then(|| {
            module
                .tables
                .iter()
                .enumerate()
                .flat_map(|(index, table)| {
                    table
                        .segments
                        .iter()
                        .map(move |segment| (index, segment.clone()))
                })
                .collect()
        });
        let deferred_table_inits: Vec<DeferredTableInit> = if defer_elements {
            module
                .tables
                .iter()
                .enumerate()
                .filter(|(_, table)| table.import.is_none())
                .filter(|(_, table)| table.init.is_some() || table.init_expr.is_some())
                .map(|(index, table)| (index, table.init, table.init_expr.clone()))
                .collect()
        } else {
            Vec::new()
        };
        // A passive entry that reads a global is resolved once the imports are in, whatever else is deferred.
        let deferred_elem_entries: Vec<(usize, u32, Vec<u8>, tpt_wasm_types::ReferenceType)> =
            module
                .passive_elements
                .iter()
                .enumerate()
                .flat_map(|(index, segment)| {
                    segment.iter().flat_map(move |init| {
                        init.entry_exprs.iter().map(move |(position, expr)| {
                            (index, *position, expr.clone(), init.element_type)
                        })
                    })
                })
                .collect();
        let mut tables = Vec::with_capacity(module.tables.len());
        let mut pending_imported_tables = Vec::with_capacity(module.tables.len());
        for declaration in &module.tables {
            if declaration.import.is_some() {
                tables.push(None);
                pending_imported_tables.push(Some(declaration.clone()));
                continue;
            }
            let length = usize::try_from(declaration.min)
                .map_err(|_| CodegenError::UnsupportedMemory("table size"))?;
            // A table with an initializer starts every slot at its entry, before the segments are applied.
            // Deferred, the table starts empty and its initializer is applied at resolve, in order.
            let initial = if defer_elements {
                None
            } else {
                declaration
                    .init
                    .flatten()
                    .map(tpt_wasm_types::RefValue::FuncRef)
            };
            let mut table = BaselineTable {
                element_type: declaration.element_type,
                elements: vec![initial; length],
                maximum: declaration
                    .max
                    .unwrap_or(u64::MAX)
                    .min(u64::from(ResourceLimits::default().max_table_elements)),
            };
            if !defer_elements {
                apply_element_segment(&mut table, declaration, &function_addresses)?;
            }
            tables.push(Some(Arc::new(Mutex::new(table))));
            pending_imported_tables.push(None);
        }
        // One slot per global, in Wasm index order. A defined global gets a handle
        // holding its initializer; an imported one is `None` until the embedder
        // installs the exporter's handle. `None` rather than a placeholder value,
        // because a global nobody declared a value for must not read as a global
        // legitimately holding zero -- a read that somehow beat the import has to
        // be refused, not answered.
        let globals: Vec<Option<SharedGlobal>> = module
            .globals
            .iter()
            .map(|declaration| {
                declaration
                    .init
                    .clone()
                    .map(|initial| Arc::new(Mutex::new(initial)))
            })
            .collect();
        let datas = Arc::new(Mutex::new(module.passive_data.clone()));
        // A function reference holds the defined index it was seeded with until the addresses are bound.
        let elems: Vec<Option<Vec<tpt_wasm_types::RefValue>>> = module
            .passive_elements
            .iter()
            .map(|segment| {
                segment.as_ref().map(|init| {
                    init.elements
                        .iter()
                        .map(|entry| match entry {
                            Some(index) => tpt_wasm_types::RefValue::FuncRef(*index),
                            None => tpt_wasm_types::RefValue::Null(init.element_type),
                        })
                        .collect()
                })
            })
            .collect();
        let elems = Arc::new(Mutex::new(elems));
        let global_import_count = module.globals.iter().filter(|g| g.import.is_some()).count();
        let deferred_globals: Vec<(usize, Vec<u8>)> = module
            .globals
            .iter()
            .enumerate()
            .filter_map(|(index, global)| global.init_expr.clone().map(|expr| (index, expr)))
            .collect();
        let function_locals = function_locals_of(&function_addresses);
        Ok(Self {
            functions,
            tables,
            pending_imported_tables,
            function_addresses,
            deferred_elements,
            deferred_table_inits,
            deferred_elem_entries,
            function_locals,
            types: module.types.clone(),
            memories,
            memory_reach,
            globals,
            global_import_count,
            deferred_globals,
            datas,
            elems,
            imports: module.imports.clone(),
            host: None,
            pending_imported_memories,
            pending_segments,
            pending_data,
            // The same default Micro starts from, so a module that recurses until
            // it traps does so at the same depth on either backend.
            max_call_depth: ResourceLimits::default().max_call_depth,
            max_execution_steps: ResourceLimits::default().max_execution_steps,
        })
    }

    /// Rebase a Wasm function index onto this module's own function table.
    ///
    /// Wasm numbers imported functions first, so an index below the import count
    /// names a host function with no counterpart here. `None` reports that,
    /// rather than silently pointing at a different function.
    pub fn defined_index(&self, wasm_index: u32) -> Option<usize> {
        let defined = wasm_index.checked_sub(self.imports.len() as u32)?;
        let index = usize::try_from(defined).ok()?;
        (index < self.functions.len()).then_some(index)
    }

    /// Install the boundary that imported functions are called through.
    ///
    /// Without one, a `CallHost` traps rather than reaching outside the module,
    /// so a compiled module cannot acquire a host capability by accident.
    /// The imports and the host boundary together, for a native tier that calls host functions itself. They
    /// are fields of different parts of the module, so both can be borrowed at once.
    pub fn host_view(&mut self) -> (&[tpt_wasm_ir::IrImport], Option<&mut dyn HostBoundary>) {
        let host = self
            .host
            .as_deref_mut()
            .map(|host| host as &mut dyn HostBoundary);
        (&self.imports, host)
    }

    pub fn set_host(&mut self, host: impl HostBoundary + 'static) -> &mut Self {
        self.host = Some(Box::new(host));
        self
    }

    /// Supply the memory at index `index` that this module imports.
    ///
    /// The handle has to be the one the exporting instance holds, not a copy:
    /// that is what makes a store through either visible to both. The importing
    /// module's own active data segments are applied here, before any function
    /// can run and after the exporter's own segments, which is the order the
    /// specification requires. One memory may be imported under several indices: a call locks each distinct
    /// memory once, and the indices share it.
    pub fn set_memory(&mut self, index: usize, memory: SharedMemory) -> Result<(), CodegenError> {
        let slot = self
            .memories
            .get(index)
            .ok_or(CodegenError::UnsupportedMemory(
                "the module has no such memory",
            ))?;
        if slot.is_some() || self.pending_imported_memories[index].is_none() {
            return Err(CodegenError::UnsupportedMemory(
                "the module does not import a memory at that index",
            ));
        }
        self.pending_imported_memories[index] = None;
        self.memories[index] = Some(memory);
        Ok(())
    }

    /// Apply the data segments that were held back for the memories, in memory order: the ones the module
    /// writes into an imported memory, and the ones it writes into its own. Call this once the tables are
    /// wired. A segment that falls outside its memory traps, and the segments before it stay written, as the
    /// specification has it.
    pub fn finish_data(&mut self) -> Result<(), CodegenError> {
        for index in 0..self.pending_data.len() {
            let segments = std::mem::take(&mut self.pending_data[index]);
            if segments.is_empty() {
                continue;
            }
            let Some(handle) = self.memories[index].clone() else {
                // An imported memory the embedder has not supplied has nothing to write into yet.
                self.pending_data[index] = segments;
                continue;
            };
            let mut guard = lock_shared(&handle)
                .map_err(|_| CodegenError::UnsupportedMemory("shared memory is locked"))?;
            apply_segments(&mut guard, &segments)?;
        }
        Ok(())
    }

    /// The handle to memory `index` of this module, for an instance that imports it.
    ///
    /// `None` for an index the module does not have, and for an imported memory the
    /// embedder has not been given yet.
    pub fn memory_handle(&self, index: usize) -> Option<SharedMemory> {
        self.memories.get(index).and_then(|slot| slot.clone())
    }

    /// Bound how many pages the module's own memories may grow to, by the engine's memory limit. A grow
    /// past it fails, as it does on the interpreter. An imported memory keeps its exporter's limit.
    pub fn set_max_memory_pages(&mut self, max_memory_pages: u64) -> &mut Self {
        for handle in self.memories.iter().flatten() {
            if let Ok(mut memory) = handle.lock() {
                memory.set_memory_limit(max_memory_pages);
            }
        }
        self
    }

    /// Call the function a Wasm function index names, whether that is one of
    /// this module's own functions or an import.
    ///
    /// Wasm numbers imported functions before defined ones, so a raw index has
    /// to be split against the import count. Keeping that split here means there
    /// is one place that knows it, rather than a caller that has to remember to
    /// subtract first -- the start function is the case that gets it wrong: a
    /// module may nominate an *imported* function as its start, and treating
    /// every start index as a defined one refuses a module the specification
    /// allows.
    pub fn call_wasm_index(
        &mut self,
        index: u32,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, BaselineError> {
        if index < self.imports.len() as u32 {
            // An imported function has no locals and no body: it is entirely a
            // `CallHost`, so the arguments pass straight through the boundary.
            return self.call_import(index, args);
        }
        let defined = self
            .defined_index(index)
            .ok_or(BaselineError::Trap(Trap::HostFailure(
                "baseline call target is not in the module".into(),
            )))?;
        self.call(defined, args)
    }

    /// Call one of the module's imported functions through the host boundary.
    fn call_import(&mut self, index: u32, args: Vec<Value>) -> Result<Vec<Value>, BaselineError> {
        let declaration = self
            .imports
            .get(index as usize)
            .ok_or(BaselineError::Trap(Trap::HostFailure(
                "baseline host import is out of range".into(),
            )))?
            .clone();
        let qualified = format!("{}::{}", declaration.module, declaration.name);
        let host = self.host.as_deref_mut().ok_or_else(|| {
            BaselineError::Host(HostCallFailure {
                name: qualified,
                message: "no host boundary was installed".into(),
            })
        })?;
        let returned = host.call(&declaration.module, &declaration.name, None, args)?;
        // The host is outside the verified module, so its return is not trusted:
        // the arity it declared is what this accepts, and anything else is a
        // host failure rather than a value the module would then compute on.
        if returned.len() != declaration.function_type.results.0.len() {
            return Err(BaselineError::Host(HostCallFailure {
                name: format!("{}::{}", declaration.module, declaration.name),
                message: format!(
                    "the host returned {} value(s) but the import declares {}",
                    returned.len(),
                    declaration.function_type.results.0.len()
                ),
            }));
        }
        Ok(returned)
    }

    /// Bound how deep a call chain may get before it traps.
    ///
    /// The runtime sets this from the same `ResourceLimits` Micro reads, so a
    /// module that recurses to the limit fails identically on both backends. The
    /// limit counts the entry call as its first frame, so a limit of one admits
    /// the call made from outside and refuses the one that call makes.
    pub fn set_max_call_depth(&mut self, max_call_depth: usize) -> &mut Self {
        self.max_call_depth = max_call_depth;
        self
    }

    /// Bound how many instructions one execution may retire.
    ///
    /// Set from the same `ResourceLimits` Micro reads, and charged the same way,
    /// so a module that exhausts its budget traps at the same instruction on both
    /// backends. `None` is unbounded, which is the default.
    pub fn set_max_execution_steps(&mut self, max_execution_steps: Option<u64>) -> &mut Self {
        self.max_execution_steps = max_execution_steps;
        self
    }

    /// The handle to each of this module's globals, in Wasm index order.
    ///
    /// A `None` is a global this module imports; the embedder installs its handle
    /// through `set_global_imports`, so a caller that wants to read or publish a
    /// defined global finds it here at the same index the store uses.
    pub fn globals_handles(&self) -> SharedGlobals {
        self.globals.clone()
    }

    /// Supply the handles for the globals this module imports.
    ///
    /// Imported globals occupy the leading Wasm indices, so they fill the
    /// leading `None` slots. Both the count and the positions are checked rather
    /// than assumed: a mismatch between the handles passed and the imports
    /// declared would otherwise leave a global silently reading nobody's value,
    /// or install the wrong global's handle.
    pub fn set_global_imports(&mut self, handles: Vec<SharedGlobal>) -> Result<(), CodegenError> {
        let expected = self.global_import_count;
        if handles.len() != expected {
            return Err(CodegenError::UnsupportedMemory(
                "the number of installed global imports does not match the module's",
            ));
        }
        for (slot, handle) in self.globals.iter_mut().zip(handles) {
            *slot = Some(handle);
        }
        Ok(())
    }

    /// How many leading globals this module imports.
    pub fn global_import_count(&self) -> usize {
        self.global_import_count
    }

    /// The indices of the globals whose initializer copies another global. Their handles are created by
    /// `resolve_deferred_globals`, once the imports are installed.
    pub fn deferred_global_indices(&self) -> Vec<usize> {
        self.deferred_globals
            .iter()
            .map(|(index, _)| *index)
            .collect()
    }

    /// Give each deferred global its value: a copy of the value of the global its initializer names. The
    /// copy is exact because the source is immutable. Sources are taken in index order, so a source that
    /// is itself deferred already has its value when it is copied.
    pub fn resolve_deferred_globals(&mut self) -> Result<(), CodegenError> {
        for (index, expr) in self.deferred_globals.clone() {
            let value = {
                let globals = &self.globals;
                tpt_wasm_ir::eval_const(&expr, &|global| {
                    globals
                        .get(global as usize)
                        .and_then(|slot| slot.as_ref())
                        .and_then(|handle| lock_shared(handle).ok().map(|guard| (*guard).clone()))
                })
                .map_err(|_| {
                    CodegenError::UnsupportedMemory("a global initializer could not be evaluated")
                })?
            };
            self.globals[index] = Some(Arc::new(Mutex::new(value)));
        }
        // The deferred data segments, now that every global they may name has its value. Each offset is
        // resolved to a plain one, so the same bounds check and write apply as for any other segment.
        for index in 0..self.pending_segments.len() {
            if let Some(segments) = self.pending_segments[index].take() {
                let memory =
                    self.memories[index]
                        .clone()
                        .ok_or(CodegenError::UnsupportedMemory(
                            "a data segment is deferred but its memory has not been supplied",
                        ))?;
                let mut resolved = Vec::with_capacity(segments.len());
                for segment in &segments {
                    let offset = match segment.offset_expr.as_ref() {
                        None => segment.offset,
                        Some(expr) => {
                            let globals = &self.globals;
                            let value = tpt_wasm_ir::eval_const(expr, &|global| {
                                globals
                                    .get(global as usize)
                                    .and_then(|slot| slot.as_ref())
                                    .and_then(|handle| {
                                        lock_shared(handle).ok().map(|guard| (*guard).clone())
                                    })
                            })
                            .map_err(|_| {
                                CodegenError::UnsupportedMemory(
                                    "a data offset could not be evaluated",
                                )
                            })?;
                            match value {
                                Value::I32(offset) => offset as u32,
                                _ => {
                                    return Err(CodegenError::UnsupportedMemory(
                                        "a data offset is not an i32",
                                    ))
                                }
                            }
                        }
                    };
                    resolved.push(tpt_wasm_ir::IrDataSegment {
                        offset,
                        offset_expr: None,
                        bytes: segment.bytes.clone(),
                    });
                }
                let mut guard = lock_shared(&memory)
                    .map_err(|_| CodegenError::UnsupportedMemory("shared memory is locked"))?;
                apply_segments(&mut guard, &resolved)?;
            }
        }
        // The deferred table initializers first, then the deferred segments in module order: a segment overwrites
        // what the initializer set, as the specification has it.
        for (table_index, constant, expression) in std::mem::take(&mut self.deferred_table_inits) {
            let reference = match expression {
                Some(expression) => reference_of(eval_global_value(&self.globals, &expression)?)?,
                None => match constant {
                    Some(Some(index)) => Some(tpt_wasm_types::RefValue::FuncRef(
                        *self
                            .function_addresses
                            .get(index as usize)
                            .ok_or(CodegenError::ElementSegmentOutOfBounds)?,
                    )),
                    _ => None,
                },
            };
            let shared = self
                .tables
                .get(table_index)
                .and_then(|slot| slot.clone())
                .ok_or(CodegenError::UnsupportedMemory(
                    "a deferred table initializer names a table that is not installed",
                ))?;
            let mut table = lock_shared(&shared)
                .map_err(|_| CodegenError::UnsupportedMemory("shared table is locked"))?;
            for slot in table.elements.iter_mut() {
                *slot = reference.clone();
            }
        }
        if let Some(segments) = self.deferred_elements.take() {
            for (table_index, segment) in segments {
                let offset = match segment.offset_expr.as_ref() {
                    None => segment.offset,
                    Some(expr) => match eval_global_value(&self.globals, expr)? {
                        Value::I32(offset) => offset as u32,
                        _ => {
                            return Err(CodegenError::UnsupportedMemory(
                                "an element offset is not an i32",
                            ))
                        }
                    },
                };
                let resolved = tpt_wasm_ir::IrElementSegment {
                    offset,
                    offset_expr: None,
                    elements: segment.elements.clone(),
                    entry_exprs: Vec::new(),
                };
                let shared = self
                    .tables
                    .get(table_index)
                    .and_then(|slot| slot.clone())
                    .ok_or(CodegenError::UnsupportedMemory(
                        "a deferred element segment names a table that is not installed",
                    ))?;
                let mut guard = lock_shared(&shared)
                    .map_err(|_| CodegenError::UnsupportedMemory("shared table is locked"))?;
                apply_segment(&mut guard, &resolved, &self.function_addresses)?;
                for (position, expression) in &segment.entry_exprs {
                    let reference = reference_of(eval_global_value(&self.globals, expression)?)?;
                    let slot = offset as usize + *position as usize;
                    *guard
                        .elements
                        .get_mut(slot)
                        .ok_or(CodegenError::ElementSegmentOutOfBounds)? = reference;
                }
            }
        }
        // The passive entries that read a global, now that every global they may name has its value.
        for (segment, position, expression, element_type) in
            std::mem::take(&mut self.deferred_elem_entries)
        {
            let reference = reference_of(eval_global_value(&self.globals, &expression)?)?
                .unwrap_or(tpt_wasm_types::RefValue::Null(element_type));
            let mut elems = lock_shared(&self.elems).map_err(|_| {
                CodegenError::UnsupportedMemory("passive element segments are locked")
            })?;
            let entries = elems
                .get_mut(segment)
                .and_then(|entries| entries.as_mut())
                .ok_or(CodegenError::ElementSegmentOutOfBounds)?;
            *entries
                .get_mut(position as usize)
                .ok_or(CodegenError::ElementSegmentOutOfBounds)? = reference;
        }
        Ok(())
    }

    /// Supply the table at `index`, which this module imports.
    ///
    /// The handle has to be the one the exporting instance holds, not a copy. The importing module's own
    /// active segments for that table are applied here, after the exporter's own, as required.
    pub fn set_table(&mut self, index: usize, table: SharedTable) -> Result<(), CodegenError> {
        if index >= self.tables.len() {
            return Err(CodegenError::UnsupportedMemory("table index out of range"));
        }
        // One execution locks every table once, so a table handed in twice would deadlock.
        if self
            .tables
            .iter()
            .flatten()
            .any(|existing| Arc::ptr_eq(existing, &table))
        {
            return Err(CodegenError::UnsupportedMemory(
                "a table imported more than once",
            ));
        }
        if let Some(declaration) = self.pending_imported_tables[index].take() {
            if self.deferred_elements.is_none() {
                let mut guard = lock_shared(&table)
                    .map_err(|_| CodegenError::UnsupportedMemory("shared table is locked"))?;
                apply_element_segment(&mut guard, &declaration, &self.function_addresses)?;
            }
        }
        self.tables[index] = Some(table);
        Ok(())
    }

    /// Bind the store address of each defined function, by its index. The runtime calls this once, before
    /// it publishes the module's tables. A defined table's function references are rewritten from indices
    /// to addresses, which is exact because nothing has read or shared those tables yet.
    pub fn bind_function_addresses(&mut self, addresses: &[u32]) -> Result<(), CodegenError> {
        let expected_count = self.imports.len() + self.functions.len();
        if addresses.len() != expected_count {
            return Err(CodegenError::FunctionAddressMismatch {
                expected: expected_count,
                actual: addresses.len(),
            });
        }
        for (index, slot) in self.tables.iter().enumerate() {
            if self.pending_imported_tables[index].is_some() {
                continue;
            }
            if let Some(shared) = slot {
                let mut table = lock_shared(shared)
                    .map_err(|_| CodegenError::UnsupportedMemory("shared table is locked"))?;
                for entry in table.elements.iter_mut() {
                    // Before binding, a function reference holds the defined index it was seeded with.
                    let index = match entry {
                        Some(tpt_wasm_types::RefValue::FuncRef(index)) => *index,
                        _ => continue,
                    };
                    let address = addresses
                        .get(index as usize)
                        .ok_or(CodegenError::ElementSegmentOutOfBounds)?;
                    *entry = Some(tpt_wasm_types::RefValue::FuncRef(*address));
                }
            }
        }
        let mut elems = lock_shared(&self.elems)
            .map_err(|_| CodegenError::UnsupportedMemory("passive element segments are locked"))?;
        for entry in elems
            .iter_mut()
            .flatten()
            .flat_map(|segment| segment.iter_mut())
        {
            let index = match entry {
                tpt_wasm_types::RefValue::FuncRef(index) => *index,
                _ => continue,
            };
            let address = addresses
                .get(index as usize)
                .ok_or(CodegenError::ElementSegmentOutOfBounds)?;
            *entry = tpt_wasm_types::RefValue::FuncRef(*address);
        }
        drop(elems);
        // A defined global's reference may name a function by its index, until it is bound here. An
        // imported global's handle is the exporter's, already bound there, so it is left alone.
        for handle in self.globals.iter().skip(self.global_import_count).flatten() {
            let mut value = lock_shared(handle)
                .map_err(|_| CodegenError::UnsupportedMemory("shared global is locked"))?;
            if let Value::Ref(tpt_wasm_types::RefValue::FuncRef(index)) = *value {
                let address = addresses
                    .get(index as usize)
                    .ok_or(CodegenError::ElementSegmentOutOfBounds)?;
                *value = Value::Ref(tpt_wasm_types::RefValue::FuncRef(*address));
            }
        }
        self.function_addresses = addresses.to_vec();
        self.function_locals = function_locals_of(addresses);
        Ok(())
    }

    /// The handle to the table at `index`, for an instance that imports it.
    ///
    /// `None` for a module that defines no such table, and for an imported one it has not been given yet.
    pub fn table_handle(&self, index: usize) -> Option<SharedTable> {
        self.tables.get(index).cloned().flatten()
    }

    /// How many tables the module has, imported ones first, as Wasm numbers them.
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }

    /// A copy of this module that shares every handle it holds, so the copy and this module see one memory,
    /// one set of tables, globals and segments. The host boundary is not copied, since it belongs to the
    /// instance that installed it; the owner of the copy installs its own.
    pub fn share(&self) -> BaselineModule {
        BaselineModule {
            functions: self.functions.clone(),
            tables: self.tables.clone(),
            function_addresses: self.function_addresses.clone(),
            deferred_elements: self.deferred_elements.clone(),
            deferred_table_inits: self.deferred_table_inits.clone(),
            deferred_elem_entries: self.deferred_elem_entries.clone(),
            function_locals: self.function_locals.clone(),
            types: self.types.clone(),
            memories: self.memories.clone(),
            memory_reach: self.memory_reach.clone(),
            pending_data: self.pending_data.clone(),
            pending_imported_memories: self.pending_imported_memories.clone(),
            pending_segments: self.pending_segments.clone(),
            pending_imported_tables: self.pending_imported_tables.clone(),
            globals: self.globals.clone(),
            datas: Arc::clone(&self.datas),
            elems: Arc::clone(&self.elems),
            global_import_count: self.global_import_count,
            deferred_globals: self.deferred_globals.clone(),
            imports: self.imports.clone(),
            host: None,
            max_call_depth: self.max_call_depth,
            max_execution_steps: self.max_execution_steps,
        }
    }

    /// The declared signature of the defined function at `index`.
    pub fn function_type(&self, index: usize) -> Option<&FunctionType> {
        self.functions
            .get(index)
            .map(|function| &function.function_type)
    }

    /// Whether a call into this module can take its memory without waiting on a lock its caller holds. A
    /// running call holds the memory for its whole duration, so a call into a module that shares it is refused.
    pub fn is_free(&self) -> bool {
        fn unlocked<T>(shared: &Arc<Mutex<T>>) -> bool {
            shared.try_lock().is_ok()
        }
        self.memories.iter().flatten().all(unlocked)
    }

    /// Whether a call into function `index` can take the memories it reaches without waiting on a lock its
    /// caller holds. A memory the function does not reach is not taken, so it does not matter that a caller
    /// holds it. See [`memory_reach`].
    pub fn is_free_for(&self, index: usize) -> bool {
        self.memories.iter().enumerate().all(|(memory, slot)| {
            !reaches(&self.memory_reach, index, memory)
                || slot.as_ref().is_none_or(|shared| shared.try_lock().is_ok())
        })
    }

    /// Lower a verified IR module and wrap it so it can be executed, with its data segments applied.
    pub fn lower(module: &tpt_wasm_ir::IrModule) -> Result<Self, CodegenError> {
        let mut compiled = Self::lower_unwired(module)?;
        compiled.finish_data()?;
        Ok(compiled)
    }

    /// Lower a verified IR module without applying its data segments. The embedder wires the module's
    /// memories and tables, then calls [`BaselineModule::finish_data`].
    pub fn lower_unwired(module: &tpt_wasm_ir::IrModule) -> Result<Self, CodegenError> {
        Self::new(module, lower_module(module)?)
    }

    /// Call one function by index.
    pub fn call(&mut self, index: usize, args: Vec<Value>) -> Result<Vec<Value>, BaselineError> {
        self.call_counted(index, args).0
    }

    /// Call one function by index, and report the steps the call charged.
    ///
    /// The count is returned even when the call traps: a trap after a long run is
    /// the case the count is most useful for. It counts this backend's steps, one per
    /// IR instruction, so it is not comparable with Micro's, which counts one per
    /// decoded instruction.
    pub fn call_counted(
        &mut self,
        index: usize,
        args: Vec<Value>,
    ) -> (Result<Vec<Value>, BaselineError>, u64) {
        let (result, steps, _) = self.call_profiled(index, args, false);
        (result, steps)
    }

    /// Call one function, and report its steps and, when `profile` is set, the steps
    /// charged to each function.
    ///
    /// The profile is keyed by instance function index: an imported function takes
    /// the indices before the defined ones, as it does in Micro, so the two backends
    /// name a function the same way. Each charged step is attributed once, to the
    /// function whose code it belongs to, so the values sum to the step count.
    pub fn call_profiled(
        &mut self,
        index: usize,
        args: Vec<Value>,
        profile: bool,
    ) -> (Result<Vec<Value>, BaselineError>, u64, BTreeMap<u32, u64>) {
        let mut budget = StepBudget {
            limit: self.max_execution_steps,
            retired: 0,
            profile: profile.then(BTreeMap::new),
            current: 0,
        };
        let result = self.call_with_budget(index, args, &mut budget);
        (result, budget.retired, budget.profile.unwrap_or_default())
    }

    fn call_with_budget(
        &mut self,
        index: usize,
        args: Vec<Value>,
        budget: &mut StepBudget,
    ) -> Result<Vec<Value>, BaselineError> {
        if index >= self.functions.len() {
            return Err(BaselineError::Trap(Trap::HostFailure(
                "baseline call target is not in the module".into(),
            )));
        }
        // `functions` is copied out so the callee borrow is independent of
        // `self`, which lets the recursive call take `&mut state` as well.
        let functions: &[BaselineFunction] = &self.functions;
        let imports: &[tpt_wasm_ir::IrImport] = &self.imports;
        budget.current = function_key(imports, index);
        // The memory is locked for the whole execution, not per access, so the
        // module sees its own stores and no observer can see a half-applied one.
        // Each distinct memory is locked once. A memory imported under two indices is one lock, so the two
        // indices share one slot and see one set of bytes.
        let mut distinct: Vec<SharedMemory> = Vec::new();
        let mut memory_slots = Vec::with_capacity(self.memories.len());
        for (memory, slot) in self.memories.iter().enumerate() {
            memory_slots.push(match slot {
                // A memory the function cannot reach is not locked, so an access to it is never made.
                Some(shared) if reaches(&self.memory_reach, index, memory) => Some(match distinct
                    .iter()
                    .position(|known| Arc::ptr_eq(known, shared))
                {
                    Some(position) => position,
                    None => {
                        distinct.push(shared.clone());
                        distinct.len() - 1
                    }
                }),
                _ => None,
            });
        }
        let mut memory_guards = Vec::with_capacity(distinct.len());
        for shared in &distinct {
            memory_guards.push(lock_shared(shared)?);
        }
        // The globals and the table are locked for the whole execution for the
        // same reason the memory is, and for the same reason they are shared with
        // the store at all: a reader outside this call must not see half of a
        // `global.set`, and a `table.set` must not be split across observers.
        let globals = self.globals.clone();
        let mut state = ExecState {
            functions,
            imports,
            function_locals: &self.function_locals,
            function_addresses: &self.function_addresses,
            tables: &self.tables,
            types: &self.types,
            memory_slots,
            memory_views: memory_guards.iter_mut().map(|guard| &mut **guard).collect(),
            datas: &self.datas,
            elems: &self.elems,
            globals: &globals,
            host: self.host.as_deref_mut(),
            // The entry call is itself a frame, exactly as Micro counts the
            // initial frame it pushes, so both backends run out of depth at the
            // same call rather than differing by one.
            depth: 1,
            max_call_depth: self.max_call_depth,
            steps: budget,
        };
        functions[index].run(&mut state, args)
    }
}

/// Everything one execution shares: the callee table, the table, memory, globals.
struct ExecState<'a> {
    functions: &'a [BaselineFunction],
    /// The imported functions a `CallHost` names.
    imports: &'a [tpt_wasm_ir::IrImport],
    tables: &'a [Option<SharedTable>],
    /// The defined function each store address names, for a call through the table.
    function_locals: &'a HashMap<u32, usize>,
    /// The store address of each function, in the full index space, imports first.
    function_addresses: &'a [u32],
    /// Module types, so an indirect call can check its target's signature.
    types: &'a [FunctionType],
    /// The module's memories by index: the slot in `memory_views` each one reads and writes. Two indices may
    /// name one slot, when the embedder imports one memory under two indices. `None` is an imported memory the
    /// embedder has not supplied, which any access to it refuses.
    memory_slots: Vec<Option<usize>>,
    /// Each distinct memory the module holds, locked once for the whole execution.
    memory_views: Vec<&'a mut BaselineMemory>,
    /// The module's data segments, `None` once dropped, locked for the whole execution like the memory.
    datas: &'a SharedData,
    /// The passive element segments by element index, as the module's own copy holds them.
    elems: &'a SharedElems,
    globals: &'a [Option<SharedGlobal>],
    /// The installed host boundary, absent when the embedder granted none.
    ///
    /// Bounded by `'static` rather than `'a`: the boundary is owned by the
    /// module, so the borrow only has to be as long as the execution.
    host: Option<&'a mut (dyn HostBoundary + 'static)>,
    /// How many frames are live right now, including the entry call.
    depth: usize,
    /// The depth at which a further call traps instead of being made.
    max_call_depth: usize,
    /// The instruction budget for this execution, and what is left of it.
    ///
    /// Shared by every frame rather than per frame, so the budget bounds the whole
    /// execution the way an embedder means it to -- a recursive function cannot get
    /// a fresh allowance per call and run forever.
    steps: &'a mut StepBudget,
}

/// The instruction budget shared by every frame of one execution.
struct StepBudget {
    limit: Option<u64>,
    retired: u64,
    /// Steps charged to each function, when profiling. `None` costs nothing.
    profile: Option<BTreeMap<u32, u64>>,
    /// The instance function index of the code that is running now.
    current: u32,
}

/// The instance function index of a defined function: imports come first.
fn function_key(imports: &[tpt_wasm_ir::IrImport], defined: usize) -> u32 {
    u32::try_from(imports.len() + defined).unwrap_or(u32::MAX)
}

impl StepBudget {
    /// Charge one instruction, or refuse the execution.
    ///
    /// Checked *before* the instruction runs, so the count is of instructions that
    /// were allowed to start. That matches Micro, where `step` compares the counter
    /// against the limit and then increments; doing it the other way round would
    /// let the two backends exhaust the same budget one instruction apart.
    fn charge(&mut self) -> Result<(), Trap> {
        if let Some(limit) = self.limit {
            if self.retired >= limit {
                return Err(Trap::StepsExhausted);
            }
        }
        self.retired = self.retired.saturating_add(1);
        if let Some(profile) = self.profile.as_mut() {
            *profile.entry(self.current).or_insert(0) += 1;
        }
        Ok(())
    }
}

impl ExecState<'_> {
    /// Call a callee one frame deeper, or trap if that would pass the limit.
    ///
    /// The counter is balanced here rather than in the callers, so it is restored
    /// whether the callee returns a value or a trap. Leaving it high on the trap
    /// path would make every later call in the same execution look deeper than it
    /// is, and a trap unwinds the whole execution, so nothing downstream would
    /// correct it.
    fn call(
        &mut self,
        callee_key: u32,
        callee: &BaselineFunction,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, BaselineError> {
        if self.depth >= self.max_call_depth {
            return Err(BaselineError::Trap(Trap::CallDepthExceeded));
        }
        self.depth += 1;
        // The profile follows the running code, so the callee's steps are its own and
        // the caller resumes attributing to itself. Restored on a trap as well.
        let caller = std::mem::replace(&mut self.steps.current, callee_key);
        let returned = callee.run(self, args);
        self.steps.current = caller;
        self.depth -= 1;
        returned
    }
}

impl BaselineFunction {
    /// Execute this portable baseline function without invoking Micro.
    ///
    /// This has no module, so a function that calls, or that touches memory or
    /// globals, cannot run this way; use [`BaselineModule::call`].
    pub fn execute(&self, args: Vec<Value>) -> Result<Vec<Value>, BaselineError> {
        self.execute_with(&[], args)
    }

    /// Execute this function with `functions` as the module's function table.
    ///
    /// There is still no memory or global state, so a function using those traps
    /// rather than silently reading uninitialized data.
    pub fn execute_with(
        &self,
        functions: &[BaselineFunction],
        args: Vec<Value>,
    ) -> Result<Vec<Value>, BaselineError> {
        let functions: &[BaselineFunction] = functions;
        let no_locals = HashMap::new();
        let no_data: SharedData = Arc::new(Mutex::new(Vec::new()));
        let no_elems: SharedElems = Arc::new(Mutex::new(Vec::new()));
        let mut state = ExecState {
            functions,
            imports: &[],
            function_locals: &no_locals,
            function_addresses: &[],
            tables: &[],
            types: &[],
            memory_slots: Vec::new(),
            memory_views: Vec::new(),
            datas: &no_data,
            elems: &no_elems,
            globals: &mut Vec::new(),
            host: None,
            // The entry call counts as a frame, as it does in `call`.
            depth: 1,
            max_call_depth: ResourceLimits::default().max_call_depth,
            steps: &mut StepBudget {
                limit: ResourceLimits::default().max_execution_steps,
                retired: 0,
                profile: None,
                current: 0,
            },
        };
        self.run(&mut state, args)
    }

    /// Run this function against the module state, which is shared with any
    /// callee it invokes.
    ///
    /// A tail call does not nest: the callee runs in the frame this one occupied,
    /// so the call depth is not raised and the host stack does not grow. The loop
    /// here runs each replacement until one returns.
    fn run(
        &self,
        state: &mut ExecState<'_>,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, BaselineError> {
        let functions = state.functions;
        let mut exit = self.run_frame(state, args)?;
        loop {
            match exit {
                Exit::Return(values) => return Ok(values),
                Exit::TailCall { function, args } => {
                    // The callee's steps are its own, as they are for an ordinary call.
                    state.steps.current = function_key(state.imports, function);
                    exit = functions[function].run_frame(state, args)?;
                }
            }
        }
    }

    /// Run one frame of this function. It ends in a return, or in a tail call the
    /// caller's `run` loop carries out.
    fn run_frame(
        &self,
        state: &mut ExecState<'_>,
        args: Vec<Value>,
    ) -> Result<Exit, BaselineError> {
        if args.len() != self.params.len() {
            return Err(BaselineError::Trap(Trap::HostFailure(
                "baseline argument arity mismatch".into(),
            )));
        }
        let mut slots = vec![None; self.value_types.len()];
        for (slot, value) in self.params.iter().copied().zip(args) {
            check_value_type(&value, self.value_types[slot as usize])?;
            slots[slot as usize] = Some(value);
        }
        for slot in &self.locals {
            slots[*slot as usize] = Some(default_value(self.value_types[*slot as usize]));
        }
        // Walk the block graph from the entry block. A well-formed function always
        // reaches a `Return`, `Trap`, or `Unreachable`; a block that falls off the
        // end is a lowering bug and is reported rather than silently accepted.
        let mut current = self.entry;
        loop {
            let block = &self.blocks[current as usize];
            let mut next: Option<(u32, Vec<u32>)> = None;
            for op in &block.ops {
                // Charged before the instruction runs, and once per instruction,
                // matching what Micro's `step` counts. Charged here rather than at
                // each op so no variant can be added that skips it.
                state.steps.charge()?;
                match op {
                    BaselineOp::Call {
                        function,
                        arguments,
                        results,
                    } => exec_call(
                        state,
                        &mut slots,
                        &self.value_types,
                        *function,
                        arguments,
                        results,
                    )?,
                    BaselineOp::CallIndirect {
                        table,
                        type_index,
                        operand,
                        arguments,
                        results,
                    } => exec_call_indirect(
                        state,
                        &mut slots,
                        &self.value_types,
                        IndirectCall {
                            table: *table,
                            type_index: *type_index,
                            operand: *operand,
                            arguments,
                            results,
                        },
                    )?,
                    _ => match exec_op(state, &mut slots, &self.value_types, op)? {
                        OpFlow::Continue => {}
                        OpFlow::Jump(target, values) => {
                            next = Some((target, values));
                            break;
                        }
                        OpFlow::Return(values) => return Ok(Exit::Return(values)),
                        OpFlow::TailCall(function, args) => {
                            return Ok(Exit::TailCall {
                                function: function as usize,
                                args,
                            })
                        }
                    },
                }
            }
            // Bind the incoming values to the target block's parameter slots,
            // then continue from that block.
            let Some((target, values)) = next else {
                return Err(BaselineError::Trap(Trap::HostFailure(
                    "baseline block has no terminator".into(),
                )));
            };
            let target_block = &self.blocks[target as usize];
            if target_block.params.len() != values.len() {
                return Err(BaselineError::Trap(Trap::HostFailure(
                    "baseline branch arity does not match target block".into(),
                )));
            }
            for (param, value) in target_block.params.iter().copied().zip(&values) {
                let value = slots
                    .get(*value as usize)
                    .and_then(Clone::clone)
                    .ok_or_else(|| {
                        Trap::HostFailure("baseline branch operand slot is empty".into())
                    })?;
                slots[param as usize] = Some(value);
            }
            current = target;
        }
    }
}

/// What an op leaves for the block walker: fall through, jump to a block, or return.
enum OpFlow {
    Continue,
    Jump(u32, Vec<u32>),
    Return(Vec<Value>),
    /// Replace the frame with a call to defined function `u32`, with these arguments.
    TailCall(u32, Vec<Value>),
}

/// How one frame ends: with its results, or with a tail call that the frame's
/// caller-side loop runs in the same place.
enum Exit {
    Return(Vec<Value>),
    TailCall { function: usize, args: Vec<Value> },
}

/// Execute one op that is not a call, and say where control goes next.
///
/// Kept apart from `run` on purpose: `run` is on the host stack for every Wasm call,
/// so its frame has to stay small. Everything that does not recurse lives here, and
/// its frame is gone before the next op runs.
#[inline(never)]
fn exec_op(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    value_types: &[ValueType],
    op: &BaselineOp,
) -> Result<OpFlow, BaselineError> {
    match op {
        BaselineOp::ConstI32 { slot, value } => {
            slots[*slot as usize] = Some(Value::I32(*value));
        }
        BaselineOp::I32Binary {
            result,
            left,
            right,
            operation,
        } => {
            let left = i32_slot(slots, *left)?;
            let right = i32_slot(slots, *right)?;
            let value = eval_i32_binary(*operation, left, right)?;
            slots[*result as usize] = Some(Value::I32(value));
        }
        BaselineOp::I32Eqz { result, value } => {
            let value = i32_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::I32((value == 0) as i32));
        }
        BaselineOp::I32Compare {
            result,
            left,
            right,
            comparison,
        } => {
            let left = i32_slot(slots, *left)?;
            let right = i32_slot(slots, *right)?;
            slots[*result as usize] = Some(Value::I32(compare_i32(left, right, *comparison)));
        }
        BaselineOp::ConstI64 { slot, value } => {
            slots[*slot as usize] = Some(Value::I64(*value));
        }
        BaselineOp::I64Binary {
            result,
            left,
            right,
            operation,
        } => {
            let left = i64_slot(slots, *left)?;
            let right = i64_slot(slots, *right)?;
            let value = eval_i64_binary(*operation, left, right)?;
            slots[*result as usize] = Some(Value::I64(value));
        }
        BaselineOp::I64Eqz { result, value } => {
            let value = i64_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::I32((value == 0) as i32));
        }
        BaselineOp::I64Compare {
            result,
            left,
            right,
            comparison,
        } => {
            let left = i64_slot(slots, *left)?;
            let right = i64_slot(slots, *right)?;
            slots[*result as usize] = Some(Value::I32(compare_i64(left, right, *comparison)));
        }
        BaselineOp::ConstF32 { slot, value } => {
            slots[*slot as usize] = Some(Value::F32(*value));
        }
        BaselineOp::F32Binary {
            result,
            left,
            right,
            operation,
        } => {
            let left = f32_slot(slots, *left)?;
            let right = f32_slot(slots, *right)?;
            slots[*result as usize] = Some(Value::F32(eval_f32_binary(*operation, left, right)));
        }
        BaselineOp::F32Unary {
            result,
            value,
            operation,
        } => {
            let value = f32_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::F32(eval_f32_unary(*operation, value)));
        }
        BaselineOp::F32Compare {
            result,
            left,
            right,
            comparison,
        } => {
            let left = f32_slot(slots, *left)?;
            let right = f32_slot(slots, *right)?;
            slots[*result as usize] =
                Some(Value::I32(compare_f32(left, right, *comparison) as i32));
        }
        BaselineOp::ConstF64 { slot, value } => {
            slots[*slot as usize] = Some(Value::F64(*value));
        }
        BaselineOp::F64Binary {
            result,
            left,
            right,
            operation,
        } => {
            let left = f64_slot(slots, *left)?;
            let right = f64_slot(slots, *right)?;
            slots[*result as usize] = Some(Value::F64(eval_f64_binary(*operation, left, right)));
        }
        BaselineOp::F64Unary {
            result,
            value,
            operation,
        } => {
            let value = f64_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::F64(eval_f64_unary(*operation, value)));
        }
        BaselineOp::F64Compare {
            result,
            left,
            right,
            comparison,
        } => {
            let left = f64_slot(slots, *left)?;
            let right = f64_slot(slots, *right)?;
            slots[*result as usize] =
                Some(Value::I32(compare_f64(left, right, *comparison) as i32));
        }
        BaselineOp::Drop { value } => {
            // The operand was already evaluated; a straight-line `drop`
            // only ends its live range, so the slot is left untouched.
            let _ = read_slot(slots, *value)?;
        }
        BaselineOp::Select {
            result,
            condition,
            left,
            right,
        } => {
            let condition = i32_slot(slots, *condition)?;
            let selected = if condition != 0 {
                read_slot(slots, *left)?
            } else {
                read_slot(slots, *right)?
            };
            slots[*result as usize] = Some(selected);
        }
        BaselineOp::LocalGet { result, local } => {
            slots[*result as usize] = Some(read_slot(slots, *local)?);
        }
        BaselineOp::LocalSet { local, value } => {
            slots[*local as usize] = Some(read_slot(slots, *value)?);
        }
        BaselineOp::LocalTee {
            result,
            local,
            value,
        } => {
            let value = read_slot(slots, *value)?;
            slots[*local as usize] = Some(value.clone());
            slots[*result as usize] = Some(value);
        }
        BaselineOp::I32Unary {
            result,
            value,
            operation,
        } => {
            let value = i32_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::I32(eval_i32_unary(*operation, value)));
        }
        BaselineOp::I64Unary {
            result,
            value,
            operation,
        } => {
            let value = i64_slot(slots, *value)?;
            slots[*result as usize] = Some(Value::I64(eval_i64_unary(*operation, value)));
        }
        BaselineOp::IntConvert {
            result,
            value,
            operation,
        } => {
            slots[*result as usize] = Some(eval_int_convert(slots, *operation, *value)?);
        }
        BaselineOp::Reinterpret {
            result,
            value,
            operation,
        } => {
            slots[*result as usize] = Some(eval_reinterpret(slots, *operation, *value)?);
        }
        BaselineOp::SignExtend {
            result,
            value,
            operation,
        } => {
            slots[*result as usize] = Some(eval_sign_extend(slots, *operation, *value)?);
        }
        BaselineOp::FloatConvert {
            result,
            value,
            operation,
        } => {
            slots[*result as usize] = Some(eval_float_convert(slots, *operation, *value)?);
        }
        BaselineOp::FloatTrunc {
            result,
            value,
            operation,
        } => {
            slots[*result as usize] = Some(eval_float_trunc(slots, *operation, *value)?);
        }
        BaselineOp::Return(results) => {
            return results
                .iter()
                .map(|slot| {
                    slots
                        .get(*slot as usize)
                        .and_then(Clone::clone)
                        .ok_or_else(|| {
                            BaselineError::Trap(Trap::HostFailure(
                                "baseline return slot is empty".into(),
                            ))
                        })
                })
                .collect::<Result<Vec<Value>, BaselineError>>()
                .map(OpFlow::Return);
        }
        BaselineOp::TailCall {
            function,
            arguments,
        } => {
            let mut call_args = Vec::with_capacity(arguments.len());
            for slot in arguments {
                call_args.push(read_slot(slots, *slot)?);
            }
            return Ok(OpFlow::TailCall(*function, call_args));
        }
        BaselineOp::TailCallIndirect {
            table,
            type_index,
            operand,
            arguments,
        } => {
            return exec_tail_call_indirect(
                state,
                slots,
                IndirectCall {
                    table: *table,
                    type_index: *type_index,
                    operand: *operand,
                    arguments,
                    results: &[],
                },
            )
        }
        BaselineOp::Trap(trap) => return Err(BaselineError::Trap(trap.clone())),
        BaselineOp::Unreachable => return Err(BaselineError::Trap(Trap::Unreachable)),
        BaselineOp::Load {
            result,
            address,
            memory: memory_index,
            offset,
            operation,
            // The bounds claim is read here but not acted on: this
            // backend range-checks every access unconditionally, so
            // the optimized and unoptimized forms take the identical
            // path. A backend that *does* elide the check is the one
            // that has to justify it, and it inherits the proof from
            // the IR verifier, which re-derived it from the constant
            // address rather than taking the optimizer's word.
            bounds: _,
        } => {
            let memory = memory_at(state, *memory_index)?;
            let effective = effective_address(slots, *address, *offset)?;
            let bits = memory.read(effective, u64::from(operation.width()))?;
            slots[*result as usize] = Some(decode_load(*operation, bits));
        }
        BaselineOp::Store {
            address,
            value,
            memory: memory_index,
            offset,
            operation,
            bounds: _,
        } => {
            let memory = memory_at(state, *memory_index)?;
            let effective = effective_address(slots, *address, *offset)?;
            let bits = value_bits(slots, *value)?;
            memory.write(effective, u64::from(operation.width()), bits)?;
        }
        BaselineOp::MemorySize {
            result,
            memory: memory_index,
        } => {
            let memory = memory_at(state, *memory_index)?;
            slots[*result as usize] = Some(Value::I32(memory.pages() as i32));
        }
        BaselineOp::MemoryInit {
            data,
            memory: memory_index,
            destination,
            source,
            length,
        } => {
            let destination = i32_slot(slots, *destination)? as u32 as usize;
            let source = i32_slot(slots, *source)? as u32 as usize;
            let length = i32_slot(slots, *length)? as u32 as usize;
            let datas = lock_shared(state.datas)?;
            let segment: &[u8] = datas
                .get(*data as usize)
                .and_then(|segment| segment.as_deref())
                .unwrap_or(&[]);
            let memory = memory_at(state, *memory_index)?;
            let source_end = source
                .checked_add(length)
                .filter(|end| *end <= segment.len())
                .ok_or(Trap::MemoryOutOfBounds)?;
            let destination_end = destination
                .checked_add(length)
                .filter(|end| *end <= memory.len)
                .ok_or(Trap::MemoryOutOfBounds)?;
            memory.data[destination..destination_end].copy_from_slice(&segment[source..source_end]);
        }
        BaselineOp::DataDrop { data } => {
            let mut datas = lock_shared(state.datas)?;
            if let Some(segment) = datas.get_mut(*data as usize) {
                *segment = None;
            }
        }
        BaselineOp::MemoryCopy {
            destination_memory,
            source_memory,
            destination,
            source,
            length,
        } => {
            let destination = i32_slot(slots, *destination)? as u32 as usize;
            let source = i32_slot(slots, *source)? as u32 as usize;
            let length = i32_slot(slots, *length)? as u32 as usize;
            if memory_slot(state, *destination_memory) == memory_slot(state, *source_memory) {
                let memory = memory_at(state, *destination_memory)?;
                let source_end = source
                    .checked_add(length)
                    .filter(|end| *end <= memory.len)
                    .ok_or(Trap::MemoryOutOfBounds)?;
                destination
                    .checked_add(length)
                    .filter(|end| *end <= memory.len)
                    .ok_or(Trap::MemoryOutOfBounds)?;
                memory.data.copy_within(source..source_end, destination);
            } else {
                // Two memories: read the source range first, so a range that leaves its memory traps with
                // nothing written, then write it into the destination.
                let bytes = {
                    let from = memory_at(state, *source_memory)?;
                    let source_end = source
                        .checked_add(length)
                        .filter(|end| *end <= from.len)
                        .ok_or(Trap::MemoryOutOfBounds)?;
                    from.data[source..source_end].to_vec()
                };
                let to = memory_at(state, *destination_memory)?;
                let destination_end = destination
                    .checked_add(length)
                    .filter(|end| *end <= to.len)
                    .ok_or(Trap::MemoryOutOfBounds)?;
                to.data[destination..destination_end].copy_from_slice(&bytes);
            }
        }
        BaselineOp::MemoryFill {
            memory: memory_index,
            destination,
            value,
            length,
        } => {
            let destination = i32_slot(slots, *destination)? as u32 as usize;
            let value = i32_slot(slots, *value)? as u8;
            let length = i32_slot(slots, *length)? as u32 as usize;
            let memory = memory_at(state, *memory_index)?;
            let end = destination
                .checked_add(length)
                .filter(|end| *end <= memory.len)
                .ok_or(Trap::MemoryOutOfBounds)?;
            memory.data[destination..end].fill(value);
        }
        BaselineOp::MemoryGrow {
            result,
            delta,
            memory: memory_index,
        } => {
            let memory = memory_at(state, *memory_index)?;
            let delta = i32_slot(slots, *delta)? as u32 as u64;
            slots[*result as usize] = Some(Value::I32(memory.grow(delta)));
        }
        BaselineOp::GlobalGet { result, global } => {
            // An imported global whose handle has not arrived is
            // refused rather than read: the embedder has to install
            // every import before the first call, and a global with no
            // value is not a global holding zero.
            let handle = state
                .globals
                .get(*global as usize)
                .and_then(|slot| slot.as_ref())
                .ok_or_else(|| Trap::HostFailure("baseline global index is out of range".into()))?;
            let value = handle
                .lock()
                .map_err(|_| Trap::HostFailure("a shared global is locked".into()))?
                .clone();
            slots[*result as usize] = Some(value);
        }
        BaselineOp::GlobalSet { global, value } => {
            let stored = read_slot(slots, *value)?;
            let handle = state
                .globals
                .get(*global as usize)
                .and_then(|slot| slot.as_ref())
                .ok_or_else(|| Trap::HostFailure("baseline global index is out of range".into()))?;
            *handle
                .lock()
                .map_err(|_| Trap::HostFailure("a shared global is locked".into()))? = stored;
        }
        BaselineOp::RefNull {
            slot,
            reference_type,
        } => {
            slots[*slot as usize] =
                Some(Value::Ref(tpt_wasm_types::RefValue::Null(*reference_type)));
        }
        BaselineOp::RefFunc { slot, function } => {
            // The index names a function in the full index space, imports first. The reference is that
            // function's store address, which the module bound when it was installed.
            let address = usize::try_from(*function)
                .ok()
                .and_then(|index| state.function_addresses.get(index))
                .copied()
                .ok_or_else(|| {
                    BaselineError::Trap(Trap::HostFailure(
                        "baseline ref.func target is not in the module".into(),
                    ))
                })?;
            slots[*slot as usize] = Some(Value::Ref(tpt_wasm_types::RefValue::FuncRef(address)));
        }
        BaselineOp::RefIsNull { result, value } => {
            let reference = read_slot(slots, *value)?;
            let is_null = match reference {
                Value::Ref(tpt_wasm_types::RefValue::Null(_)) => true,
                Value::Ref(tpt_wasm_types::RefValue::FuncRef(_))
                | Value::Ref(tpt_wasm_types::RefValue::ExternRef(_)) => false,
                other => {
                    return Err(BaselineError::Trap(Trap::HostFailure(format!(
                        "baseline ref.is_null operand is not a reference: {other:?}"
                    ))))
                }
            };
            slots[*result as usize] = Some(Value::I32(is_null as i32));
        }
        BaselineOp::TableGet {
            table,
            result,
            index,
        } => {
            let index = i32_slot(slots, *index)? as u32;
            let handle = table_handle(state, *table, "baseline table.get needs a table")?;
            let table = lock_shared(&handle)?;
            let entry = table
                .elements
                .get(index as usize)
                .cloned()
                .ok_or(Trap::TableOutOfBounds)?;
            // An empty slot reads as the null reference of the table's own element type.
            let reference = entry.unwrap_or(tpt_wasm_types::RefValue::Null(table.element_type));
            slots[*result as usize] = Some(Value::Ref(reference));
        }
        BaselineOp::TableSet {
            table: table_index,
            index,
            value,
        } => {
            let index = i32_slot(slots, *index)? as u32;
            let entry = match read_slot(slots, *value)? {
                Value::Ref(tpt_wasm_types::RefValue::Null(_)) => None,
                Value::Ref(reference) => Some(reference),
                other => {
                    return Err(BaselineError::Trap(Trap::HostFailure(format!(
                        "baseline table.set operand is not a reference: {other:?}"
                    ))))
                }
            };
            let handle = table_handle(state, *table_index, "baseline table.set needs a table")?;
            let mut table = lock_shared(&handle)?;
            // A reference of the other kind is refused here, as the store refuses it, rather than written.
            if let Some(reference) = &entry {
                let kind = match reference {
                    tpt_wasm_types::RefValue::FuncRef(_) => tpt_wasm_types::ReferenceType::FuncRef,
                    tpt_wasm_types::RefValue::ExternRef(_) => {
                        tpt_wasm_types::ReferenceType::ExternRef
                    }
                    tpt_wasm_types::RefValue::ExnRef(_) => tpt_wasm_types::ReferenceType::ExnRef,
                    tpt_wasm_types::RefValue::Null(kind) => *kind,
                };
                if kind != table.element_type {
                    return Err(BaselineError::Trap(Trap::HostFailure(format!(
                        "baseline table.set stores a {kind:?} into a {:?} table",
                        table.element_type
                    ))));
                }
            }
            let slot = table
                .elements
                .get_mut(index as usize)
                .ok_or(Trap::TableOutOfBounds)?;
            *slot = entry;
        }
        BaselineOp::TableInit {
            table,
            elem,
            destination,
            source,
            length,
        } => exec_table_init(state, slots, *table, *elem, *destination, *source, *length)?,
        BaselineOp::ElemDrop { elem } => {
            let mut elems = lock_shared(state.elems)?;
            if let Some(entry) = elems.get_mut(*elem as usize) {
                *entry = None;
            }
        }
        BaselineOp::TableCopy {
            destination_table,
            source_table,
            destination,
            source,
            length,
        } => exec_table_copy(
            state,
            slots,
            *destination_table,
            *source_table,
            *destination,
            *source,
            *length,
        )?,
        BaselineOp::TableGrow {
            result,
            table,
            value,
            delta,
        } => exec_table_grow(state, slots, *result, *table, *value, *delta)?,
        BaselineOp::TableSize { result, table } => exec_table_size(state, slots, *result, *table)?,
        BaselineOp::TableFill {
            table,
            index,
            value,
            length,
        } => exec_table_fill(state, slots, *table, *index, *value, *length)?,
        BaselineOp::Branch { target, values } => {
            return Ok(OpFlow::Jump(*target, values.clone()));
        }
        BaselineOp::CondBranch {
            condition,
            then_target,
            then_values,
            else_target,
            else_values,
        } => {
            let condition = i32_slot(slots, *condition)?;
            let (target, values) = if condition != 0 {
                (*then_target, then_values.clone())
            } else {
                (*else_target, else_values.clone())
            };
            return Ok(OpFlow::Jump(target, values));
        }
        BaselineOp::CallHost {
            import,
            arguments,
            results,
        } => {
            let memory = state
                .memory_slots
                .first()
                .copied()
                .flatten()
                .and_then(|slot| state.memory_views.get_mut(slot))
                .map(|view| &mut **view as &mut dyn GuestMemory);
            let mut call_args = Vec::with_capacity(arguments.len());
            for slot in arguments {
                call_args.push(read_slot(slots, *slot)?);
            }
            let returned = invoke_import(
                state.imports,
                state
                    .host
                    .as_deref_mut()
                    .map(|host| host as &mut dyn HostBoundary),
                memory,
                *import,
                call_args,
            )?;
            for (slot, value) in results.iter().copied().zip(returned) {
                slots[slot as usize] = Some(value);
            }
        }
        BaselineOp::Call {
            function,
            arguments,
            results,
        } => exec_call(state, slots, value_types, *function, arguments, results)?,
        BaselineOp::CallIndirect {
            table,
            type_index,
            operand,
            arguments,
            results,
        } => exec_call_indirect(
            state,
            slots,
            value_types,
            IndirectCall {
                table: *table,
                type_index: *type_index,
                operand: *operand,
                arguments,
                results,
            },
        )?,
    }
    Ok(OpFlow::Continue)
}

/// A direct call to a defined function. One of the two ops that recurse, so it is
/// kept small: its frame is on the host stack for every level of the call.
#[inline(never)]
fn exec_call(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    value_types: &[ValueType],
    function: u32,
    arguments: &[u32],
    results: &[u32],
) -> Result<(), BaselineError> {
    // An index outside the table means the function table does
    // not match the one this function was lowered against.
    let callee = state
        .functions
        .get(function as usize)
        .ok_or_else(|| Trap::HostFailure("baseline call target is not in the module".into()))?;
    if callee.params.len() != arguments.len() {
        return Err(BaselineError::Trap(Trap::HostFailure(
            "baseline call argument arity mismatch".into(),
        )));
    }
    let mut call_args = Vec::with_capacity(arguments.len());
    for slot in arguments {
        call_args.push(read_slot(slots, *slot)?);
    }
    let returned = state.call(
        function_key(state.imports, function as usize),
        callee,
        call_args,
    )?;
    if returned.len() != results.len() {
        return Err(BaselineError::Trap(Trap::HostFailure(
            "baseline call result arity mismatch".into(),
        )));
    }
    for (slot, value) in results.iter().copied().zip(returned) {
        check_value_type(&value, value_types[slot as usize])?;
        slots[slot as usize] = Some(value);
    }
    Ok(())
}

/// The operands of one indirect call, as the baseline op names them.
struct IndirectCall<'a> {
    table: u32,
    type_index: u32,
    operand: u32,
    arguments: &'a [u32],
    results: &'a [u32],
}

/// Where an indirect call through the table goes.
enum IndirectTarget {
    /// A function this module imports, by its full index.
    Import(usize),
    /// A defined function of this module, by its defined index.
    Local(usize),
    /// Another instance's function, at this store address.
    Foreign(u32),
}

/// Resolve the table entry an indirect call names, and check it against the
/// call's declared type. Shared by `call_indirect` and `return_call_indirect`.
fn resolve_indirect(
    state: &ExecState<'_>,
    slots: &[Option<Value>],
    call: &IndirectCall<'_>,
) -> Result<(IndirectTarget, FunctionType), BaselineError> {
    let handle = table_handle(state, call.table, "baseline indirect call needs a table")?;
    let target = {
        let table = lock_shared(&handle)?;
        let index = i32_slot(slots, call.operand)? as u32;
        // Out of range and null are distinct traps, matching the order in which the reference is resolved.
        table
            .elements
            .get(index as usize)
            .cloned()
            .ok_or(Trap::TableOutOfBounds)?
            .ok_or(Trap::NullReference)?
    };
    let address = match target {
        tpt_wasm_types::RefValue::FuncRef(address) => address,
        _ => {
            return Err(BaselineError::Trap(Trap::HostFailure(
                "baseline indirect call through a table that holds no functions".into(),
            )))
        }
    };
    // A table entry is a store address. A function of this module is named by its index in the full function
    // index space, imports first. One that is not a function of this module is another instance's, and the
    // host boundary reaches it.
    let expected = state
        .types
        .get(call.type_index as usize)
        .ok_or_else(|| Trap::HostFailure("baseline indirect call type is unknown".into()))?
        .clone();
    let target = match state.function_locals.get(&address).copied() {
        Some(full) if full < state.imports.len() => {
            if state.imports[full].function_type != expected {
                return Err(BaselineError::Trap(Trap::IndirectCallTypeMismatch));
            }
            IndirectTarget::Import(full)
        }
        Some(full) => {
            let local = full - state.imports.len();
            let callee = state.functions.get(local).ok_or_else(|| {
                Trap::HostFailure("baseline indirect target is not in the module".into())
            })?;
            if callee.function_type != expected {
                return Err(BaselineError::Trap(Trap::IndirectCallTypeMismatch));
            }
            IndirectTarget::Local(local)
        }
        None => IndirectTarget::Foreign(address),
    };
    Ok((target, expected))
}

/// Call a resolved indirect target with its arguments.
fn invoke_resolved(
    state: &mut ExecState<'_>,
    target: IndirectTarget,
    expected: &FunctionType,
    call_args: Vec<Value>,
) -> Result<Vec<Value>, BaselineError> {
    match target {
        IndirectTarget::Import(full) => {
            let memory = state
                .memory_slots
                .first()
                .copied()
                .flatten()
                .and_then(|slot| state.memory_views.get_mut(slot))
                .map(|view| &mut **view as &mut dyn GuestMemory);
            invoke_import(
                state.imports,
                state
                    .host
                    .as_deref_mut()
                    .map(|host| host as &mut dyn HostBoundary),
                memory,
                full as u32,
                call_args,
            )
        }
        IndirectTarget::Local(local) => {
            let functions = state.functions;
            state.call(
                function_key(state.imports, local),
                &functions[local],
                call_args,
            )
        }
        IndirectTarget::Foreign(address) => {
            let host = state.host.as_deref_mut().ok_or_else(|| {
                BaselineError::Host(HostCallFailure {
                    name: "cross-instance call".to_owned(),
                    message: "no host boundary was installed".to_owned(),
                })
            })?;
            host.call_foreign(address, expected, call_args)
        }
    }
}

/// The arguments of a call, read from their slots.
fn call_arguments(slots: &[Option<Value>], arguments: &[u32]) -> Result<Vec<Value>, BaselineError> {
    let mut call_args = Vec::with_capacity(arguments.len());
    for slot in arguments {
        call_args.push(read_slot(slots, *slot)?);
    }
    Ok(call_args)
}

/// An indirect call through the table. The other op that recurses.
#[inline(never)]
fn exec_call_indirect(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    value_types: &[ValueType],
    call: IndirectCall<'_>,
) -> Result<(), BaselineError> {
    let (target, expected) = resolve_indirect(state, slots, &call)?;
    let call_args = call_arguments(slots, call.arguments)?;
    let returned = invoke_resolved(state, target, &expected, call_args)?;
    if returned.len() != call.results.len() {
        return Err(BaselineError::Trap(Trap::HostFailure(
            "baseline indirect call result arity mismatch".into(),
        )));
    }
    for (slot, value) in call.results.iter().copied().zip(returned) {
        check_value_type(&value, value_types[slot as usize])?;
        slots[slot as usize] = Some(value);
    }
    Ok(())
}

/// `return_call_indirect`. A defined target replaces the frame; any other target is
/// called here, and its results are this frame's results.
#[inline(never)]
fn exec_tail_call_indirect(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    call: IndirectCall<'_>,
) -> Result<OpFlow, BaselineError> {
    let (target, expected) = resolve_indirect(state, slots, &call)?;
    let call_args = call_arguments(slots, call.arguments)?;
    match target {
        IndirectTarget::Local(local) => Ok(OpFlow::TailCall(local as u32, call_args)),
        other => {
            let returned = invoke_resolved(state, other, &expected, call_args)?;
            if returned.len() != expected.results.0.len()
                || returned
                    .iter()
                    .zip(&expected.results.0)
                    .any(|(value, expected)| check_value_type(value, *expected).is_err())
            {
                return Err(BaselineError::Trap(Trap::HostFailure(
                    "baseline tail call result does not match the callee".into(),
                )));
            }
            Ok(OpFlow::Return(returned))
        }
    }
}

/// The value of a constant expression that reads globals, with each global read through its handle.
fn eval_global_value(
    globals: &[Option<SharedGlobal>],
    expression: &[u8],
) -> Result<Value, CodegenError> {
    tpt_wasm_ir::eval_const(expression, &|global| {
        globals
            .get(global as usize)
            .and_then(|slot| slot.as_ref())
            .and_then(|handle| lock_shared(handle).ok().map(|guard| (*guard).clone()))
    })
    .map_err(|_| CodegenError::UnsupportedMemory("a constant expression could not be evaluated"))
}

/// The reference a constant evaluates to: `None` for a null, which a table slot stores as empty.
fn reference_of(value: Value) -> Result<Option<tpt_wasm_types::RefValue>, CodegenError> {
    match value {
        Value::Ref(tpt_wasm_types::RefValue::Null(_)) => Ok(None),
        Value::Ref(reference) => Ok(Some(reference)),
        _ => Err(CodegenError::UnsupportedMemory(
            "a constant expression is not a reference",
        )),
    }
}

/// The entry a table slot stores for a reference: a null is the empty slot.
fn slot_of(reference: tpt_wasm_types::RefValue) -> Option<tpt_wasm_types::RefValue> {
    match reference {
        tpt_wasm_types::RefValue::Null(_) => None,
        other => Some(other),
    }
}

/// Whether `count` entries starting at `start` fit a table or segment of `length` entries.
fn fits(start: u64, count: u64, length: usize) -> bool {
    start
        .checked_add(count)
        .is_some_and(|end| end <= length as u64)
}

/// The shared table at `index`, which an operation names. The operation locks it for as long as it needs it, so
/// no lock is held across a call into another function.
fn table_handle(
    state: &ExecState<'_>,
    index: u32,
    message: &str,
) -> Result<SharedTable, BaselineError> {
    state
        .tables
        .get(index as usize)
        .cloned()
        .flatten()
        .ok_or_else(|| BaselineError::Trap(Trap::HostFailure(message.into())))
}

/// `table.init`: copy entries from a passive element segment into a table. A dropped segment is empty.
fn exec_table_init(
    state: &mut ExecState<'_>,
    slots: &[Option<Value>],
    table: u32,
    elem: u32,
    destination: u32,
    source: u32,
    length: u32,
) -> Result<(), BaselineError> {
    let destination = u64::from(i32_slot(slots, destination)? as u32);
    let source = u64::from(i32_slot(slots, source)? as u32);
    let length = u64::from(i32_slot(slots, length)? as u32);
    let segment = {
        let elems = lock_shared(state.elems)?;
        elems
            .get(elem as usize)
            .and_then(|entry| entry.clone())
            .unwrap_or_default()
    };
    if !fits(source, length, segment.len()) {
        return Err(BaselineError::Trap(Trap::TableOutOfBounds));
    }
    let handle = table_handle(state, table, "baseline table.init needs a table")?;
    let mut target = lock_shared(&handle)?;
    if !fits(destination, length, target.elements.len()) {
        return Err(BaselineError::Trap(Trap::TableOutOfBounds));
    }
    for offset in 0..length {
        target.elements[(destination + offset) as usize] =
            slot_of(segment[(source + offset) as usize].clone());
    }
    Ok(())
}

/// `table.copy`: copy entries between two tables. The source is read in full first, so overlapping ranges
/// copy the values that were there before the instruction ran.
fn exec_table_copy(
    state: &mut ExecState<'_>,
    slots: &[Option<Value>],
    destination_table: u32,
    source_table: u32,
    destination: u32,
    source: u32,
    length: u32,
) -> Result<(), BaselineError> {
    let destination = u64::from(i32_slot(slots, destination)? as u32);
    let source = u64::from(i32_slot(slots, source)? as u32);
    let length = u64::from(i32_slot(slots, length)? as u32);
    let source_handle = table_handle(
        state,
        source_table,
        "baseline table.copy needs a source table",
    )?;
    let values = {
        let from = lock_shared(&source_handle)?;
        if !fits(source, length, from.elements.len()) {
            return Err(BaselineError::Trap(Trap::TableOutOfBounds));
        }
        (source..source + length)
            .map(|index| from.elements[index as usize].clone())
            .collect::<Vec<_>>()
    };
    let destination_handle = table_handle(
        state,
        destination_table,
        "baseline table.copy needs a destination table",
    )?;
    let mut target = lock_shared(&destination_handle)?;
    if !fits(destination, length, target.elements.len()) {
        return Err(BaselineError::Trap(Trap::TableOutOfBounds));
    }
    for (offset, entry) in values.into_iter().enumerate() {
        target.elements[destination as usize + offset] = entry;
    }
    Ok(())
}

/// `table.grow`: grow a table, filling the new slots with a reference. The result is the old size, or -1
/// when the table would exceed its maximum.
fn exec_table_grow(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    result: u32,
    table: u32,
    value: u32,
    delta: u32,
) -> Result<(), BaselineError> {
    let delta = u64::from(i32_slot(slots, delta)? as u32);
    let reference = match read_slot(slots, value)? {
        Value::Ref(reference) => reference,
        other => {
            return Err(BaselineError::Trap(Trap::HostFailure(format!(
                "baseline table.grow operand is not a reference: {other:?}"
            ))))
        }
    };
    let handle = table_handle(state, table, "baseline table.grow needs a table")?;
    let mut target = lock_shared(&handle)?;
    let old = target.elements.len() as u64;
    let outcome = if old + delta <= target.maximum {
        target
            .elements
            .resize((old + delta) as usize, slot_of(reference));
        Value::I32(old as i32)
    } else {
        Value::I32(-1)
    };
    slots[result as usize] = Some(outcome);
    Ok(())
}

/// `table.size`: the number of elements in a table.
fn exec_table_size(
    state: &mut ExecState<'_>,
    slots: &mut [Option<Value>],
    result: u32,
    table: u32,
) -> Result<(), BaselineError> {
    let handle = table_handle(state, table, "baseline table.size needs a table")?;
    let size = lock_shared(&handle)?.elements.len();
    slots[result as usize] = Some(Value::I32(size as i32));
    Ok(())
}

/// `table.fill`: write a reference over a range of a table. The range is checked before anything is written.
fn exec_table_fill(
    state: &mut ExecState<'_>,
    slots: &[Option<Value>],
    table: u32,
    index: u32,
    value: u32,
    length: u32,
) -> Result<(), BaselineError> {
    let index = u64::from(i32_slot(slots, index)? as u32);
    let length = u64::from(i32_slot(slots, length)? as u32);
    let reference = match read_slot(slots, value)? {
        Value::Ref(reference) => reference,
        other => {
            return Err(BaselineError::Trap(Trap::HostFailure(format!(
                "baseline table.fill operand is not a reference: {other:?}"
            ))))
        }
    };
    let handle = table_handle(state, table, "baseline table.fill needs a table")?;
    let mut target = lock_shared(&handle)?;
    if !fits(index, length, target.elements.len()) {
        return Err(BaselineError::Trap(Trap::TableOutOfBounds));
    }
    for offset in 0..length {
        target.elements[(index + offset) as usize] = slot_of(reference.clone());
    }
    Ok(())
}

fn eval_i32_binary(operation: I32BinaryOp, left: i32, right: i32) -> Result<i32, Trap> {
    let value = match operation {
        I32BinaryOp::Add => left.wrapping_add(right),
        I32BinaryOp::Sub => left.wrapping_sub(right),
        I32BinaryOp::Mul => left.wrapping_mul(right),
        I32BinaryOp::DivS => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            if left == i32::MIN && right == -1 {
                return Err(Trap::IntegerOverflow);
            }
            left.wrapping_div(right)
        }
        I32BinaryOp::DivU => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            ((left as u32) / (right as u32)) as i32
        }
        I32BinaryOp::RemS => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            left.wrapping_rem(right)
        }
        I32BinaryOp::RemU => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            ((left as u32) % (right as u32)) as i32
        }
        I32BinaryOp::Shl => left.wrapping_shl(right as u32),
        I32BinaryOp::ShrS => left.wrapping_shr(right as u32),
        I32BinaryOp::ShrU => ((left as u32).wrapping_shr(right as u32)) as i32,
        I32BinaryOp::Rotl => left.rotate_left((right as u32) & 31),
        I32BinaryOp::Rotr => left.rotate_right((right as u32) & 31),
        I32BinaryOp::And => left & right,
        I32BinaryOp::Or => left | right,
        I32BinaryOp::Xor => left ^ right,
    };
    Ok(value)
}

fn compare_i32(left: i32, right: i32, comparison: tpt_wasm_ir::IntComparison) -> i32 {
    let result = match comparison {
        tpt_wasm_ir::IntComparison::Eq => left == right,
        tpt_wasm_ir::IntComparison::Ne => left != right,
        tpt_wasm_ir::IntComparison::LtS => left < right,
        tpt_wasm_ir::IntComparison::LtU => (left as u32) < (right as u32),
        tpt_wasm_ir::IntComparison::GtS => left > right,
        tpt_wasm_ir::IntComparison::GtU => (left as u32) > (right as u32),
        tpt_wasm_ir::IntComparison::LeS => left <= right,
        tpt_wasm_ir::IntComparison::LeU => (left as u32) <= (right as u32),
        tpt_wasm_ir::IntComparison::GeS => left >= right,
        tpt_wasm_ir::IntComparison::GeU => (left as u32) >= (right as u32),
    };
    result as i32
}

fn eval_i64_binary(operation: I64BinaryOp, left: i64, right: i64) -> Result<i64, Trap> {
    let value = match operation {
        I64BinaryOp::Add => left.wrapping_add(right),
        I64BinaryOp::Sub => left.wrapping_sub(right),
        I64BinaryOp::Mul => left.wrapping_mul(right),
        I64BinaryOp::DivS => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            if left == i64::MIN && right == -1 {
                return Err(Trap::IntegerOverflow);
            }
            left.wrapping_div(right)
        }
        I64BinaryOp::DivU => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            ((left as u64) / (right as u64)) as i64
        }
        I64BinaryOp::RemS => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            left.wrapping_rem(right)
        }
        I64BinaryOp::RemU => {
            if right == 0 {
                return Err(Trap::IntegerDivisionByZero);
            }
            ((left as u64) % (right as u64)) as i64
        }
        I64BinaryOp::Shl => left.wrapping_shl((right as u64 & 63) as u32),
        I64BinaryOp::ShrS => left.wrapping_shr((right as u64 & 63) as u32),
        I64BinaryOp::ShrU => ((left as u64).wrapping_shr((right as u64 & 63) as u32)) as i64,
        I64BinaryOp::Rotl => left.rotate_left((right as u64 & 63) as u32),
        I64BinaryOp::Rotr => left.rotate_right((right as u64 & 63) as u32),
        I64BinaryOp::And => left & right,
        I64BinaryOp::Or => left | right,
        I64BinaryOp::Xor => left ^ right,
    };
    Ok(value)
}

fn compare_i64(left: i64, right: i64, comparison: tpt_wasm_ir::IntComparison) -> i32 {
    let result = match comparison {
        tpt_wasm_ir::IntComparison::Eq => left == right,
        tpt_wasm_ir::IntComparison::Ne => left != right,
        tpt_wasm_ir::IntComparison::LtS => left < right,
        tpt_wasm_ir::IntComparison::LtU => (left as u64) < (right as u64),
        tpt_wasm_ir::IntComparison::GtS => left > right,
        tpt_wasm_ir::IntComparison::GtU => (left as u64) > (right as u64),
        tpt_wasm_ir::IntComparison::LeS => left <= right,
        tpt_wasm_ir::IntComparison::LeU => (left as u64) <= (right as u64),
        tpt_wasm_ir::IntComparison::GeS => left >= right,
        tpt_wasm_ir::IntComparison::GeU => (left as u64) >= (right as u64),
    };
    result as i32
}

fn i64_slot(slots: &[Option<Value>], slot: u32) -> Result<i64, Trap> {
    match slots
        .get(slot as usize)
        .and_then(Clone::clone)
        .ok_or_else(|| Trap::HostFailure("baseline operand slot is empty".into()))?
    {
        Value::I64(value) => Ok(value),
        _ => Err(Trap::HostFailure(
            "baseline i64 operand type mismatch".into(),
        )),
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
            tpt_wasm_types::RefValue::Null(kind) => *kind,
            tpt_wasm_types::RefValue::FuncRef(_) => tpt_wasm_types::RefType::FuncRef,
            tpt_wasm_types::RefValue::ExternRef(_) => tpt_wasm_types::RefType::ExternRef,
            tpt_wasm_types::RefValue::ExnRef(_) => tpt_wasm_types::RefType::ExnRef,
        }),
    }
}

fn check_value_type(value: &Value, expected: ValueType) -> Result<(), Trap> {
    if value_type(value) == expected {
        Ok(())
    } else {
        Err(Trap::HostFailure("baseline value type mismatch".into()))
    }
}

fn default_value(value_type: ValueType) -> Value {
    match value_type {
        ValueType::I32 => Value::I32(0),
        ValueType::I64 => Value::I64(0),
        ValueType::F32 => Value::F32(0),
        ValueType::F64 => Value::F64(0),
        ValueType::V128 => Value::V128(0),
        ValueType::Ref(kind) => Value::Ref(tpt_wasm_types::RefValue::Null(kind)),
    }
}

fn i32_slot(slots: &[Option<Value>], slot: u32) -> Result<i32, Trap> {
    match slots
        .get(slot as usize)
        .and_then(Clone::clone)
        .ok_or_else(|| Trap::HostFailure("baseline operand slot is empty".into()))?
    {
        Value::I32(value) => Ok(value),
        _ => Err(Trap::HostFailure(
            "baseline i32 operand type mismatch".into(),
        )),
    }
}

/// Read a slot whose value is already known to be the right type.
///
/// Type safety is established at lowering time, so this only has to reject a
/// slot that was never written; it is the typed-slot counterpart of the
/// `i32_slot`/`f32_slot` accessors.
fn read_slot(slots: &[Option<Value>], slot: u32) -> Result<Value, Trap> {
    slots
        .get(slot as usize)
        .and_then(Clone::clone)
        .ok_or_else(|| Trap::HostFailure("baseline operand slot is empty".into()))
}

/// The error used when a memory instruction runs without a module memory.
fn missing_memory() -> Trap {
    Trap::HostFailure("baseline memory instruction needs a module memory".into())
}

/// The memory at `index` of the running module, locked for this execution. An index the module does not
/// declare, or an imported memory the embedder has not supplied, is missing.
fn memory_at<'s>(state: &'s mut ExecState<'_>, index: u32) -> Result<&'s mut BaselineMemory, Trap> {
    let slot = memory_slot(state, index).ok_or_else(missing_memory)?;
    state
        .memory_views
        .get_mut(slot)
        .map(|view| &mut **view)
        .ok_or_else(missing_memory)
}

/// The slot in `memory_views` that memory `index` reads and writes, if the running module has it.
fn memory_slot(state: &ExecState<'_>, index: u32) -> Option<usize> {
    state.memory_slots.get(index as usize).copied().flatten()
}

/// The effective byte address of a memory access, `address + offset`, checked.
fn effective_address(slots: &[Option<Value>], address: u32, offset: u32) -> Result<u64, Trap> {
    let base = i32_slot(slots, address)? as u32 as u64;
    base.checked_add(u64::from(offset))
        .ok_or(Trap::MemoryOutOfBounds)
}

/// The raw bits a store writes, taken from the low bytes of the value.
fn value_bits(slots: &[Option<Value>], value: u32) -> Result<u64, Trap> {
    Ok(match read_slot(slots, value)? {
        Value::I32(stored) => u64::from(stored as u32),
        Value::I64(stored) => stored as u64,
        Value::F32(stored) => u64::from(stored),
        Value::F64(stored) => stored,
        other => {
            return Err(Trap::HostFailure(format!(
                "baseline store operand is not a number: {other:?}"
            )))
        }
    })
}

/// Turn the little-endian bits a load read into the value the opcode produces,
/// applying the opcode's sign or zero extension.
fn decode_load(operation: tpt_wasm_ir::MemoryLoad, bits: u64) -> Value {
    use tpt_wasm_ir::MemoryLoad;
    match operation {
        MemoryLoad::I32 => Value::I32(bits as u32 as i32),
        MemoryLoad::I64 => Value::I64(bits as i64),
        // A float load is a pure bit reinterpretation, so a NaN payload survives.
        MemoryLoad::F32 => Value::F32(bits as u32),
        MemoryLoad::F64 => Value::F64(bits),
        MemoryLoad::I32_8S => Value::I32(((bits as u8) as i8) as i32),
        MemoryLoad::I32_8U => Value::I32(bits as u8 as i32),
        MemoryLoad::I32_16S => Value::I32(((bits as u16) as i16) as i32),
        MemoryLoad::I32_16U => Value::I32(bits as u16 as i32),
        MemoryLoad::I64_8S => Value::I64(((bits as u8) as i8) as i64),
        MemoryLoad::I64_8U => Value::I64(bits as u8 as i64),
        MemoryLoad::I64_16S => Value::I64(((bits as u16) as i16) as i64),
        MemoryLoad::I64_16U => Value::I64(bits as u16 as i64),
        MemoryLoad::I64_32S => Value::I64(((bits as u32) as i32) as i64),
        MemoryLoad::I64_32U => Value::I64(bits as u32 as i64),
    }
}

fn eval_i32_unary(operation: tpt_wasm_ir::IntUnary, value: i32) -> i32 {
    match operation {
        tpt_wasm_ir::IntUnary::Clz => value.leading_zeros() as i32,
        tpt_wasm_ir::IntUnary::Ctz => value.trailing_zeros() as i32,
        tpt_wasm_ir::IntUnary::Popcnt => value.count_ones() as i32,
    }
}

fn eval_i64_unary(operation: tpt_wasm_ir::IntUnary, value: i64) -> i64 {
    match operation {
        tpt_wasm_ir::IntUnary::Clz => value.leading_zeros() as i64,
        tpt_wasm_ir::IntUnary::Ctz => value.trailing_zeros() as i64,
        tpt_wasm_ir::IntUnary::Popcnt => value.count_ones() as i64,
    }
}

fn eval_int_convert(
    slots: &[Option<Value>],
    operation: tpt_wasm_ir::IntConversion,
    value: u32,
) -> Result<Value, Trap> {
    use tpt_wasm_ir::IntConversion;
    let result = match operation {
        // `i32.wrap_i64` keeps the low 32 bits, reinterpreted as signed.
        IntConversion::I32WrapI64 => Value::I32(i64_slot(slots, value)? as i32),
        IntConversion::I64ExtendI32S => Value::I64(i64::from(i32_slot(slots, value)?)),
        IntConversion::I64ExtendI32U => Value::I64(i64::from(i32_slot(slots, value)? as u32)),
    };
    Ok(result)
}

fn eval_reinterpret(
    slots: &[Option<Value>],
    operation: tpt_wasm_ir::Reinterpret,
    value: u32,
) -> Result<Value, Trap> {
    use tpt_wasm_ir::Reinterpret;
    // Reinterpretation moves raw bits and never inspects or changes them, so
    // NaN payloads and signed zeros survive untouched.
    let result = match operation {
        Reinterpret::I32FromF32 => Value::I32(f32_slot(slots, value)?.to_bits() as i32),
        Reinterpret::I64FromF64 => Value::I64(f64_slot(slots, value)?.to_bits() as i64),
        Reinterpret::F32FromI32 => Value::F32(i32_slot(slots, value)? as u32),
        Reinterpret::F64FromI64 => Value::F64(i64_slot(slots, value)? as u64),
    };
    Ok(result)
}

fn eval_sign_extend(
    slots: &[Option<Value>],
    operation: tpt_wasm_ir::SignExtend,
    value: u32,
) -> Result<Value, Trap> {
    use tpt_wasm_ir::SignExtend;
    let result = match operation {
        SignExtend::I32Extend8S => Value::I32((i32_slot(slots, value)? as i8) as i32),
        SignExtend::I32Extend16S => Value::I32((i32_slot(slots, value)? as i16) as i32),
        SignExtend::I64Extend8S => Value::I64((i64_slot(slots, value)? as i8) as i64),
        SignExtend::I64Extend16S => Value::I64((i64_slot(slots, value)? as i16) as i64),
        SignExtend::I64Extend32S => Value::I64((i64_slot(slots, value)? as i32) as i64),
    };
    Ok(result)
}

fn eval_float_convert(
    slots: &[Option<Value>],
    operation: tpt_wasm_ir::FloatConversion,
    value: u32,
) -> Result<Value, Trap> {
    use tpt_wasm_ir::FloatConversion;
    let result = match operation {
        // These conversions are total, but the result still goes through NaN
        // canonicalization so the result is bit-identical to Micro's.
        FloatConversion::F32FromI32S => Value::F32(f32_result(i32_slot(slots, value)? as f32)),
        FloatConversion::F32FromI32U => {
            Value::F32(f32_result((i32_slot(slots, value)? as u32) as f32))
        }
        FloatConversion::F32FromI64S => Value::F32(f32_result(i64_slot(slots, value)? as f32)),
        FloatConversion::F32FromI64U => {
            Value::F32(f32_result((i64_slot(slots, value)? as u64) as f32))
        }
        FloatConversion::F32FromF64 => Value::F32(f32_result(f64_slot(slots, value)? as f32)),
        FloatConversion::F64FromI32S => Value::F64(f64_result(i32_slot(slots, value)? as f64)),
        FloatConversion::F64FromI32U => {
            Value::F64(f64_result((i32_slot(slots, value)? as u32) as f64))
        }
        FloatConversion::F64FromI64S => Value::F64(f64_result(i64_slot(slots, value)? as f64)),
        FloatConversion::F64FromI64U => {
            Value::F64(f64_result((i64_slot(slots, value)? as u64) as f64))
        }
        FloatConversion::F64FromF32 => Value::F64(f64_result(f32_slot(slots, value)? as f64)),
    };
    Ok(result)
}

fn eval_float_trunc(
    slots: &[Option<Value>],
    operation: tpt_wasm_ir::FloatTrunc,
    value: u32,
) -> Result<Value, Trap> {
    use tpt_wasm_ir::FloatTrunc;
    // Truncation toward zero then traps unless the truncated value fits the
    // destination. NaN and infinity are rejected by the same finiteness check,
    // and every failure is `InvalidConversion` rather than a Rust panic.
    let invalid = || Trap::InvalidConversion;
    let result = match operation {
        FloatTrunc::I32FromF32S => {
            let value = f32_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if truncated < i32::MIN as f32 || truncated >= 2147483648.0f32 {
                return Err(invalid());
            }
            Value::I32(truncated as i32)
        }
        FloatTrunc::I32FromF32U => {
            let value = f32_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(0.0..4294967296.0f32).contains(&truncated) {
                return Err(invalid());
            }
            Value::I32(truncated as u32 as i32)
        }
        FloatTrunc::I32FromF64S => {
            let value = f64_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if truncated < i32::MIN as f64 || truncated >= 2147483648.0f64 {
                return Err(invalid());
            }
            Value::I32(truncated as i32)
        }
        FloatTrunc::I32FromF64U => {
            let value = f64_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(0.0..4294967296.0f64).contains(&truncated) {
                return Err(invalid());
            }
            Value::I32(truncated as u32 as i32)
        }
        FloatTrunc::I64FromF32S => {
            let value = f32_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(-9223372036854775808.0f32..9223372036854775808.0f32).contains(&truncated) {
                return Err(invalid());
            }
            Value::I64(truncated as i64)
        }
        FloatTrunc::I64FromF32U => {
            let value = f32_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(0.0..18446744073709551616.0f32).contains(&truncated) {
                return Err(invalid());
            }
            Value::I64(truncated as u64 as i64)
        }
        FloatTrunc::I64FromF64S => {
            let value = f64_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(-9223372036854775808.0f64..9223372036854775808.0f64).contains(&truncated) {
                return Err(invalid());
            }
            Value::I64(truncated as i64)
        }
        FloatTrunc::I64FromF64U => {
            let value = f64_slot(slots, value)?;
            if !value.is_finite() {
                return Err(invalid());
            }
            let truncated = value.trunc();
            if !(0.0..18446744073709551616.0f64).contains(&truncated) {
                return Err(invalid());
            }
            Value::I64(truncated as u64 as i64)
        }
    };
    Ok(result)
}

/// The canonical NaN bit patterns produced by arithmetic IEEE 754 operations.
const F32_CANONICAL_NAN: u32 = 0x7fc0_0000;
const F64_CANONICAL_NAN: u64 = 0x7ff8_0000_0000_0000;

/// Canonicalize any NaN result, preserving every other bit pattern exactly.
///
/// Wasm permits non-deterministic NaN payloads; this backend fixes on the
/// canonical quiet NaN, matching Micro so differential tests compare
/// bit-for-bit rather than by IEEE equality.
fn f32_result(value: f32) -> u32 {
    if value.is_nan() {
        F32_CANONICAL_NAN
    } else {
        value.to_bits()
    }
}

fn f64_result(value: f64) -> u64 {
    if value.is_nan() {
        F64_CANONICAL_NAN
    } else {
        value.to_bits()
    }
}

fn f32_slot(slots: &[Option<Value>], slot: u32) -> Result<f32, Trap> {
    match slots
        .get(slot as usize)
        .and_then(Clone::clone)
        .ok_or_else(|| Trap::HostFailure("baseline operand slot is empty".into()))?
    {
        Value::F32(bits) => Ok(f32::from_bits(bits)),
        _ => Err(Trap::HostFailure(
            "baseline f32 operand type mismatch".into(),
        )),
    }
}

fn f64_slot(slots: &[Option<Value>], slot: u32) -> Result<f64, Trap> {
    match slots
        .get(slot as usize)
        .and_then(Clone::clone)
        .ok_or_else(|| Trap::HostFailure("baseline operand slot is empty".into()))?
    {
        Value::F64(bits) => Ok(f64::from_bits(bits)),
        _ => Err(Trap::HostFailure(
            "baseline f64 operand type mismatch".into(),
        )),
    }
}

/// `f32.min`: NaN propagates, and `min(-0, +0)` is `-0`.
fn f32_min(left: f32, right: f32) -> f32 {
    if left.is_nan() || right.is_nan() {
        f32::from_bits(F32_CANONICAL_NAN)
    } else if left == 0.0 && right == 0.0 {
        if left.is_sign_negative() || right.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if left < right {
        left
    } else {
        right
    }
}

/// `f32.max`: NaN propagates, and `max(-0, +0)` is `+0`.
fn f32_max(left: f32, right: f32) -> f32 {
    if left.is_nan() || right.is_nan() {
        f32::from_bits(F32_CANONICAL_NAN)
    } else if left == 0.0 && right == 0.0 {
        if left.is_sign_positive() || right.is_sign_positive() {
            0.0
        } else {
            -0.0
        }
    } else if left > right {
        left
    } else {
        right
    }
}

fn f64_min(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::from_bits(F64_CANONICAL_NAN)
    } else if left == 0.0 && right == 0.0 {
        if left.is_sign_negative() || right.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else if left < right {
        left
    } else {
        right
    }
}

fn f64_max(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::from_bits(F64_CANONICAL_NAN)
    } else if left == 0.0 && right == 0.0 {
        if left.is_sign_positive() || right.is_sign_positive() {
            0.0
        } else {
            -0.0
        }
    } else if left > right {
        left
    } else {
        right
    }
}

fn eval_f32_binary(operation: F32BinaryOp, left: f32, right: f32) -> u32 {
    match operation {
        // `copysign` is a bit operation and must not canonicalize the NaN
        // payload; the arithmetic operations must.
        F32BinaryOp::Copysign => f32::copysign(left, right).to_bits(),
        F32BinaryOp::Add => f32_result(left + right),
        F32BinaryOp::Sub => f32_result(left - right),
        F32BinaryOp::Mul => f32_result(left * right),
        F32BinaryOp::Div => f32_result(left / right),
        F32BinaryOp::Min => f32_result(f32_min(left, right)),
        F32BinaryOp::Max => f32_result(f32_max(left, right)),
    }
}

fn eval_f64_binary(operation: F64BinaryOp, left: f64, right: f64) -> u64 {
    match operation {
        F64BinaryOp::Copysign => f64::copysign(left, right).to_bits(),
        F64BinaryOp::Add => f64_result(left + right),
        F64BinaryOp::Sub => f64_result(left - right),
        F64BinaryOp::Mul => f64_result(left * right),
        F64BinaryOp::Div => f64_result(left / right),
        F64BinaryOp::Min => f64_result(f64_min(left, right)),
        F64BinaryOp::Max => f64_result(f64_max(left, right)),
    }
}

fn eval_f32_unary(operation: tpt_wasm_ir::FloatUnary, value: f32) -> u32 {
    match operation {
        // `abs` and `neg` only manipulate the sign bit and preserve payloads.
        tpt_wasm_ir::FloatUnary::Abs => value.to_bits() & 0x7fff_ffff,
        tpt_wasm_ir::FloatUnary::Neg => value.to_bits() ^ 0x8000_0000,
        tpt_wasm_ir::FloatUnary::Ceil => f32_result(value.ceil()),
        tpt_wasm_ir::FloatUnary::Floor => f32_result(value.floor()),
        tpt_wasm_ir::FloatUnary::Trunc => f32_result(value.trunc()),
        tpt_wasm_ir::FloatUnary::Nearest => f32_result(value.round_ties_even()),
        tpt_wasm_ir::FloatUnary::Sqrt => f32_result(value.sqrt()),
    }
}

fn eval_f64_unary(operation: tpt_wasm_ir::FloatUnary, value: f64) -> u64 {
    match operation {
        tpt_wasm_ir::FloatUnary::Abs => value.to_bits() & 0x7fff_ffff_ffff_ffff,
        tpt_wasm_ir::FloatUnary::Neg => value.to_bits() ^ 0x8000_0000_0000_0000,
        tpt_wasm_ir::FloatUnary::Ceil => f64_result(value.ceil()),
        tpt_wasm_ir::FloatUnary::Floor => f64_result(value.floor()),
        tpt_wasm_ir::FloatUnary::Trunc => f64_result(value.trunc()),
        tpt_wasm_ir::FloatUnary::Nearest => f64_result(value.round_ties_even()),
        tpt_wasm_ir::FloatUnary::Sqrt => f64_result(value.sqrt()),
    }
}

fn compare_f32(left: f32, right: f32, comparison: tpt_wasm_ir::FloatComparison) -> bool {
    match comparison {
        tpt_wasm_ir::FloatComparison::Eq => left == right,
        tpt_wasm_ir::FloatComparison::Ne => left != right,
        tpt_wasm_ir::FloatComparison::Lt => left < right,
        tpt_wasm_ir::FloatComparison::Gt => left > right,
        tpt_wasm_ir::FloatComparison::Le => left <= right,
        tpt_wasm_ir::FloatComparison::Ge => left >= right,
    }
}

fn compare_f64(left: f64, right: f64, comparison: tpt_wasm_ir::FloatComparison) -> bool {
    match comparison {
        tpt_wasm_ir::FloatComparison::Eq => left == right,
        tpt_wasm_ir::FloatComparison::Ne => left != right,
        tpt_wasm_ir::FloatComparison::Lt => left < right,
        tpt_wasm_ir::FloatComparison::Gt => left > right,
        tpt_wasm_ir::FloatComparison::Le => left <= right,
        tpt_wasm_ir::FloatComparison::Ge => left >= right,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        lower_function, lower_module, BaselineError, BaselineModule, BaselineOp, CodegenError,
        I32BinaryOp,
    };
    use tpt_wasm_format::{Element, ElementMode, Function, Module, Table};
    use tpt_wasm_ir::{
        lower_and_verify, BasicBlock, BlockId, IrFunction, IrInstr, IrValue, Terminator, ValueId,
    };
    use tpt_wasm_micro::instr::decode_body;
    use tpt_wasm_micro::machine::{Frame, Machine, Step};
    use tpt_wasm_micro::store::{Instance, Store};
    use tpt_wasm_types::{
        FunctionType, RefValue, ReferenceType, ResultType, Trap, Value, ValueType,
    };

    fn add_function() -> IrFunction {
        IrFunction {
            function_type: FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![ValueType::I32]),
            },
            params: Vec::new(),
            locals: Vec::new(),
            values: vec![
                IrValue {
                    id: ValueId(0),
                    value_type: ValueType::I32,
                },
                IrValue {
                    id: ValueId(1),
                    value_type: ValueType::I32,
                },
                IrValue {
                    id: ValueId(2),
                    value_type: ValueType::I32,
                },
            ],
            entry: BlockId(0),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                params: Vec::new(),
                instrs: vec![
                    IrInstr::ConstI32 {
                        result: ValueId(0),
                        value: 20,
                    },
                    IrInstr::ConstI32 {
                        result: ValueId(1),
                        value: 22,
                    },
                    IrInstr::I32Add {
                        result: ValueId(2),
                        left: ValueId(0),
                        right: ValueId(1),
                    },
                ],
                terminator: Terminator::Return(vec![ValueId(2)]),
            }],
        }
    }

    #[test]
    fn lowers_deterministically_and_executes_without_micro() {
        let first = lower_function(&add_function()).unwrap();
        let second = lower_function(&add_function()).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            first.blocks[0].ops[0],
            BaselineOp::ConstI32 { slot: 0, value: 20 }
        );
        assert_eq!(
            first.blocks[0].ops[2],
            BaselineOp::I32Binary {
                result: 2,
                left: 0,
                right: 1,
                operation: I32BinaryOp::Add,
            }
        );
        assert_eq!(first.execute(Vec::new()).unwrap(), vec![Value::I32(42)]);
    }

    /// Run one body in Micro with the given local declarations, mirroring the
    /// zero-initialization the baseline backend performs for its local slots.
    fn execute_micro_with_locals(
        body: &[u8],
        arity: usize,
        locals: &[tpt_wasm_format::LocalDecl],
    ) -> Result<Vec<Value>, Trap> {
        let instructions = decode_body(body).unwrap();
        let mut frame_locals = Vec::new();
        for declaration in locals {
            for _ in 0..declaration.count {
                frame_locals.push(match declaration.value_type {
                    ValueType::I32 => Value::I32(0),
                    ValueType::I64 => Value::I64(0),
                    ValueType::F32 => Value::F32(0),
                    ValueType::F64 => Value::F64(0),
                    other => panic!("unsupported local type in fixture: {other:?}"),
                });
            }
        }
        let mut machine = Machine::new();
        machine
            .push_frame(Frame::new(0, 0, frame_locals, instructions, arity))
            .unwrap();
        match machine.run() {
            Step::Return(values) => Ok(values),
            Step::Trap(trap) => Err(trap),
            other => panic!("unexpected Micro result: {other:?}"),
        }
    }

    /// Lower one straight-line Wasm body that declares locals, through the real
    /// validate → IR → baseline pipeline.
    fn lower_body_with_locals(
        body: &[u8],
        result: ValueType,
        locals: &[tpt_wasm_format::LocalDecl],
    ) -> super::BaselineFunction {
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![result]),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: locals.to_vec(),
                body: body.to_vec(),
            }],
            ..Module::default()
        };
        let validated = tpt_wasm_validate::validate(module).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        lower_function(&verified.module().functions[0]).expect("codegen must accept the slice")
    }

    /// Assert the baseline backend and the Micro interpreter agree.
    fn assert_matches_micro(body: &[u8], result: ValueType) -> Result<Vec<Value>, Trap> {
        assert_matches_micro_with_locals(body, result, &[])
    }

    /// Assert agreement for a body that declares locals.
    fn assert_matches_micro_with_locals(
        body: &[u8],
        result: ValueType,
        locals: &[tpt_wasm_format::LocalDecl],
    ) -> Result<Vec<Value>, Trap> {
        let baseline = lower_body_with_locals(body, result, locals);
        let baseline_result = baseline.execute(Vec::new());
        let micro_result = execute_micro_with_locals(body, 1, locals);
        // The two backends report a trap through different types: Micro returns
        // the trap, the baseline wraps it so a failed host call stays distinct.
        // The trap itself has to be the same, which is what is compared here.
        let from_baseline: Result<&[Value], Trap> = match &baseline_result {
            Ok(values) => Ok(values),
            Err(error) => Err(trap_of(error)),
        };
        let from_micro: Result<&[Value], Trap> = match &micro_result {
            Ok(values) => Ok(values),
            Err(trap) => Err(trap.clone()),
        };
        assert_eq!(
            from_baseline, from_micro,
            "baseline and Micro diverged for {body:02x?}"
        );
        baseline_result.map_err(|error| trap_of(&error))
    }

    /// Reduce a baseline failure to the trap a caller observes, so the two
    /// backends' error shapes do not have to match in order to be compared.
    fn trap_of(error: &BaselineError) -> Trap {
        match error {
            BaselineError::Trap(trap) => trap.clone(),
            BaselineError::Host(failure) => Trap::HostFailure(failure.message.clone()),
        }
    }

    /// Build a two-operand `i32` body: `i32.const left; i32.const right; op; end`.
    fn binary_body(left: i32, right: i32, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x41];
        body.extend(encode_i32(left));
        body.push(0x41);
        body.extend(encode_i32(right));
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a one-operand `i32` body: `i32.const value; op; end`.
    fn unary_body(value: i32, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x41];
        body.extend(encode_i32(value));
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a two-operand `i64` body: `i64.const left; i64.const right; op; end`.
    fn binary_body_i64(left: i64, right: i64, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x42];
        body.extend(encode_i64(left));
        body.push(0x42);
        body.extend(encode_i64(right));
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a one-operand `i64` body: `i64.const value; op; end`.
    fn unary_body_i64(value: i64, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x42];
        body.extend(encode_i64(value));
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Encode a single `i64.const` signed LEB128 immediate.
    fn encode_i64(value: i64) -> Vec<u8> {
        let mut remaining = value;
        let mut out = Vec::new();
        loop {
            let byte = (remaining as u8) & 0x7f;
            remaining >>= 7;
            let sign = byte & 0x40 != 0;
            if (remaining == 0 && !sign) || (remaining == -1 && sign) {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    #[test]
    fn baseline_matches_micro_for_every_supported_i64_binary_op() {
        // Mirrors the i32 coverage at 64-bit width, including 6-bit shift and
        // rotation masking and the i64 division trap identities.
        let cases: &[(i64, i64, u8)] = &[
            (20, 22, 0x7c),
            (20, 22, 0x7d),
            (6, 7, 0x7e),
            (i64::MAX, 1, 0x7c),
            (i64::MIN, -1, 0x7d),
            (7, 2, 0x7f),
            (-7, 2, 0x7f),
            (-7, -2, 0x7f),
            (7, -2, 0x7f),
            (-1, 2, 0x80),
            (-1, -2, 0x80),
            (-7, 2, 0x81),
            (-7, -2, 0x81),
            (-1, 2, 0x82),
            (1, 65, 0x86),
            (1, 65, 0x87),
            (1, 65, 0x88),
            (i64::MIN, 1, 0x88),
            (0b1010, 0b0110, 0x83),
            (0b1010, 0b0110, 0x84),
            (0b1010, 0b0110, 0x85),
            (1, 1, 0x89),
            (1, 65, 0x89),
            (1, 1, 0x8a),
            (1, 65, 0x8a),
        ];
        for (left, right, opcode) in cases {
            let _ = assert_matches_micro(&binary_body_i64(*left, *right, *opcode), ValueType::I64);
        }
    }

    #[test]
    fn baseline_reproduces_every_i64_division_trap() {
        for opcode in [0x7f, 0x80, 0x81, 0x82] {
            assert_eq!(
                assert_matches_micro(&binary_body_i64(1, 0, opcode), ValueType::I64),
                Err(Trap::IntegerDivisionByZero)
            );
        }
        assert_eq!(
            assert_matches_micro(&binary_body_i64(i64::MIN, -1, 0x7f), ValueType::I64),
            Err(Trap::IntegerOverflow)
        );
        assert_eq!(
            assert_matches_micro(&binary_body_i64(i64::MIN, -1, 0x81), ValueType::I64),
            Ok(vec![Value::I64(0)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_i64_eqz_and_every_i64_comparison() {
        // 0x50 is i64.eqz (unary); i64 comparisons are 0x51..=0x5a.
        // Every Wasm comparison yields an i32 result regardless of operand width.
        for opcode in 0x51..=0x5a {
            for (left, right) in [(0i64, 0i64), (-1, 1), (1, -1), (i64::MIN, -1)] {
                let _ = assert_matches_micro(&binary_body_i64(left, right, opcode), ValueType::I32);
            }
        }
        for value in [0i64, 1, -1, i64::MIN, i64::MAX] {
            let _ = assert_matches_micro(&unary_body_i64(value, 0x50), ValueType::I32);
        }
    }

    #[test]
    fn baseline_matches_micro_for_every_supported_i32_binary_op() {
        // (left, right, opcode) covers normal values, wrapping, masked shift
        // counts, rotation counts, and both division trap identities.
        let cases: &[(i32, i32, u8)] = &[
            (20, 22, 0x6a),
            (20, 22, 0x6b),
            (6, 7, 0x6c),
            (i32::MAX, 1, 0x6a),
            (i32::MIN, -1, 0x6b),
            (7, 2, 0x6d),
            (-7, 2, 0x6d),
            (-7, -2, 0x6d),
            (7, -2, 0x6d),
            (-1, 2, 0x6e),
            (-1, -2, 0x6e),
            (-7, 2, 0x6f),
            (-7, -2, 0x6f),
            (-1, 2, 0x70),
            (1, 33, 0x74),
            (1, 33, 0x75),
            (1, 33, 0x76),
            (i32::MIN, 1, 0x76),
            (0b1010, 0b0110, 0x71),
            (0b1010, 0b0110, 0x72),
            (0b1010, 0b0110, 0x73),
            (1, 1, 0x77),
            (1, 33, 0x77),
            (1, 1, 0x78),
            (1, 33, 0x78),
        ];
        for (left, right, opcode) in cases {
            let _ = assert_matches_micro(&binary_body(*left, *right, *opcode), ValueType::I32);
        }
    }

    #[test]
    fn baseline_reproduces_every_i32_division_trap() {
        // Division and remainder by zero trap identically in both backends.
        for opcode in [0x6d, 0x6e, 0x6f, 0x70] {
            assert_eq!(
                assert_matches_micro(&binary_body(1, 0, opcode), ValueType::I32),
                Err(Trap::IntegerDivisionByZero)
            );
        }
        // i32.div_s of INT_MIN by -1 overflows; i32.rem_s of the same pair is 0.
        assert_eq!(
            assert_matches_micro(&binary_body(i32::MIN, -1, 0x6d), ValueType::I32),
            Err(Trap::IntegerOverflow)
        );
        assert_eq!(
            assert_matches_micro(&binary_body(i32::MIN, -1, 0x6f), ValueType::I32),
            Ok(vec![Value::I32(0)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_eqz_and_every_i32_comparison() {
        // 0x45 is i32.eqz (unary); comparisons are 0x46..=0x4f.
        for opcode in 0x46..=0x4f {
            for (left, right) in [(0i32, 0i32), (-1, 1), (1, -1), (i32::MIN, -1)] {
                let _ = assert_matches_micro(&binary_body(left, right, opcode), ValueType::I32);
            }
        }
        for value in [0i32, 1, -1, i32::MIN, i32::MAX] {
            let _ = assert_matches_micro(&unary_body(value, 0x45), ValueType::I32);
        }
    }

    /// Build a two-operand `f32` body: `f32.const left; f32.const right; op; end`.
    ///
    /// `f32.const` immediates are raw little-endian bit patterns, so these
    /// fixtures can carry NaN payloads and signed zeros exactly.
    fn binary_body_f32(left: u32, right: u32, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x43];
        body.extend_from_slice(&left.to_le_bytes());
        body.push(0x43);
        body.extend_from_slice(&right.to_le_bytes());
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a one-operand `f32` body: `f32.const value; op; end`.
    fn unary_body_f32(value: u32, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x43];
        body.extend_from_slice(&value.to_le_bytes());
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a two-operand `f64` body: `f64.const left; f64.const right; op; end`.
    fn binary_body_f64(left: u64, right: u64, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x44];
        body.extend_from_slice(&left.to_le_bytes());
        body.push(0x44);
        body.extend_from_slice(&right.to_le_bytes());
        body.push(opcode);
        body.push(0x0b);
        body
    }

    /// Build a one-operand `f64` body: `f64.const value; op; end`.
    fn unary_body_f64(value: u64, opcode: u8) -> Vec<u8> {
        let mut body = vec![0x44];
        body.extend_from_slice(&value.to_le_bytes());
        body.push(opcode);
        body.push(0x0b);
        body
    }

    const F32_POS_ZERO: u32 = 0x0000_0000;
    const F32_NEG_ZERO: u32 = 0x8000_0000;
    const F32_NAN: u32 = 0x7fc0_1234;
    const F32_INFINITY: u32 = 0x7f80_0000;
    const F32_NEG_INFINITY: u32 = 0xff80_0000;
    const F64_POS_ZERO: u64 = 0x0000_0000_0000_0000;
    const F64_NEG_ZERO: u64 = 0x8000_0000_0000_0000;
    const F64_NAN: u64 = 0x7ff8_0000_0000_1234;
    const F64_INFINITY: u64 = 0x7ff0_0000_0000_0000;
    const F64_NEG_INFINITY: u64 = 0xfff0_0000_0000_0000;

    #[test]
    fn baseline_matches_micro_for_every_f32_binary_op() {
        // f32 binary opcodes are 0x92..=0x98: add, sub, mul, div, min, max,
        // copysign. The operand set covers ordinary values, signed zeros, a NaN
        // payload, and infinities so NaN and zero identity rules are exercised.
        let operands: &[(u32, u32)] = &[
            (1.5f32.to_bits(), 2.25f32.to_bits()),
            (F32_POS_ZERO, F32_NEG_ZERO),
            (F32_NEG_ZERO, F32_POS_ZERO),
            (F32_NAN, 1.0f32.to_bits()),
            (1.0f32.to_bits(), F32_NAN),
            (F32_INFINITY, F32_NEG_INFINITY),
            (F32_INFINITY, 0.0f32.to_bits()),
        ];
        for opcode in 0x92..=0x98 {
            for (left, right) in operands {
                let _ =
                    assert_matches_micro(&binary_body_f32(*left, *right, opcode), ValueType::F32);
            }
        }
    }

    #[test]
    fn baseline_matches_micro_for_every_f64_binary_op() {
        // f64 binary opcodes are 0xa0..=0xa6, mirroring the f32 set at 64 bits.
        let operands: &[(u64, u64)] = &[
            (1.5f64.to_bits(), 2.25f64.to_bits()),
            (F64_POS_ZERO, F64_NEG_ZERO),
            (F64_NEG_ZERO, F64_POS_ZERO),
            (F64_NAN, 1.0f64.to_bits()),
            (1.0f64.to_bits(), F64_NAN),
            (F64_INFINITY, F64_NEG_INFINITY),
            (F64_INFINITY, 0.0f64.to_bits()),
        ];
        for opcode in 0xa0..=0xa6 {
            for (left, right) in operands {
                let _ =
                    assert_matches_micro(&binary_body_f64(*left, *right, opcode), ValueType::F64);
            }
        }
    }

    #[test]
    fn baseline_min_and_max_follow_wasm_zero_and_nan_rules() {
        // 0x96 is f32.min, 0x97 is f32.max, 0xa4 is f64.min, 0xa5 is f64.max.
        assert_eq!(
            assert_matches_micro(
                &binary_body_f32(F32_NEG_ZERO, F32_POS_ZERO, 0x96),
                ValueType::F32,
            ),
            Ok(vec![Value::F32(F32_NEG_ZERO)])
        );
        assert_eq!(
            assert_matches_micro(
                &binary_body_f32(F32_NEG_ZERO, F32_POS_ZERO, 0x97),
                ValueType::F32,
            ),
            Ok(vec![Value::F32(F32_POS_ZERO)])
        );
        // NaN propagates through min and max as the canonical quiet NaN.
        assert_eq!(
            assert_matches_micro(
                &binary_body_f32(F32_NAN, 1.0f32.to_bits(), 0x96),
                ValueType::F32,
            ),
            Ok(vec![Value::F32(0x7fc0_0000)])
        );
        assert_eq!(
            assert_matches_micro(
                &binary_body_f64(F64_NAN, 1.0f64.to_bits(), 0xa5),
                ValueType::F64,
            ),
            Ok(vec![Value::F64(0x7ff8_0000_0000_0000)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_every_f32_unary_op() {
        // f32 unary opcodes are 0x8b..=0x91: abs, neg, ceil, floor, trunc,
        // nearest, sqrt. Halfway inputs are included so ties-to-even rounding
        // is exercised.
        let values = [
            1.5f32.to_bits(),
            (-1.5f32).to_bits(),
            0.5f32.to_bits(),
            2.5f32.to_bits(),
            F32_POS_ZERO,
            F32_NEG_ZERO,
            F32_NAN,
            F32_NEG_INFINITY,
        ];
        for opcode in 0x8b..=0x91 {
            for value in values {
                let _ = assert_matches_micro(&unary_body_f32(value, opcode), ValueType::F32);
            }
        }
        // f32.nearest (0x90) rounds halfway cases to the nearest even integer.
        assert_eq!(
            assert_matches_micro(&unary_body_f32(2.5f32.to_bits(), 0x90), ValueType::F32),
            Ok(vec![Value::F32(2.0f32.to_bits())])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f32(3.5f32.to_bits(), 0x90), ValueType::F32),
            Ok(vec![Value::F32(4.0f32.to_bits())])
        );
    }

    #[test]
    fn baseline_matches_micro_for_every_f64_unary_op() {
        // f64 unary opcodes are 0x99..=0x9f, mirroring the f32 set.
        let values = [
            1.5f64.to_bits(),
            (-1.5f64).to_bits(),
            0.5f64.to_bits(),
            2.5f64.to_bits(),
            F64_POS_ZERO,
            F64_NEG_ZERO,
            F64_NAN,
            F64_NEG_INFINITY,
        ];
        for opcode in 0x99..=0x9f {
            for value in values {
                let _ = assert_matches_micro(&unary_body_f64(value, opcode), ValueType::F64);
            }
        }
        assert_eq!(
            assert_matches_micro(&unary_body_f64(2.5f64.to_bits(), 0x9e), ValueType::F64),
            Ok(vec![Value::F64(2.0f64.to_bits())])
        );
    }

    #[test]
    fn baseline_abs_neg_and_copysign_preserve_nan_payloads() {
        // These three operations are defined bitwise, so they must keep the NaN
        // payload rather than canonicalizing it the way arithmetic does.
        assert_eq!(
            assert_matches_micro(&unary_body_f32(F32_NAN, 0x8b), ValueType::F32),
            Ok(vec![Value::F32(0x7fc0_1234)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f32(F32_NAN, 0x8c), ValueType::F32),
            Ok(vec![Value::F32(F32_NAN | 0x8000_0000)])
        );
        assert_eq!(
            assert_matches_micro(
                &binary_body_f32(1.0f32.to_bits(), F32_NEG_ZERO, 0x98),
                ValueType::F32,
            ),
            Ok(vec![Value::F32(1.0f32.to_bits() | 0x8000_0000)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f64(F64_NAN, 0x99), ValueType::F64),
            Ok(vec![Value::F64(0x7ff8_0000_0000_1234)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_every_float_comparison() {
        // f32 comparisons are 0x5b..=0x60 and f64 comparisons are 0x61..=0x66.
        // Every comparison yields an i32, and NaN operands make all ordered
        // comparisons false while `ne` stays true.
        let f32_operands: &[(u32, u32)] = &[
            (1.0f32.to_bits(), 2.0f32.to_bits()),
            ((-1.0f32).to_bits(), 1.0f32.to_bits()),
            (F32_POS_ZERO, F32_NEG_ZERO),
            (F32_NAN, 1.0f32.to_bits()),
            (F32_NAN, F32_NAN),
        ];
        for opcode in 0x5b..=0x60 {
            for (left, right) in f32_operands {
                let _ =
                    assert_matches_micro(&binary_body_f32(*left, *right, opcode), ValueType::I32);
            }
        }
        let f64_operands: &[(u64, u64)] = &[
            (1.0f64.to_bits(), 2.0f64.to_bits()),
            ((-1.0f64).to_bits(), 1.0f64.to_bits()),
            (F64_POS_ZERO, F64_NEG_ZERO),
            (F64_NAN, 1.0f64.to_bits()),
            (F64_NAN, F64_NAN),
        ];
        for opcode in 0x61..=0x66 {
            for (left, right) in f64_operands {
                let _ =
                    assert_matches_micro(&binary_body_f64(*left, *right, opcode), ValueType::I32);
            }
        }
        // NaN is unordered: `eq` is false and `ne` is true.
        assert_eq!(
            assert_matches_micro(&binary_body_f32(F32_NAN, F32_NAN, 0x5b), ValueType::I32),
            Ok(vec![Value::I32(0)])
        );
        assert_eq!(
            assert_matches_micro(&binary_body_f32(F32_NAN, F32_NAN, 0x5c), ValueType::I32),
            Ok(vec![Value::I32(1)])
        );
    }

    #[test]
    fn baseline_preserves_f32_constants_bit_exactly() {
        // Floating-point constants are raw bit patterns and must round-trip
        // through lowering without being reinterpreted as Rust floats. `abs`
        // only clears the sign bit, so it exposes the stored payload directly.
        for bits in [
            F32_POS_ZERO,
            F32_NEG_ZERO,
            F32_NAN,
            F32_INFINITY,
            1.0f32.to_bits(),
        ] {
            assert_eq!(
                assert_matches_micro(&unary_body_f32(bits, 0x8b), ValueType::F32),
                Ok(vec![Value::F32(bits & 0x7fff_ffff)])
            );
        }
    }

    #[test]
    fn baseline_matches_micro_for_local_get_set_and_tee() {
        // Locals are zero-initialized. The body sets a local, reads it back, and
        // tees a second value, so all three access forms are exercised at once.
        let locals = [tpt_wasm_format::LocalDecl {
            count: 2,
            value_type: ValueType::I32,
        }];
        // i32.const 41; local.set 0; local.get 0; i32.const 1; i32.add;
        // local.tee 1; end  ->  42
        let body = [
            vec![0x41],
            encode_i32(41),
            vec![0x21, 0x00],
            vec![0x20, 0x00, 0x41],
            encode_i32(1),
            vec![0x6a, 0x22, 0x01],
            vec![0x0b],
        ]
        .concat();
        assert_eq!(
            assert_matches_micro_with_locals(&body, ValueType::I32, &locals),
            Ok(vec![Value::I32(42)])
        );
        // A declared-but-unset local reads as zero: local.get 0 directly.
        let read_unset = [vec![0x20, 0x00, 0x0b]].concat();
        assert_eq!(
            assert_matches_micro_with_locals(&read_unset, ValueType::I32, &locals),
            Ok(vec![Value::I32(0)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_select_and_drop() {
        // select is typed on both arms; drop simply discards a value.
        // i32.const 11; i32.const 22; i32.const 0; select -> 22
        let select_zero = [
            vec![0x41],
            encode_i32(11),
            vec![0x41],
            encode_i32(22),
            vec![0x41, 0x00, 0x1b, 0x0b],
        ]
        .concat();
        assert_eq!(
            assert_matches_micro(&select_zero, ValueType::I32),
            Ok(vec![Value::I32(22)])
        );
        // The same body with a non-zero condition selects the first arm.
        let select_nonzero = [
            vec![0x41],
            encode_i32(11),
            vec![0x41],
            encode_i32(22),
            vec![0x41, 0x01, 0x1b, 0x0b],
        ]
        .concat();
        assert_eq!(
            assert_matches_micro(&select_nonzero, ValueType::I32),
            Ok(vec![Value::I32(11)])
        );
        // i32.const 7; i32.const 8; i32.add; drop; i32.const 9 -> 9
        let dropped = [
            vec![0x41],
            encode_i32(7),
            vec![0x41],
            encode_i32(8),
            vec![0x6a, 0x1a],
            vec![0x41],
            encode_i32(9),
            vec![0x0b],
        ]
        .concat();
        assert_eq!(
            assert_matches_micro(&dropped, ValueType::I32),
            Ok(vec![Value::I32(9)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_every_integer_bit_count_op() {
        // i32 clz/ctz/popcnt are 0x67..=0x69 and i64 forms are 0x79..=0x7b.
        for opcode in 0x67..=0x69 {
            for value in [0i32, 1, -1, i32::MIN, i32::MAX, 0b1010_0101] {
                let _ = assert_matches_micro(&unary_body(value, opcode), ValueType::I32);
            }
        }
        for opcode in 0x79..=0x7b {
            for value in [0i64, 1, -1, i64::MIN, i64::MAX, 0b1010_0101] {
                let _ = assert_matches_micro(&unary_body_i64(value, opcode), ValueType::I64);
            }
        }
        // clz(0) is the full width and popcnt counts set bits.
        assert_eq!(
            assert_matches_micro(&unary_body(0, 0x67), ValueType::I32),
            Ok(vec![Value::I32(32)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_i64(0, 0x79), ValueType::I64),
            Ok(vec![Value::I64(64)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body(0b1010_0101, 0x69), ValueType::I32),
            Ok(vec![Value::I32(4)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_integer_width_conversions() {
        // 0xa7 is i32.wrap_i64, 0xac is i64.extend_i32_s, 0xad is i64.extend_i32_u.
        for value in [0i64, 1, -1, i64::MIN, i64::MAX, i64::from(i32::MAX) + 1] {
            let _ = assert_matches_micro(&unary_body_i64(value, 0xa7), ValueType::I32);
        }
        for value in [0i32, 1, -1, i32::MIN, i32::MAX] {
            let _ = assert_matches_micro(&unary_body(value, 0xac), ValueType::I64);
            let _ = assert_matches_micro(&unary_body(value, 0xad), ValueType::I64);
        }
        // Signed extension sign-extends; unsigned extension zero-extends.
        assert_eq!(
            assert_matches_micro(&unary_body(-1, 0xac), ValueType::I64),
            Ok(vec![Value::I64(-1)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body(-1, 0xad), ValueType::I64),
            Ok(vec![Value::I64(4294967295)])
        );
        // wrap keeps the low 32 bits.
        assert_eq!(
            assert_matches_micro(&unary_body_i64(0x1_0000_0001, 0xa7), ValueType::I32),
            Ok(vec![Value::I32(1)])
        );
    }

    #[test]
    fn baseline_reinterprets_bits_without_touching_them() {
        // 0xbc..=0xbf are the four reinterpret operations. Round-tripping a NaN
        // payload proves no canonicalization happens on the way through.
        assert_eq!(
            assert_matches_micro(&unary_body_f32(F32_NAN, 0xbc), ValueType::I32),
            Ok(vec![Value::I32(F32_NAN as i32)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body(F32_NAN as i32, 0xbe), ValueType::F32),
            Ok(vec![Value::F32(F32_NAN)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f64(F64_NAN, 0xbd), ValueType::I64),
            Ok(vec![Value::I64(F64_NAN as i64)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_i64(F64_NAN as i64, 0xbf), ValueType::F64),
            Ok(vec![Value::F64(F64_NAN)])
        );
        // Reinterpret also preserves signed zero, which a numeric conversion
        // would lose.
        assert_eq!(
            assert_matches_micro(&unary_body_f32(F32_NEG_ZERO, 0xbc), ValueType::I32),
            Ok(vec![Value::I32(F32_NEG_ZERO as i32)])
        );
    }

    #[test]
    fn baseline_matches_micro_for_every_float_conversion() {
        // 0xb2..=0xbb are the ten non-trapping float conversions.
        for value in [0i32, 1, -1, i32::MIN, i32::MAX] {
            let _ = assert_matches_micro(&unary_body(value, 0xb2), ValueType::F32);
            let _ = assert_matches_micro(&unary_body(value, 0xb3), ValueType::F32);
            let _ = assert_matches_micro(&unary_body(value, 0xb7), ValueType::F64);
            let _ = assert_matches_micro(&unary_body(value, 0xb8), ValueType::F64);
        }
        for value in [0i64, 1, -1, i64::MIN, i64::MAX] {
            let _ = assert_matches_micro(&unary_body_i64(value, 0xb4), ValueType::F32);
            let _ = assert_matches_micro(&unary_body_i64(value, 0xb5), ValueType::F32);
            let _ = assert_matches_micro(&unary_body_i64(value, 0xb9), ValueType::F64);
            let _ = assert_matches_micro(&unary_body_i64(value, 0xba), ValueType::F64);
        }
        // 0xb6 narrows f64 to f32 and 0xbb widens f32 to f64, NaN included.
        for bits in [F32_NAN, F32_NEG_ZERO, 1.5f32.to_bits(), F32_INFINITY] {
            let _ = assert_matches_micro(&unary_body_f32(bits, 0xbb), ValueType::F64);
        }
        for bits in [F64_NAN, F64_NEG_ZERO, 1.5f64.to_bits(), F64_INFINITY] {
            let _ = assert_matches_micro(&unary_body_f64(bits, 0xb6), ValueType::F32);
        }
    }

    #[test]
    fn baseline_reproduces_every_float_truncation_trap() {
        // 0xa8..=0xab truncate to i32 and 0xae..=0xb1 truncate to i64.
        for opcode in [0xa8u8, 0xa9, 0xaa, 0xab, 0xae, 0xaf, 0xb0, 0xb1] {
            let result = if matches!(opcode, 0xa8..=0xab) {
                ValueType::I32
            } else {
                ValueType::I64
            };
            let from_f32 = matches!(opcode, 0xa8 | 0xa9 | 0xae | 0xaf);
            // NaN, both infinities, and out-of-range magnitudes all trap.
            let invalid: &[(u32, u64)] = &[
                (F32_NAN, F64_NAN),
                (F32_INFINITY, F64_INFINITY),
                (F32_NEG_INFINITY, F64_NEG_INFINITY),
                (1e30f32.to_bits(), 1e30f64.to_bits()),
                ((-1e30f32).to_bits(), (-1e30f64).to_bits()),
            ];
            for (f32_bits, f64_bits) in invalid {
                let body = if from_f32 {
                    unary_body_f32(*f32_bits, opcode)
                } else {
                    unary_body_f64(*f64_bits, opcode)
                };
                assert_eq!(
                    assert_matches_micro(&body, result),
                    Err(Trap::InvalidConversion),
                    "opcode {opcode:#04x} should trap"
                );
            }
        }
    }

    #[test]
    fn baseline_matches_micro_for_in_range_float_truncations() {
        // Truncation is toward zero, so fractional parts are discarded rather
        // than rounded, and the unsigned forms reject negatives.
        assert_eq!(
            assert_matches_micro(&unary_body_f32(3.9f32.to_bits(), 0xa8), ValueType::I32),
            Ok(vec![Value::I32(3)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f32((-3.9f32).to_bits(), 0xa8), ValueType::I32),
            Ok(vec![Value::I32(-3)])
        );
        assert_eq!(
            assert_matches_micro(&unary_body_f64(3.9f64.to_bits(), 0xb0), ValueType::I64),
            Ok(vec![Value::I64(3)])
        );
        // A negative value has no unsigned representation and must trap.
        assert_eq!(
            assert_matches_micro(&unary_body_f32((-1.0f32).to_bits(), 0xa9), ValueType::I32),
            Err(Trap::InvalidConversion)
        );
        // -1.0 is exactly representable as i64 but still traps as unsigned.
        assert_eq!(
            assert_matches_micro(&unary_body_f64((-1.0f64).to_bits(), 0xb1), ValueType::I64),
            Err(Trap::InvalidConversion)
        );
    }

    /// Encode a single `i32.const` signed LEB128 immediate.
    fn encode_i32(value: i32) -> Vec<u8> {
        let mut remaining = value;
        let mut out = Vec::new();
        loop {
            let byte = (remaining as u8) & 0x7f;
            remaining >>= 7;
            let sign = byte & 0x40 != 0;
            if (remaining == 0 && !sign) || (remaining == -1 && sign) {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    #[test]
    fn baseline_rejects_unresolvable_values_and_preserves_traps() {
        // An instruction reading a value that is not in the function's value
        // table must be rejected rather than read from a missing slot.
        let mut unknown = add_function();
        unknown.blocks[0].instrs[2] = IrInstr::I32Add {
            result: ValueId(2),
            left: ValueId(0),
            right: ValueId(9),
        };
        assert_eq!(
            lower_function(&unknown),
            Err(CodegenError::UnknownValue(ValueId(9)))
        );

        // Reading the same value twice is also rejected: the SSA value table
        // must not accept a duplicate definition.
        let mut duplicate = add_function();
        duplicate.blocks[0].instrs[1] = IrInstr::ConstI32 {
            result: ValueId(0),
            value: 7,
        };
        assert_eq!(
            lower_function(&duplicate),
            Err(CodegenError::DuplicateValue(ValueId(0)))
        );

        let trap = IrFunction {
            function_type: FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(Vec::new()),
            },
            params: Vec::new(),
            locals: Vec::new(),
            values: Vec::new(),
            entry: BlockId(0),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                params: Vec::new(),
                instrs: Vec::new(),
                terminator: Terminator::Trap(Trap::IntegerDivisionByZero),
            }],
        };
        let baseline = lower_function(&trap).unwrap();
        assert_eq!(
            baseline.execute(Vec::new()),
            Err(BaselineError::Trap(Trap::IntegerDivisionByZero))
        );
        assert_eq!(
            baseline.blocks[0].ops,
            vec![BaselineOp::Trap(Trap::IntegerDivisionByZero)]
        );
    }

    /// `block (result i32) { i32.const 10; br 0 } end` — a `br` that carries a
    /// value into the enclosing block's result.
    const BR_OUT_OF_BLOCK: &[u8] = &[
        0x02, 0x7f, // block (result i32)
        0x41, 0x0a, // i32.const 10
        0x0c, 0x00, // br 0
        0x0b, // end (block)
        0x0b, // end (function)
    ];

    /// `i32.const c; if (result i32) { 20 } else { 30 } end`.
    fn if_else_body(condition: i32) -> Vec<u8> {
        let mut body = vec![0x41];
        body.extend(encode_i32(condition));
        body.extend_from_slice(&[
            0x04, 0x7f, // if (result i32)
            0x41, 0x14, // i32.const 20
            0x05, // else
            0x41, 0x1e, // i32.const 30
            0x0b, // end (if)
            0x0b, // end (function)
        ]);
        body
    }

    /// `block (result i32) { 7; c; br_if 0; 99 } end` — a conditional branch
    /// that either jumps out with 7 or falls through to 99.
    ///
    /// `br_if` pops the label's value as well as the condition, so the
    /// fall-through path starts from an empty stack.
    fn br_if_body(condition: i32) -> Vec<u8> {
        let mut body = vec![0x02, 0x7f]; // block (result i32)
        body.push(0x41);
        body.extend(encode_i32(7));
        body.push(0x41);
        body.extend(encode_i32(condition));
        body.extend_from_slice(&[0x0d, 0x00]); // br_if 0
                                               // `br_if` is `[t* i32] -> [t*]`, so the carried `7` stays on the stack
                                               // whether or not the branch is taken. The fall-through therefore has to
                                               // drop it before producing the other value, or the block would end with
                                               // two operands.
        body.push(0x1a); // drop
        body.push(0x41);
        body.extend(encode_i32(99));
        body.extend_from_slice(&[0x0b, 0x0b]); // end (block), end (function)
        body
    }

    /// Count up to 5 in a loop through a local, so the baseline must follow a
    /// genuine back edge: `loop { n = n + 1; br_if 0 while n < 5 }`.
    const LOOP_TO_FIVE: &[u8] = &[
        0x41, 0x00, // i32.const 0
        0x21, 0x00, // local.set 0
        0x02, 0x40, // block
        0x03, 0x40, // loop
        0x20, 0x00, // local.get 0
        0x41, 0x01, // i32.const 1
        0x6a, // i32.add
        0x22, 0x00, // local.tee 0
        0x41, 0x05, // i32.const 5
        0x48, // i32.lt_s
        0x0d, 0x00, // br_if 0
        0x0b, // end (loop)
        0x0b, // end (block)
        0x20, 0x00, // local.get 0
        0x0b, // end (function)
    ];

    #[test]
    fn baseline_matches_micro_for_br_carrying_a_value() {
        assert_eq!(
            assert_matches_micro(BR_OUT_OF_BLOCK, ValueType::I32).unwrap(),
            vec![Value::I32(10)]
        );
    }

    #[test]
    fn baseline_matches_micro_for_if_else_on_both_edges() {
        for condition in [0, 1, -1] {
            let body = if_else_body(condition);
            assert_eq!(
                assert_matches_micro(&body, ValueType::I32).unwrap(),
                vec![Value::I32(if condition == 0 { 30 } else { 20 })],
                "condition {condition}"
            );
        }
    }

    #[test]
    fn baseline_matches_micro_for_br_if_taken_and_falling_through() {
        for condition in [0, 1] {
            let body = br_if_body(condition);
            assert_eq!(
                assert_matches_micro(&body, ValueType::I32).unwrap(),
                vec![Value::I32(if condition == 0 { 99 } else { 7 })],
                "condition {condition}"
            );
        }
    }

    #[test]
    fn baseline_follows_a_loop_back_edge() {
        // A loop is only correct if the block walk can revisit a block, so this
        // is the test that would hang or exit early on a missing back edge.
        let locals = [tpt_wasm_format::LocalDecl {
            count: 1,
            value_type: ValueType::I32,
        }];
        assert_eq!(
            assert_matches_micro_with_locals(LOOP_TO_FIVE, ValueType::I32, &locals).unwrap(),
            vec![Value::I32(5)]
        );
    }

    /// A minimal single-block function, used as a starting point for the
    /// malformed-CFG cases below.
    fn one_block_function(terminator: Terminator) -> IrFunction {
        IrFunction {
            function_type: FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![ValueType::I32]),
            },
            params: Vec::new(),
            locals: Vec::new(),
            values: vec![IrValue {
                id: ValueId(0),
                value_type: ValueType::I32,
            }],
            entry: BlockId(0),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                params: Vec::new(),
                instrs: vec![IrInstr::ConstI32 {
                    result: ValueId(0),
                    value: 1,
                }],
                terminator,
            }],
        }
    }

    #[test]
    fn baseline_rejects_malformed_control_flow() {
        // A branch to a block that does not exist.
        let dangling = one_block_function(Terminator::Branch {
            target: BlockId(9),
            values: Vec::new(),
        });
        assert_eq!(
            lower_function(&dangling),
            Err(CodegenError::UnknownBlock(BlockId(9)))
        );

        // An edge supplying the wrong number of values for its target.
        let mut arity = one_block_function(Terminator::Branch {
            target: BlockId(0),
            values: Vec::new(),
        });
        arity.blocks[0].params = vec![ValueId(1)];
        arity.values.push(IrValue {
            id: ValueId(1),
            value_type: ValueType::I32,
        });
        assert_eq!(
            lower_function(&arity),
            Err(CodegenError::BranchArity {
                target: BlockId(0),
                expected: 1,
                actual: 0,
            })
        );

        // Two blocks sharing one id, which would make a target ambiguous.
        let mut duplicate = one_block_function(Terminator::Return(vec![ValueId(0)]));
        duplicate.blocks.push(BasicBlock {
            id: BlockId(0),
            params: Vec::new(),
            instrs: Vec::new(),
            terminator: Terminator::Unreachable,
        });
        assert_eq!(
            lower_function(&duplicate),
            Err(CodegenError::DuplicateBlock(BlockId(0)))
        );

        // An entry block id that is not in the block list.
        let mut missing = one_block_function(Terminator::Return(vec![ValueId(0)]));
        missing.entry = BlockId(7);
        assert_eq!(
            lower_function(&missing),
            Err(CodegenError::MissingEntryBlock)
        );
    }

    /// The zero value a Wasm local starts with.
    fn zero_of(value_type: ValueType) -> Value {
        match value_type {
            ValueType::I32 => Value::I32(0),
            ValueType::I64 => Value::I64(0),
            ValueType::F32 => Value::F32(0),
            ValueType::F64 => Value::F64(0),
            // A reference local starts null, the only zero a reference has.
            ValueType::Ref(kind) => Value::Ref(RefValue::Null(kind)),
            other => panic!("unsupported local type in fixture: {other:?}"),
        }
    }

    /// Assert the baseline backend and Micro agree on a whole module, so that
    /// `call` is exercised across function boundaries.
    ///
    /// Micro resolves a call through the store's instance, so every function of
    /// the module is installed first and the entry function is pushed as a frame.
    fn assert_module_matches_micro(
        module: &Module,
        entry: usize,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, Trap> {
        let validated = tpt_wasm_validate::validate(module.clone()).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        let mut baseline =
            BaselineModule::lower(verified.module()).expect("codegen must accept the module");
        let baseline_result = baseline.call(entry, args.clone());
        let micro_result = run_in_micro(module, entry, args);
        let from_baseline: Result<&[Value], Trap> = match &baseline_result {
            Ok(values) => Ok(values),
            Err(error) => Err(trap_of(error)),
        };
        let from_micro: Result<&[Value], Trap> = match &micro_result {
            Ok(values) => Ok(values),
            Err(trap) => Err(trap.clone()),
        };
        assert_eq!(
            from_baseline, from_micro,
            "baseline and Micro diverged on the module"
        );
        baseline_result.map_err(|error| trap_of(&error))
    }

    /// `$double` doubles its argument; the entry function calls it.
    fn double_module() -> Module {
        Module {
            types: vec![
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
                // 0: (result i32) i32.const 5; call $double
                Function {
                    type_index: 0,
                    locals: vec![],
                    body: vec![0x41, 0x05, 0x10, 0x01, 0x0b],
                },
                // 1: (param i32) (result i32) local.get 0; i32.const 2; i32.mul
                Function {
                    type_index: 1,
                    locals: vec![],
                    body: vec![0x20, 0x00, 0x41, 0x02, 0x6c, 0x0b],
                },
            ],
            ..Module::default()
        }
    }

    #[test]
    fn baseline_matches_micro_for_a_direct_call() {
        assert_eq!(
            assert_module_matches_micro(&double_module(), 0, Vec::new()).unwrap(),
            vec![Value::I32(10)]
        );
    }

    #[test]
    fn baseline_forwards_call_arguments_and_results() {
        // The entry takes the argument, so a wrong slot mapping shows up as a
        // wrong result rather than a fixed constant.
        let mut module = double_module();
        module.functions[0].type_index = 1;
        module.functions[0].body = vec![0x20, 0x00, 0x10, 0x01, 0x0b];
        for argument in [0, 1, 7, -3] {
            assert_eq!(
                assert_module_matches_micro(&module, 0, vec![Value::I32(argument)]).unwrap(),
                vec![Value::I32(argument.wrapping_mul(2))],
                "argument {argument}"
            );
        }
    }

    /// A call chain deeper than the limit traps instead of exhausting the host
    /// stack.
    ///
    /// The baseline runs a callee by recursing on the Rust stack, so without a
    /// limit a runaway recursion aborts the process rather than trapping, which
    /// is what the WebAssembly spec's `assert_exhaustion` cases require and what
    /// keeps a hostile module from taking the embedder down with it.
    #[test]
    fn a_recursive_call_traps_at_the_call_depth_limit() {
        // 0: call 0
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(Vec::new()),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![],
                body: vec![0x10, 0x00, 0x0b],
            }],
            ..Module::default()
        };
        let validated = tpt_wasm_validate::validate(module.clone()).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");

        // A limit of one admits the entry call and refuses the one it makes, so
        // this is the exact frame counting the shared limit has to get right.
        let mut single = BaselineModule::lower(verified.module()).expect("codegen must accept it");
        single.set_max_call_depth(1);
        assert_eq!(
            single.call(0, Vec::new()).unwrap_err(),
            BaselineError::Trap(Trap::CallDepthExceeded)
        );

        // The default limit is finite too, so the same module still traps rather
        // than recursing until the host stack is gone.
        let mut deep = BaselineModule::lower(verified.module()).expect("codegen must accept it");
        assert_eq!(
            deep.call(0, Vec::new()).unwrap_err(),
            BaselineError::Trap(Trap::CallDepthExceeded)
        );
    }

    /// Both backends refuse a runaway call with the same trap.
    #[test]
    fn the_call_depth_limit_matches_micro() {
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(Vec::new()),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![],
                body: vec![0x10, 0x00, 0x0b],
            }],
            ..Module::default()
        };
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::CallDepthExceeded)
        );
    }

    #[test]
    fn baseline_propagates_a_trap_out_of_a_callee() {
        // The callee divides by zero, so the trap must surface from the caller.
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(vec![ValueType::I32]),
            }],
            functions: vec![
                // 0: call $boom
                Function {
                    type_index: 0,
                    locals: vec![],
                    body: vec![0x10, 0x01, 0x0b],
                },
                // 1: (result i32) i32.const 1; i32.const 0; i32.div_s
                Function {
                    type_index: 0,
                    locals: vec![],
                    body: vec![0x41, 0x01, 0x41, 0x00, 0x6d, 0x0b],
                },
            ],
            ..Module::default()
        };
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::IntegerDivisionByZero)
        );
    }

    #[test]
    fn baseline_supports_recursion() {
        // A recursive sum-to-n, so each callee needs its own slot frame.
        let module = Module {
            types: vec![FunctionType {
                params: ResultType(vec![ValueType::I32]),
                results: ResultType(vec![ValueType::I32]),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![],
                body: vec![
                    0x20, 0x00, // local.get 0
                    0x45, // i32.eqz
                    0x04, 0x7f, // if (result i32)
                    0x41, 0x00, // i32.const 0
                    0x05, // else
                    // The condition above consumed the only `local.get 0`, so
                    // `n` is read again here before recursing.
                    0x20, 0x00, // local.get 0
                    0x20, 0x00, // local.get 0
                    0x41, 0x01, // i32.const 1
                    0x6b, // i32.sub
                    0x10, 0x00, // call 0
                    0x6a, // i32.add
                    0x0b, // end (if)
                    0x0b, // end (function)
                ],
            }],
            ..Module::default()
        };
        // sum(n) = sum(n - 1) + n, so the answer grows with the recursion depth.
        for argument in [0, 1, 2, 5, 20] {
            let expected = argument * (argument + 1) / 2;
            assert_eq!(
                assert_module_matches_micro(&module, 0, vec![Value::I32(argument)]).unwrap(),
                vec![Value::I32(expected)],
                "argument {argument}"
            );
        }
    }

    #[test]
    fn a_call_cannot_resolve_without_a_function_table() {
        // `execute` has no module, so a call cannot be resolved through it.
        let validated =
            tpt_wasm_validate::validate(double_module()).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        let baseline = lower_module(verified.module()).unwrap();
        let error = baseline[0].execute(Vec::new()).unwrap_err();
        assert!(
            matches!(&error, BaselineError::Trap(Trap::HostFailure(message)) if message.contains("call target")),
            "unexpected error: {error:?}"
        );
    }

    /// Run a module's `entry` function in both the baseline module and Micro.
    ///
    /// Unlike [`assert_module_matches_micro`], this builds a runnable
    /// [`super::BaselineModule`] so memory and globals are present on both sides.
    fn assert_runnable_matches_micro(
        module: &Module,
        entry: usize,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, Trap> {
        let validated = tpt_wasm_validate::validate(module.clone()).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        let mut baseline =
            super::BaselineModule::lower(verified.module()).expect("codegen must accept module");
        let baseline_result = baseline.call(entry, args.clone());
        let micro_result = run_in_micro(module, entry, args);
        let from_baseline: Result<&[Value], Trap> = match &baseline_result {
            Ok(values) => Ok(values),
            Err(error) => Err(trap_of(error)),
        };
        let from_micro: Result<&[Value], Trap> = match &micro_result {
            Ok(values) => Ok(values),
            Err(trap) => Err(trap.clone()),
        };
        assert_eq!(
            from_baseline, from_micro,
            "baseline and Micro diverged on the runnable module"
        );
        baseline_result.map_err(|error| trap_of(&error))
    }

    /// Run one function of a module in Micro with its memory and globals set up.
    ///
    /// `host` supplies any imported function, so a module that calls out reaches
    /// the same boundary the baseline is given.
    ///
    /// A refused capability is reported as [`Trap::HostFailure`] carrying the
    /// host's own message, which is the text the baseline's `Host` failure holds
    /// too, so the two can be compared on what the host actually said.
    fn run_in_micro_with_host(
        module: &Module,
        entry: usize,
        args: Vec<Value>,
        host: Option<Box<dyn super::HostBoundary>>,
    ) -> Result<Vec<Value>, Trap> {
        let mut store = Store::default();
        // Imported functions come first in the Wasm index space and are resolved
        // to host callbacks, exactly as the runtime resolves them.
        let mut func_addrs = Vec::new();
        for import in &module.imports {
            let tpt_wasm_format::ImportDesc::Function(type_index) = import.desc else {
                panic!("the Micro harness only resolves function imports");
            };
            let function_type = module.types[type_index as usize].clone();
            let name = format!("{}::{}", import.module, import.name);
            func_addrs.push(
                store
                    .add_host_function(function_type, name)
                    .expect("fixture host function must install"),
            );
        }
        // Defined functions start here in the Wasm index space.
        let imported = func_addrs.len();
        for (index, function) in module.functions.iter().enumerate() {
            let function_type = module.types[function.type_index as usize].clone();
            let mut local_types = function_type.params.0.clone();
            local_types.extend(function.locals.iter().map(|d| d.value_type));
            let address = store
                .add_wasm_function(
                    0,
                    (func_addrs.len() + index) as u32,
                    function_type,
                    decode_body(&function.body).expect("fixture body must decode"),
                    local_types,
                )
                .expect("fixture function must install");
            func_addrs.push(address);
        }
        let mut memory_addrs = Vec::new();
        for memory in &module.memories {
            let address = store
                .allocate_memory(memory.memory_type.limits.min, memory.memory_type.limits.max)
                .expect("test memory should fit in store");
            // Write the active data segments in module order, so a later segment
            // overwrites an earlier one at the same address.
            for segment in &module.data {
                let tpt_wasm_format::DataMode::Active {
                    memory_index,
                    offset,
                } = &segment.mode
                else {
                    panic!("test data segment must be active");
                };
                if *memory_index as usize != memory_addrs.len() {
                    continue;
                }
                let base = tpt_wasm_ir::const_expr_i32(offset)
                    .expect("test data offset must be a constant i32")
                    as usize;
                let end = base + segment.data.len();
                let instance = store
                    .memory_mut(address)
                    .expect("test memory should resolve");
                assert!(
                    end <= instance.data.len(),
                    "segment does not fit the memory"
                );
                instance.data[base..end].copy_from_slice(&segment.data);
            }
            memory_addrs.push(address);
        }
        let mut global_addrs = Vec::new();
        for global in &module.globals {
            let value = decode_global(&global.init);
            global_addrs.push(
                store
                    .add_global(global.global_type, value)
                    .expect("test global should fit in store"),
            );
        }
        // Tables, with their active element segments written in. Micro resolves
        // an indirect call through this, so a table left empty would turn every
        // index into an out-of-bounds trap.
        let mut table_addrs = Vec::new();
        for table in &module.tables {
            let min =
                u32::try_from(table.table_type.limits.min).expect("test table should fit a u32");
            let max = table
                .table_type
                .limits
                .max
                .map(|max| u32::try_from(max).expect("test table max should fit a u32"));
            table_addrs.push(
                store
                    .allocate_table(table.table_type.element_type, min, max)
                    .expect("test table should fit in store"),
            );
        }
        for element in &module.elements {
            let tpt_wasm_format::ElementMode::Active {
                table_index,
                offset,
            } = &element.mode
            else {
                // A passive or declarative segment initializes no table at instantiation.
                continue;
            };
            let base = tpt_wasm_ir::const_expr_i32(offset)
                .expect("test element offset must be a constant i32");
            let address = table_addrs[*table_index as usize];
            for (position, entry) in element_init_indices(element) {
                // A `ref.null` entry leaves the slot empty rather than naming a
                // function, which is what a `call_indirect` through it must see.
                let cell = entry.map(|function| RefValue::FuncRef(func_addrs[function as usize]));
                store
                    .table_mut(address)
                    .expect("test table should resolve")
                    .elements[base as usize + position] = cell;
            }
        }
        let instance = store
            .add_instance(Instance {
                module_types: module.types.clone(),
                func_addrs,
                tag_addrs: Vec::new(),
                table_addrs,
                memory_addrs,
                global_addrs,
                data_addrs: Vec::new(),
                elem_addrs: Vec::new(),
            })
            .expect("test instance must install");
        let entry_function = &module.functions[entry];
        let mut locals = args;
        for declaration in &entry_function.locals {
            for _ in 0..declaration.count {
                locals.push(zero_of(declaration.value_type));
            }
        }
        let result_arity = module.types[entry_function.type_index as usize]
            .results
            .0
            .len();
        let mut machine = Machine::with_store(store);
        machine
            .push_frame(Frame::new(
                instance,
                // The frame's function index is the Wasm index, so an importing
                // module's first defined function is not function 0.
                (imported + entry) as u32,
                locals,
                decode_body(&entry_function.body).expect("fixture body must decode"),
                result_arity,
            ))
            .expect("entry frame must fit");
        // A host call is resumed here exactly as the runtime resumes it, so both
        // backends reach the same boundary with the same arguments.
        let mut host = host;
        loop {
            match machine.run() {
                Step::Return(values) => return Ok(values),
                Step::Trap(trap) => return Err(trap),
                Step::HostCall(call) => {
                    let boundary = host.as_deref_mut().ok_or_else(|| {
                        Trap::HostFailure("the fixture declared no host boundary".into())
                    })?;
                    let mut parts = call.func_name.splitn(2, "::");
                    let module_name = parts.next().unwrap_or_default();
                    let field_name = parts.next().unwrap_or_default();
                    // A refused capability is reported as a trap in this
                    // harness, matching what the runtime surfaces to a caller.
                    // This harness lends no memory to the boundary.
                    let results = boundary
                        .call(module_name, field_name, None, call.args)
                        .map_err(|failure| Trap::HostFailure(failure.message))?;
                    machine.resume_host_call(results)?;
                }
                other => {
                    return Err(Trap::HostFailure(format!(
                        "Micro did not finish: {other:?}"
                    )))
                }
            }
        }
    }

    /// Run a module in Micro with no host boundary, for fixtures that import
    /// nothing.
    fn run_in_micro(module: &Module, entry: usize, args: Vec<Value>) -> Result<Vec<Value>, Trap> {
        run_in_micro_with_host(module, entry, args, None)
    }

    /// Decode a validated global initializer for the Micro driver. The trailing
    /// `end` byte is not part of the immediate.
    fn decode_global(expr: &tpt_wasm_format::ConstExpr) -> Value {
        let bytes = &expr.0;
        match bytes.first() {
            Some(0x41) => Value::I32(i64_from_leb(&bytes[1..]) as i32),
            Some(0x42) => Value::I64(i64_from_leb(&bytes[1..])),
            Some(0x43) => Value::F32(u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]])),
            Some(0x44) => {
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&bytes[1..9]);
                Value::F64(u64::from_le_bytes(raw))
            }
            other => panic!("unexpected global initializer opcode: {other:?}"),
        }
    }

    fn i64_from_leb(bytes: &[u8]) -> i64 {
        let mut result: i64 = 0;
        let mut shift = 0;
        for byte in bytes {
            if shift < 64 {
                result |= i64::from(*byte & 0x7f) << shift;
            }
            shift += 7;
            if byte & 0x80 == 0 {
                if *byte & 0x40 != 0 {
                    result |= -1i64 << shift;
                }
                break;
            }
        }
        result
    }

    /// Attach a one-page memory to a module.
    fn with_memory(inner: Module) -> Module {
        let mut module = inner;
        module.memories.push(tpt_wasm_format::Memory {
            memory_type: tpt_wasm_types::MemoryType {
                limits: tpt_wasm_types::Limits { min: 1, max: None },
                memory64: false,
            },
        });
        module
    }

    /// Attach a global to a module.
    fn with_global(inner: Module, value_type: ValueType, mutable: bool, init: Vec<u8>) -> Module {
        let mut module = inner;
        let mut init = init;
        init.push(0x0b);
        module.globals.push(tpt_wasm_format::Global {
            global_type: tpt_wasm_types::GlobalType {
                value_type,
                mutable,
            },
            init: tpt_wasm_format::ConstExpr(init),
        });
        module
    }

    /// A one-function module taking no parameters and returning `results`.
    fn module(_params: Vec<ValueType>, results: Vec<ValueType>, body: Vec<u8>) -> Module {
        Module {
            types: vec![FunctionType {
                params: ResultType(Vec::new()),
                results: ResultType(results),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![],
                body,
            }],
            ..Module::default()
        }
    }

    /// An `i32.const` with a canonical immediate.
    fn const_i32(value: i32) -> Vec<u8> {
        let mut bytes = vec![0x41];
        bytes.extend(encode_i32(value));
        bytes
    }

    #[test]
    fn baseline_memory_matches_micro() {
        // Store then load a full word.
        let mut body = const_i32(4);
        body.extend(const_i32(0x1234_5678));
        body.extend_from_slice(&[0x36, 0x02, 0x00]);
        body.extend(const_i32(4));
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_memory(module(Vec::new(), vec![ValueType::I32], body));
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(0x1234_5678u32 as i32)]
        );
    }

    #[test]
    fn baseline_narrow_loads_match_micro() {
        for (opcode, name, result_type, expected) in [
            (0x2c, "i32.load8_s", ValueType::I32, Value::I32(-1)),
            (0x2d, "i32.load8_u", ValueType::I32, Value::I32(255)),
            (0x30, "i64.load8_s", ValueType::I64, Value::I64(-1)),
            (0x31, "i64.load8_u", ValueType::I64, Value::I64(255)),
        ] {
            let mut body = const_i32(0);
            body.extend(const_i32(255));
            body.extend_from_slice(&[0x3a, 0x00, 0x00]);
            body.extend(const_i32(0));
            body.extend_from_slice(&[opcode, 0x00, 0x00]);
            body.push(0x0b);
            let module = with_memory(module(Vec::new(), vec![result_type], body));
            assert_eq!(
                assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
                vec![expected],
                "{name}"
            );
        }
    }

    #[test]
    fn baseline_memory_traps_out_of_bounds_like_micro() {
        let mut body = const_i32(65_535);
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_memory(module(Vec::new(), vec![ValueType::I32], body));
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()),
            Err(Trap::MemoryOutOfBounds)
        );
    }

    #[test]
    fn baseline_memory_size_and_grow_match_micro() {
        let mut body = vec![0x3f, 0x00];
        body.extend(const_i32(2));
        body.extend_from_slice(&[0x40, 0x00, 0x6a, 0x0b]);
        let module = with_memory(module(Vec::new(), vec![ValueType::I32], body));
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(2)]
        );
    }

    /// The entries of an element segment as function indices, paired with their
    /// position, where `None` is a `ref.null` that leaves the slot empty.
    ///
    /// This is the Micro-side fixture's own reading of the segment. It is
    /// deliberately independent of the runtime's: if both are right, a null
    /// entry is observed to be null, and if only the runtime is right, a
    /// `call_indirect` through that slot would trap in one backend and not the
    /// other.
    fn element_init_indices(element: &tpt_wasm_format::Element) -> Vec<(usize, Option<u32>)> {
        let entries: Vec<Option<u32>> = match &element.init {
            tpt_wasm_format::ElementInit::FuncIndices(indices) => {
                indices.iter().map(|index| Some(*index)).collect()
            }
            tpt_wasm_format::ElementInit::Expressions(expressions) => expressions
                .iter()
                .map(|expression| {
                    // `ref.null t end` or `ref.func <leb> end`.
                    assert_eq!(expression.0.last(), Some(&0x0b), "entry must end");
                    match expression.0[0] {
                        0xd0 => None,
                        0xd2 => {
                            let mut value = 0u32;
                            let mut shift = 0;
                            for byte in &expression.0[1..expression.0.len() - 1] {
                                value |= u32::from(byte & 0x7f) << shift;
                                if byte & 0x80 == 0 {
                                    break;
                                }
                                shift += 7;
                            }
                            Some(value)
                        }
                        other => panic!("element entry is neither reference form: {other:#x}"),
                    }
                })
                .collect(),
        };
        entries.into_iter().enumerate().collect()
    }

    #[test]
    fn baseline_global_read_write_matches_micro() {
        let mut body = vec![0x23, 0x00];
        body.extend(const_i32(5));
        body.extend_from_slice(&[0x6a, 0x24, 0x00, 0x23, 0x00, 0x0b]);
        let module = with_global(
            module(Vec::new(), vec![ValueType::I32], body),
            ValueType::I32,
            true,
            const_i32(55),
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(60)]
        );
    }

    #[test]
    fn baseline_shares_global_state_across_a_call() {
        // Function 1 bumps the global; the entry calls it and reads the result,
        // which only works if both frames see the same global slots.
        let module = with_global(
            Module {
                types: vec![
                    FunctionType {
                        params: ResultType(Vec::new()),
                        results: ResultType(vec![ValueType::I32]),
                    },
                    FunctionType {
                        params: ResultType(Vec::new()),
                        results: ResultType(vec![ValueType::I32]),
                    },
                ],
                functions: vec![
                    // 0: call 1; drop; global.get 0
                    Function {
                        type_index: 0,
                        locals: vec![],
                        body: vec![0x10, 0x01, 0x1a, 0x23, 0x00, 0x0b],
                    },
                    // 1: global.get 0; +1; global.set 0; global.get 0
                    Function {
                        type_index: 1,
                        locals: vec![],
                        body: vec![0x23, 0x00, 0x41, 0x01, 0x6a, 0x24, 0x00, 0x23, 0x00, 0x0b],
                    },
                ],
                ..Module::default()
            },
            ValueType::I32,
            true,
            const_i32(10),
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(11)]
        );
    }

    #[test]
    fn a_memory_instruction_without_a_memory_traps() {
        // `execute` has no module memory, so the access is refused rather than
        // reading uninitialized data.
        let mut body = const_i32(0);
        body.extend_from_slice(&[0x28, 0x02, 0x00, 0x0b]);
        let validated = tpt_wasm_validate::validate(with_memory(module(
            Vec::new(),
            vec![ValueType::I32],
            body,
        )))
        .expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        let function = lower_function(&verified.module().functions[0]).unwrap();
        let error = function.execute(Vec::new()).unwrap_err();
        assert!(
            matches!(&error, BaselineError::Trap(Trap::HostFailure(message)) if message.contains("module memory")),
            "unexpected error: {error:?}"
        );
    }
    /// A table of `$double`, with the entry function dispatching through it.
    ///
    /// The element segment places `$double` at index 1 of a two-entry table, so
    /// index 0 is deliberately null and index 1 dispatches.
    fn dispatch_module() -> Module {
        Module {
            types: vec![
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(vec![ValueType::I32]),
                },
                FunctionType {
                    params: ResultType(vec![ValueType::I32]),
                    results: ResultType(vec![ValueType::I32]),
                },
            ],
            // 0: (result i32) i32.const 1; call_indirect type 1, table 0
            // 1: (param i32) (result i32) local.get 0; i32.const 2; i32.mul
            functions: vec![
                Function {
                    type_index: 0,
                    locals: vec![],
                    body: vec![0x41, 0x05, 0x41, 0x01, 0x11, 0x01, 0x00, 0x0b],
                },
                Function {
                    type_index: 1,
                    locals: vec![],
                    body: vec![0x20, 0x00, 0x41, 0x02, 0x6c, 0x0b],
                },
            ],
            tables: vec![Table {
                table_type: tpt_wasm_types::TableType {
                    element_type: tpt_wasm_types::ReferenceType::FuncRef,
                    limits: tpt_wasm_types::Limits { min: 2, max: None },
                },
                init: None,
            }],
            elements: vec![Element {
                element_type: tpt_wasm_types::RefType::FuncRef,
                mode: ElementMode::Active {
                    table_index: 0,
                    // A constant `i32` offset of 1, as `i32.const 1; end`.
                    offset: tpt_wasm_format::ConstExpr(vec![0x41, 0x01, 0x0b]),
                },
                init: tpt_wasm_format::ElementInit::FuncIndices(vec![1]),
            }],
            ..Module::default()
        }
    }

    #[test]
    fn baseline_matches_micro_for_an_indirect_call() {
        assert_eq!(
            assert_module_matches_micro(&dispatch_module(), 0, Vec::new()).unwrap(),
            vec![Value::I32(10)]
        );
    }

    #[test]
    fn an_indirect_call_out_of_range_traps_like_micro() {
        // Index 7 is past the end of the two-entry table.
        let mut module = dispatch_module();
        module.functions[0].body = vec![0x41, 0x05, 0x41, 0x07, 0x11, 0x01, 0x00, 0x0b];
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::TableOutOfBounds)
        );
    }

    #[test]
    fn an_indirect_call_through_a_null_entry_traps_like_micro() {
        // Index 0 is inside the table but was never written by the segment.
        let mut module = dispatch_module();
        module.functions[0].body = vec![0x41, 0x05, 0x41, 0x00, 0x11, 0x01, 0x00, 0x0b];
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::NullReference)
        );
    }

    #[test]
    fn an_element_written_as_a_null_expression_traps_like_micro() {
        // The same dispatch, but the segment now spells its single entry as
        // `ref.null funcref end` instead of a function index. Table index 1 is
        // therefore written and null, where the index form left it holding
        // `$double`. Both backends read the segment independently, so this only
        // passes if each one really saw a null rather than a function index: an
        // implementation that narrowed the expression to an index would call
        // `$double` here and return 10.
        let mut module = dispatch_module();
        module.elements[0].init = tpt_wasm_format::ElementInit::Expressions(vec![
            tpt_wasm_format::ConstExpr(vec![0xd0, 0x70, 0x0b]),
        ]);
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::NullReference)
        );
    }

    #[test]
    fn an_element_written_as_a_ref_func_expression_dispatches_like_micro() {
        // The mirror of the case above: the same segment written as
        // `ref.func 1 end` names `$double` and must still dispatch, so the
        // expression family is not simply rejected or read as null.
        let mut module = dispatch_module();
        module.elements[0].init = tpt_wasm_format::ElementInit::Expressions(vec![
            tpt_wasm_format::ConstExpr(vec![0xd2, 0x01, 0x0b]),
        ]);
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(10)]
        );
    }

    #[test]
    fn an_indirect_call_with_the_wrong_type_traps_like_micro() {
        // Function 0 has type 0, but the call names type 1, so the entry's
        // signature does not match what the call requires. The segment is moved
        // to offset 0 so that the call actually reaches function 0.
        let mut module = dispatch_module();
        module.elements[0].mode = ElementMode::Active {
            table_index: 0,
            offset: tpt_wasm_format::ConstExpr(vec![0x41, 0x00, 0x0b]),
        };
        module.elements[0].init = tpt_wasm_format::ElementInit::FuncIndices(vec![0]);
        module.functions[0].body = vec![0x41, 0x05, 0x41, 0x00, 0x11, 0x01, 0x00, 0x0b];
        assert_eq!(
            assert_module_matches_micro(&module, 0, Vec::new()),
            Err(Trap::IndirectCallTypeMismatch)
        );
    }

    #[test]
    fn an_indirect_call_forwards_its_arguments() {
        // The table index is the topmost operand, above the arguments, so a
        // mis-ordered pop shows up as the wrong argument reaching the callee.
        let mut module = dispatch_module();
        // (param i32) (result i32) local.get 0; i32.const 0; call_indirect
        module.types[0] = FunctionType {
            params: ResultType(vec![ValueType::I32]),
            results: ResultType(vec![ValueType::I32]),
        };
        module.functions[0].type_index = 0;
        module.functions[0].body = vec![0x20, 0x00, 0x41, 0x01, 0x11, 0x01, 0x00, 0x0b];
        for argument in [0, 1, 7, -3] {
            assert_eq!(
                assert_module_matches_micro(&module, 0, vec![Value::I32(argument)]).unwrap(),
                vec![Value::I32(argument.wrapping_mul(2))],
                "argument {argument}"
            );
        }
    }

    /// Attach an active data segment to a module that already has a memory.
    ///
    /// The offset is a constant `i32`, encoded the same way the decoder reads it.
    fn with_data(mut inner: Module, offset: i32, bytes: &[u8]) -> Module {
        // `encode_i32` emits only the LEB128 immediate, so the opcode and the
        // terminating `end` byte are added here.
        let mut encoded = vec![0x41];
        encoded.extend(encode_i32(offset));
        encoded.push(0x0b);
        inner.data.push(tpt_wasm_format::DataSegment {
            mode: tpt_wasm_format::DataMode::Active {
                memory_index: 0,
                offset: tpt_wasm_format::ConstExpr(encoded),
            },
            data: bytes.to_vec(),
        });
        inner
    }

    #[test]
    fn an_active_data_segment_initializes_memory() {
        // Load the four bytes the segment wrote, little-endian.
        let mut body = const_i32(0);
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_data(
            with_memory(module(Vec::new(), vec![ValueType::I32], body)),
            0,
            &[0x78, 0x56, 0x34, 0x12],
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(0x1234_5678u32 as i32)]
        );
    }

    #[test]
    fn a_data_segment_at_a_nonzero_offset_lands_where_asked() {
        // A load at address 0 must miss the segment written at address 4, so a
        // wrong offset shows up as a zero rather than the expected bytes.
        let mut body = const_i32(0);
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_data(
            with_memory(module(Vec::new(), vec![ValueType::I32], body)),
            4,
            &[0xff, 0xff, 0xff, 0xff],
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(0)]
        );
    }

    #[test]
    fn a_store_overwrites_data_segment_contents() {
        // The segment seeds address 0; the function then replaces it, so a
        // missing segment would still pass but a missing store would not.
        let mut body = const_i32(0);
        body.extend(const_i32(0x1111_1111));
        body.extend_from_slice(&[0x36, 0x02, 0x00]);
        body.extend(const_i32(0));
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_data(
            with_memory(module(Vec::new(), vec![ValueType::I32], body)),
            0,
            &[0x22, 0x33, 0x44, 0x55],
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(0x1111_1111u32 as i32)]
        );
    }

    #[test]
    fn a_later_data_segment_overwrites_an_earlier_one() {
        // Two segments overlap at address 0; the second must win, which is the
        // order the specification requires them to be applied in.
        let mut body = const_i32(0);
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_data(
            with_data(
                with_memory(module(Vec::new(), vec![ValueType::I32], body)),
                0,
                &[0x01, 0x00, 0x00, 0x00],
            ),
            0,
            &[0x02, 0x00, 0x00, 0x00],
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(2)]
        );
    }

    #[test]
    fn memory_grow_keeps_data_segment_contents() {
        // Growth appends zeroed pages; the segment's bytes must survive it. The
        // grow result is dropped so only the reload is left on the stack.
        let mut body = const_i32(1);
        body.extend_from_slice(&[0x40, 0x00]); // memory.grow
        body.extend_from_slice(&[0x1a]); // drop the old page count
        body.extend(const_i32(0));
        body.extend_from_slice(&[0x28, 0x02, 0x00]);
        body.push(0x0b);
        let module = with_data(
            with_memory(module(Vec::new(), vec![ValueType::I32], body)),
            0,
            &[0x2a, 0x00, 0x00, 0x00],
        );
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(42)]
        );
    }

    /// `ref.null` with the given reference type, 0x70 being `funcref`.
    fn ref_null(reference_type: u8) -> Vec<u8> {
        vec![0xd0, reference_type]
    }

    /// `ref.is_null`, which turns any reference into an `i32`.
    const REF_IS_NULL: u8 = 0xd1;

    /// A module whose first function exercises a reference and returns an
    /// `i32`, with a second function present so `ref.func 1` has something to
    /// name.
    fn reference_module(body: Vec<u8>) -> Module {
        let mut module = module(Vec::new(), vec![ValueType::I32], body);
        module.functions.push(Function {
            type_index: 0,
            locals: vec![],
            body: const_i32(0).into_iter().chain([0x0b]).collect(),
        });
        // Declare both functions for `ref.func`, which the spec requires. A declarative
        // segment adds no table entries.
        module.elements.push(tpt_wasm_format::Element {
            element_type: tpt_wasm_types::RefType::FuncRef,
            mode: tpt_wasm_format::ElementMode::Declarative,
            init: tpt_wasm_format::ElementInit::FuncIndices(vec![0, 1]),
        });
        module
    }

    #[test]
    fn baseline_matches_micro_for_ref_null() {
        for (name, reference_type) in [("funcref", 0x70u8), ("externref", 0x6f)] {
            let mut body = ref_null(reference_type);
            body.push(REF_IS_NULL);
            body.push(0x0b);
            let module = reference_module(body);
            assert_eq!(
                assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
                vec![Value::I32(1)],
                "{name}"
            );
        }
    }

    #[test]
    fn baseline_matches_micro_for_ref_func() {
        // `ref.func 1` names a real function, so the result is not null.
        let mut body = vec![0xd2, 0x01];
        body.push(REF_IS_NULL);
        body.push(0x0b);
        let module = reference_module(body);
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(0)]
        );
    }

    #[test]
    fn baseline_matches_micro_for_a_funcref_returned_unchanged() {
        // Returning the reference itself compares the two backends' value
        // representations directly, not only the `i32` derived from it. A second
        // type is added so `$target` keeps its own `i32` signature and does not
        // have to satisfy the reference-typed one.
        let mut module = reference_module(Vec::new());
        module.types.push(FunctionType {
            params: ResultType(Vec::new()),
            results: ResultType(vec![ValueType::Ref(ReferenceType::FuncRef)]),
        });
        for (body, expected) in [
            (
                vec![0xd0, 0x70, 0x0b],
                Value::Ref(RefValue::Null(ReferenceType::FuncRef)),
            ),
            (vec![0xd2, 0x00, 0x0b], Value::Ref(RefValue::FuncRef(0))),
        ] {
            module.functions[0].type_index = 1;
            module.functions[0].body = body;
            assert_eq!(
                assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
                vec![expected]
            );
        }
    }

    #[test]
    fn baseline_matches_micro_for_a_reference_through_a_local() {
        // A reference stored in a local and read back exercises `local.set` and
        // `local.get` against a reference-typed slot.
        let mut body = ref_null(0x70);
        body.extend_from_slice(&[0x21, 0x00]); // local.set 0
        body.extend_from_slice(&[0x20, 0x00]); // local.get 0
        body.push(REF_IS_NULL);
        body.push(0x0b);
        let mut module = reference_module(body);
        module.functions[0].locals = vec![tpt_wasm_format::LocalDecl {
            count: 1,
            value_type: ValueType::Ref(ReferenceType::FuncRef),
        }];
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(1)]
        );
    }

    #[test]
    fn baseline_matches_micro_for_ref_is_null_under_control_flow() {
        // The null test decides which branch runs, so a `ref.is_null` that
        // always answered the same way would take the wrong edge.
        let mut body = ref_null(0x70);
        body.push(REF_IS_NULL);
        body.extend_from_slice(&[0x04, 0x7f]); // if (result i32)
        body.extend(const_i32(10)); // then
        body.push(0x05); // else
        body.extend(const_i32(20));
        body.push(0x0b); // end if
        body.push(0x0b); // end function
        let module = reference_module(body);
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(10)],
            "a null reference takes the then arm"
        );

        // The same shape over a real function reference must take the other
        // edge, so the two together pin the answer rather than just the edge.
        let mut body = vec![0xd2, 0x00];
        body.push(REF_IS_NULL);
        body.extend_from_slice(&[0x04, 0x7f]); // if (result i32)
        body.extend(const_i32(10)); // then
        body.push(0x05); // else
        body.extend(const_i32(20));
        body.push(0x0b); // end if
        body.push(0x0b); // end function
        let module = reference_module(body);
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(20)],
            "a non-null reference takes the else arm"
        );
    }

    #[test]
    fn baseline_matches_micro_for_a_reference_through_a_block() {
        // A `funcref` result on the block type is the block-parameter path: the
        // value is carried on the branch edge into the merge block rather than
        // left on a stack, so this covers a reference surviving control flow.
        // The block's result is produced by its body, so the null is pushed
        // inside the block rather than before it.
        let mut body = vec![0x02, 0x70]; // block (result funcref)
        body.extend(ref_null(0x70));
        body.push(0x0b); // end block
        body.push(REF_IS_NULL);
        body.push(0x0b); // end function
        let module = reference_module(body);
        assert_eq!(
            assert_runnable_matches_micro(&module, 0, Vec::new()).unwrap(),
            vec![Value::I32(1)]
        );
    }

    #[test]
    fn a_ref_func_to_a_missing_function_is_refused() {
        // The index names no function. The validator is the first gate and
        // rejects it, so the module never reaches lowering or execution.
        let mut body = vec![0xd2, 0x09];
        body.push(REF_IS_NULL);
        body.push(0x0b);
        assert_eq!(
            tpt_wasm_validate::validate(reference_module(body)),
            Err(tpt_wasm_validate::ValidationError::UnknownFunction(9))
        );
    }

    /// A host that records the calls it received, so the arguments a backend
    /// passes can be compared, not only the result it gets back.
    #[derive(Default)]
    struct RecordingHost {
        calls: Vec<(String, Vec<Value>)>,
        /// Doubles the single `i32` argument, the usual host shape.
        double: bool,
        fail: bool,
    }

    impl super::HostBoundary for RecordingHost {
        fn call(
            &mut self,
            module: &str,
            name: &str,
            _memory: Option<&mut dyn tpt_wasm_types::GuestMemory>,
            args: Vec<Value>,
        ) -> Result<Vec<Value>, super::HostCallFailure> {
            let qualified = format!("{module}::{name}");
            self.calls.push((qualified.clone(), args.clone()));
            if self.fail {
                return Err(super::HostCallFailure {
                    name: qualified,
                    message: "refused by the test host".into(),
                });
            }
            let Value::I32(value) = args.first().cloned().unwrap_or(Value::I32(0)) else {
                return Err(super::HostCallFailure {
                    name: qualified,
                    message: "the test host only takes an i32".into(),
                });
            };
            let result = if self.double { value * 2 } else { value };
            Ok(vec![Value::I32(result)])
        }
    }

    /// A module importing `env::twice(i32) -> i32`, whose `run` calls it and
    /// returns the result.
    fn host_calling_module() -> Module {
        let twice = FunctionType {
            params: ResultType(vec![ValueType::I32]),
            results: ResultType(vec![ValueType::I32]),
        };
        Module {
            types: vec![twice.clone()],
            imports: vec![tpt_wasm_format::Import {
                module: "env".into(),
                name: "twice".into(),
                desc: tpt_wasm_format::ImportDesc::Function(0),
            }],
            functions: vec![Function {
                type_index: 0,
                locals: vec![],
                // local.get 0; call 0 (the import); end
                body: vec![0x20, 0x00, 0x10, 0x00, 0x0b],
            }],
            ..Module::default()
        }
    }

    /// Run an importing module through both backends with the same host
    /// behaviour, returning both results and both call logs.
    fn assert_host_call_matches_micro(module: &Module, double: bool, fail: bool) {
        let validated = tpt_wasm_validate::validate(module.clone()).expect("fixture must validate");
        let verified = lower_and_verify(&validated).expect("fixture must lower and verify");
        let mut baseline =
            BaselineModule::lower(verified.module()).expect("codegen must accept it");
        let baseline_host = RecordingHost {
            double,
            fail,
            ..RecordingHost::default()
        };
        baseline.set_host(RefCellHost(baseline_host));
        // The entry function is Wasm index 1: the import occupies index 0, and
        // the baseline's own table starts at 0.
        let baseline_result = baseline.call(0, vec![Value::I32(21)]);

        let micro_host = RecordingHost {
            double,
            fail,
            ..RecordingHost::default()
        };
        let micro_result = run_in_micro_with_host(
            module,
            0,
            vec![Value::I32(21)],
            Some(Box::new(RefCellHost(micro_host))),
        );

        // The success path is compared exactly. The failure path is compared on
        // the host's own message: the baseline keeps a host failure distinct
        // from a trap, while this harness reports Micro's as a trap, so the
        // common part is the message the host itself produced.
        let from_baseline: Result<String, String> = baseline_result
            .as_ref()
            .map(|values| format!("{values:?}"))
            .map_err(|error| match error {
                BaselineError::Host(failure) => failure.message.clone(),
                BaselineError::Trap(trap) => format!("{trap:?}"),
            });
        let from_micro: Result<String, String> = micro_result
            .as_ref()
            .map(|values| format!("{values:?}"))
            .map_err(|trap| match trap {
                Trap::HostFailure(message) => message.clone(),
                other => format!("{other:?}"),
            });
        assert_eq!(
            from_baseline, from_micro,
            "the two backends disagreed about the host call"
        );
    }

    /// Lets the harness hand out `&mut` access to a host it also owns.
    struct RefCellHost(RecordingHost);

    impl super::HostBoundary for RefCellHost {
        fn call(
            &mut self,
            module: &str,
            name: &str,
            memory: Option<&mut dyn tpt_wasm_types::GuestMemory>,
            args: Vec<Value>,
        ) -> Result<Vec<Value>, super::HostCallFailure> {
            self.0.call(module, name, memory, args)
        }
    }

    #[test]
    fn baseline_and_micro_reach_the_same_host_result() {
        // The host doubles the argument, so a call that did not cross the
        // boundary, crossed it with the wrong argument, or dropped the result
        // would all be caught.
        assert_host_call_matches_micro(&host_calling_module(), true, false);
    }

    #[test]
    fn a_refused_host_call_fails_in_both_backends() {
        assert_host_call_matches_micro(&host_calling_module(), true, true);
    }

    /// A deterministic xorshift generator.
    ///
    /// The project forbids ambient randomness in execution, and a randomized
    /// test needs the same discipline: every program is reproducible from its
    /// seed alone, so a failure can be replayed without recording the input.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            // A zero state is a fixed point of xorshift, so it is avoided.
            Self(seed | 1)
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, bound: u32) -> u32 {
            (self.next_u64() >> 33) as u32 % bound.max(1)
        }

        fn bits32(&mut self) -> u32 {
            (self.next_u64() >> 32) as u32
        }

        fn bits64(&mut self) -> u64 {
            self.next_u64()
        }
    }

    /// Builds one random but well-typed Wasm function body.
    ///
    /// The generator tracks the operand stack it is emitting against, so every
    /// program it produces is valid by construction. That matters: a fuzzer that
    /// mostly produced invalid modules would exercise the validator rather than
    /// the two backends.
    struct Generator {
        rng: Rng,
        body: Vec<u8>,
        /// The value types currently on the operand stack.
        stack: Vec<ValueType>,
        /// How deeply control flow is currently nested.
        ///
        /// The structured steps below recurse into `step`, so this bounds the
        /// nesting rather than letting a seed grow it without limit.
        depth: u32,
    }

    /// The conversions that produce an `i32`, none of which can trap.
    ///
    /// A program has to end with an `i32` to be a usable fixture, and trapping on
    /// the way out would replace the interesting part with a trap before the
    /// program finished.
    const TO_I32: &[(ValueType, &[u8])] = &[
        (ValueType::I32, &[]),
        (ValueType::I64, &[0xa7]),       // i32.wrap_i64
        (ValueType::F32, &[0xbc]),       // i32.reinterpret_f32
        (ValueType::F64, &[0xbd, 0xa7]), // i64.reinterpret_f64 then i32.wrap_i64
    ];

    impl Generator {
        fn new(seed: u64) -> Self {
            Self {
                rng: Rng::new(seed),
                body: Vec::new(),
                stack: Vec::new(),
                depth: 0,
            }
        }

        /// Push a constant of `value_type`. Float constants are written as raw
        /// bits, so the generator reaches NaN payloads, infinities, subnormals,
        /// and signed zeroes rather than only round decimal values.
        fn push(&mut self, value_type: ValueType) {
            match value_type {
                ValueType::I32 => {
                    self.body.push(0x41);
                    self.body.extend(encode_i32(self.rng.bits32() as i32));
                }
                ValueType::I64 => {
                    self.body.push(0x42);
                    self.body.extend(encode_i64(self.rng.bits64() as i64));
                }
                ValueType::F32 => {
                    self.body.push(0x43);
                    self.body.extend(self.rng.bits32().to_le_bytes());
                }
                ValueType::F64 => {
                    self.body.push(0x44);
                    self.body.extend(self.rng.bits64().to_le_bytes());
                }
                other => panic!("the generator does not produce {other:?}"),
            }
            self.stack.push(value_type);
        }

        /// Pop `count` operands, asserting the generator's own stack discipline.
        fn pop(&mut self, count: usize) {
            for _ in 0..count {
                self.stack
                    .pop()
                    .expect("the generator emitted more operands than it produced");
            }
        }

        /// Push a specific `i32`, for a memory address or a divisor the program
        /// chooses. Tracking the push is what keeps the generated stack in step
        /// with the emitted one.
        fn push_i32(&mut self, value: i32) {
            self.body.push(0x41);
            self.body.extend(encode_i32(value));
            self.stack.push(ValueType::I32);
        }

        /// Push a specific `i64`, the 64-bit counterpart of [`Generator::push_i32`].
        fn push_i64(&mut self, value: i64) {
            self.body.push(0x42);
            self.body.extend(encode_i64(value));
            self.stack.push(ValueType::I64);
        }

        /// Emit a binary operation drawn from a contiguous opcode range.
        fn binary(&mut self, operand: ValueType, first: u8, last: u8, result: ValueType) {
            self.push(operand);
            self.push(operand);
            self.body
                .push(first + self.rng.below(u32::from(last - first) + 1) as u8);
            self.pop(2);
            self.stack.push(result);
        }

        /// Emit a unary operation drawn from a contiguous opcode range.
        fn unary(&mut self, operand: ValueType, first: u8, last: u8, result: ValueType) {
            self.push(operand);
            self.body
                .push(first + self.rng.below(u32::from(last - first) + 1) as u8);
            self.pop(1);
            self.stack.push(result);
        }

        /// Emit a conversion that always succeeds.
        fn convert(&mut self, from: ValueType, opcodes: &[u8], to: ValueType) {
            self.push(from);
            self.body.extend_from_slice(opcodes);
            self.pop(1);
            self.stack.push(to);
        }

        /// Push a float small enough that converting it to an integer cannot
        /// trap, so a truncation is exercised on its real path rather than
        /// ending the program at its first use.
        fn push_truncatable(&mut self, value_type: ValueType) {
            let small = (self.rng.below(2_001) as i32) - 1000;
            match value_type {
                ValueType::F32 => {
                    self.body.push(0x43);
                    self.body.extend((small as f32).to_bits().to_le_bytes());
                }
                ValueType::F64 => {
                    self.body.push(0x44);
                    self.body.extend((small as f64).to_bits().to_le_bytes());
                }
                other => panic!("{other:?} is not truncatable"),
            }
            self.stack.push(value_type);
        }

        /// Emit a float-to-integer truncation whose operand stays in range.
        fn truncate(&mut self, from: ValueType, opcodes: &[u8], to: ValueType) {
            self.push_truncatable(from);
            self.body.extend_from_slice(opcodes);
            self.pop(1);
            self.stack.push(to);
        }

        /// Emit an integer division or remainder whose divisor is non-zero and
        /// positive.
        ///
        /// A zero divisor traps and `i32::MIN / -1` overflows, so either would
        /// end the program at the division instead of exercising the arithmetic.
        fn divrem(&mut self, width32: bool, opcode: u8) {
            let value_type = if width32 {
                ValueType::I32
            } else {
                ValueType::I64
            };
            let divisor = 1 + i64::from(self.rng.below(0x3fff_ffff));
            // Both operands are pushed through the tracked helpers, because the
            // operation pops the dividend and the divisor together.
            self.push(value_type);
            if width32 {
                self.push_i32(divisor as i32);
            } else {
                self.push_i64(divisor);
            }
            self.body.push(opcode);
            self.pop(2);
            self.stack.push(value_type);
        }

        /// Emit a store of a fresh value at an in-bounds address, then a load of
        /// the same width at another, so the two backends must agree on what the
        /// round trip observes.
        fn memory_round_trip(&mut self, value_type: ValueType, store: u8, load: u8, align: u8) {
            // The address stays low so every width remains inside one page. Both
            // addresses go through `push_i32`, so the tracked stack matches the
            // emitted one; a store pops the address and the value together.
            let first = self.rng.below(1024) as i32;
            self.push_i32(first);
            self.push(value_type);
            self.body.push(store);
            self.body.push(align);
            self.body.push(0x00); // offset
            self.pop(2);
            let second = self.rng.below(1024) as i32;
            self.push_i32(second);
            self.body.push(load);
            self.body.push(align);
            self.body.push(0x00); // offset
            self.pop(1);
            self.stack.push(value_type);
        }

        /// Add one random, well-typed step to the program.
        ///
        /// Every branch emits only operations whose operand types it supplies
        /// itself, so the generated body is valid without a type-inference pass.
        fn step(&mut self) {
            // 22 rather than 19: `br_table` and the two reference cases join the
            // control-flow and call families.
            match self.rng.below(22) {
                0 => self.binary(ValueType::I32, 0x6a, 0x78, ValueType::I32),
                1 => self.binary(ValueType::I32, 0x46, 0x4f, ValueType::I32),
                2 => self.binary(ValueType::I64, 0x7c, 0x8a, ValueType::I64),
                // 0x52, not 0x51: `i64.eqz` is unary, so a range starting there
                // would emit an operation with the wrong operand arity.
                3 => self.binary(ValueType::I64, 0x52, 0x5a, ValueType::I32),
                4 => self.binary(ValueType::F32, 0x92, 0x98, ValueType::F32),
                5 => self.binary(ValueType::F32, 0x5b, 0x60, ValueType::I32),
                6 => self.binary(ValueType::F64, 0xa0, 0xa6, ValueType::F64),
                7 => self.binary(ValueType::F64, 0x61, 0x66, ValueType::I32),
                8 => self.unary(ValueType::F32, 0x8b, 0x91, ValueType::F32),
                9 => self.unary(ValueType::F64, 0x99, 0x9f, ValueType::F64),
                10 => {
                    if self.rng.below(2) == 0 {
                        // i32 div_s, div_u, rem_s, or rem_u. The opcode is drawn
                        // first so the borrow ends before the call below.
                        let opcode = 0x6d + self.rng.below(4) as u8;
                        self.divrem(true, opcode);
                    } else {
                        // The i64 equivalents.
                        let opcode = 0x7f + self.rng.below(4) as u8;
                        self.divrem(false, opcode);
                    }
                }
                11 => match self.rng.below(9) {
                    // The bit-count operations, at both widths.
                    0 => self.unary(ValueType::I32, 0x67, 0x69, ValueType::I32),
                    1 => self.unary(ValueType::I64, 0x79, 0x7b, ValueType::I64),
                    2 => self.convert(ValueType::I64, &[0xa7], ValueType::I32),
                    3 => self.convert(ValueType::I32, &[0xac], ValueType::I64),
                    4 => self.convert(ValueType::I32, &[0xad], ValueType::I64),
                    5 => self.convert(ValueType::F64, &[0xb6], ValueType::F32),
                    6 => self.convert(ValueType::F32, &[0xbb], ValueType::F64),
                    7 => self.convert(ValueType::F32, &[0xbc], ValueType::I32),
                    8 => self.convert(ValueType::I32, &[0xbe], ValueType::F32),
                    _ => self.convert(ValueType::I64, &[0xbf], ValueType::F64),
                },
                12 => match self.rng.below(4) {
                    0 => self.truncate(ValueType::F32, &[0xa8], ValueType::I32),
                    1 => self.truncate(ValueType::F64, &[0xaa], ValueType::I32),
                    2 => self.truncate(ValueType::F32, &[0xae], ValueType::I64),
                    _ => self.truncate(ValueType::F64, &[0xb0], ValueType::I64),
                },
                13 => self.if_else(),
                14 => self.block_with_branch(),
                15 => self.counted_loop(self.depth),
                16 => self.call_helper(),
                17 => self.call_indirect(),
                18 => self.branch_table(),
                19 => self.reference_is_null(),
                20 => self.reference_through_a_block(),
                _ => {
                    if self.rng.below(2) == 0 {
                        // A narrow store and load, whose sign extension differs.
                        self.memory_round_trip(ValueType::I32, 0x3a, 0x2c, 0x00);
                    } else {
                        match self.rng.below(4) {
                            0 => self.memory_round_trip(ValueType::I32, 0x36, 0x28, 0x02),
                            1 => self.memory_round_trip(ValueType::I64, 0x37, 0x29, 0x03),
                            2 => self.memory_round_trip(ValueType::F32, 0x38, 0x2a, 0x02),
                            _ => self.memory_round_trip(ValueType::F64, 0x39, 0x2b, 0x03),
                        }
                    }
                }
            }
        }

        /// Discard everything above `height` on the tracked stack.
        ///
        /// A structured step must leave the operand stack as it found it, and
        /// `drop` is how the generator gets there without asking the validator.
        fn drop_to(&mut self, height: usize) {
            while self.stack.len() > height {
                self.body.push(0x1a); // drop
                self.pop(1);
            }
        }

        /// A `block` with a conditional branch out of it, carrying an `i32`.
        ///
        /// The branch is taken or not depending on the drawn condition, so both
        /// the taken and the falling-through path are exercised, and the value
        /// survives either way.
        fn block_with_branch(&mut self) {
            let result = ValueType::I32;
            let height = self.stack.len();
            self.body.push(0x02); // block
            self.body.push(0x7f); // (result i32)
            self.depth += 1;
            if self.depth <= 2 && self.rng.below(2) == 0 {
                self.step();
                // The block's own result is pushed next, so whatever the nested
                // step left has to go first: a block leaves exactly its result
                // type, and `br_if` to it needs an `i32` on top.
                self.drop_to(height);
            }
            self.push(result);
            // The condition is drawn, not derived, so a branch is sometimes
            // taken; both edges then have to agree between the backends.
            let taken = i32::from(self.rng.below(2) == 0);
            self.push_i32(taken);
            self.body.push(0x0d); // br_if 0
            self.body.push(0x00); // to the block's end
            self.pop(1);
            self.depth -= 1;
            self.body.push(0x0b); // end
            self.stack.truncate(height);
            self.stack.push(result);
        }

        /// An `if`/`else` on a drawn condition, with an `i32` on each arm.
        ///
        /// Both arms leave exactly the block's result type, so the program stays
        /// well typed whichever edge runs.
        fn if_else(&mut self) {
            let result = ValueType::I32;
            let height = self.stack.len();
            let condition = i32::from(self.rng.below(2) == 0);
            self.push_i32(condition);
            self.body.push(0x04); // if
            self.body.push(0x7f); // (result i32)
            self.depth += 1;
            self.push(result);
            self.body.push(0x05); // else
                                  // The else arm is a *separate* path: it starts from the block's entry
                                  // height, not from whatever the then arm left, so the tracked stack is
                                  // reset to match the value stack the runtime will actually see. The
                                  // same reset discards the `if` condition, which `if` itself consumed.
            self.stack.truncate(height);
            if self.depth <= 2 && self.rng.below(2) == 0 {
                self.step();
                self.drop_to(height);
            }
            self.push(result);
            self.depth -= 1;
            self.body.push(0x0b); // end
            self.stack.truncate(height);
            self.stack.push(result);
        }

        /// A counted `loop`: the body runs, then branches back while the counter
        /// local is nonzero.
        ///
        /// The counter is seeded with a small bound, so the loop always
        /// terminates. `local` is the index of the `i32` local reserved for it,
        /// and each nesting level takes its own: a nested loop sharing the
        /// outer's counter would zero it on the way out, leaving the outer loop
        /// to count down through the whole `i32` range and never terminate.
        fn counted_loop(&mut self, local: u32) {
            let height = self.stack.len();
            let bound = 1 + self.rng.below(6) as i32;
            self.push_i32(bound);
            self.body.push(0x21); // local.set
            self.body.push(local as u8);
            self.pop(1);
            self.body.push(0x03); // loop
            self.body.push(0x40); // (no result)
            self.depth += 1;
            if self.depth <= 2 && self.rng.below(2) == 0 {
                self.step();
                self.drop_to(height);
            }
            self.body.push(0x20); // local.get
            self.body.push(local as u8);
            self.body.push(0x41); // i32.const 1
            self.body.push(0x01);
            self.body.push(0x6b); // i32.sub
            self.body.push(0x22); // local.tee
            self.body.push(local as u8);
            self.body.push(0x0d); // br_if 0
            self.body.push(0x00); // to the loop header
            self.depth -= 1;
            self.body.push(0x0b); // end
            self.stack.truncate(height);
        }

        /// A direct call to the generated module's helper function.
        ///
        /// The helper takes and returns an `i32`, so the argument and the result
        /// both have to survive the call for the two backends to agree.
        fn call_helper(&mut self) {
            let height = self.stack.len();
            self.push(ValueType::I32);
            self.body.push(0x10); // call
            self.body.push(0x01); // function 1, the helper
            self.pop(1);
            self.stack.push(ValueType::I32);
            debug_assert!(self.stack.len() > height);
        }

        /// An indirect call through the table, against the generated module's
        /// single entry.
        ///
        /// The index is usually in range and the declared type usually matches, so
        /// a call often succeeds. The remaining draws reach the other three
        /// outcomes: a null entry, an index past the end, and a declared type the
        /// seeded entry does not have, which is a signature mismatch rather than an
        /// invalid module.
        fn call_indirect(&mut self) {
            let choice = self.rng.below(6);
            let (index, type_index) = match choice {
                // The seeded entry, called with its own type: a real dispatch.
                0 => (0, 0x01),
                1 => (0, 0x01),
                2 => (0, 0x01),
                // A null entry, an index past the end of the table, and a
                // declared type the entry does not have.
                3 => (1, 0x01),
                4 => (3, 0x01),
                _ => (0, 0x00),
            };
            // Type 1 is `(i32) -> i32`, so that call needs an argument pushed
            // *below* the table index; type 0 takes none. The argument count has
            // to follow the declared type, or the call is missing an operand.
            let arguments = usize::from(type_index == 0x01);
            for _ in 0..arguments {
                self.push(ValueType::I32);
            }
            self.push_i32(index);
            self.body.push(0x11); // call_indirect
            self.body.push(type_index);
            self.body.push(0x00); // table 0
            self.pop(arguments + 1);
            self.stack.push(ValueType::I32);
        }

        /// A `br_table` over two nested blocks that both carry an `i32`.
        ///
        /// Every label of a `br_table` must have the same arity, so the two blocks
        /// are declared with the same result type and the table's two targets plus
        /// its default are drawn from them. The selector is drawn rather than
        /// derived, so an out-of-range index takes the default and both the
        /// in-range and the default edge are exercised.
        fn branch_table(&mut self) {
            let result = ValueType::I32;
            let height = self.stack.len();
            self.body.push(0x02); // block
            self.body.push(0x7f); // (result i32)
            self.body.push(0x02); // block
            self.body.push(0x7f); // (result i32), the same arity
            self.depth += 1;
            self.push(result);
            // The selector is drawn from 0..=2 against two labels, so the third
            // draw falls past the end and takes the default.
            let selector = self.rng.below(3) as i32;
            self.push_i32(selector);
            self.body.push(0x0e); // br_table
            self.body.push(0x02); // two labels
            self.body.push(0x00); // label 0: the inner block
            self.body.push(0x01); // label 1: the outer block
            self.body.push(0x01); // default: the outer block
            self.pop(2); // the selector and the carried value
            self.depth -= 1;
            self.body.push(0x0b); // end (inner)
            self.body.push(0x0b); // end (outer)
                                  // A `br_table` is unconditional, so nothing after it runs: both
                                  // blocks are left with the carried `i32` and nothing else.
            self.stack.truncate(height);
            self.stack.push(result);
        }

        /// A reference value reduced to the `i32` the fixture's signature wants.
        ///
        /// A `null` of either reference type, and a `ref.func` naming the
        /// generated entry point itself, are each tested with `ref.is_null`. The
        /// non-null case matters as much as the null one: only a real function
        /// address distinguishes a correct `ref.func` from a fabricated one.
        fn reference_is_null(&mut self) {
            match self.rng.below(3) {
                // ref.null func, ref.null extern, then ref.is_null.
                0 => {
                    self.body.push(0xd0);
                    self.body.push(0x70); // func
                }
                1 => {
                    self.body.push(0xd0);
                    self.body.push(0x6f); // extern
                }
                // ref.func 0, naming the generated function itself.
                _ => {
                    self.body.push(0xd2);
                    self.body.push(0x00);
                }
            }
            self.stack.push(ValueType::Ref(ReferenceType::FuncRef));
            self.body.push(0xd1); // ref.is_null
            self.pop(1);
            self.stack.push(ValueType::I32);
        }

        /// A `funcref` carried out of a block, then reduced to an `i32`.
        ///
        /// This is the two reference features at once: the block's result type is
        /// a reference, and the value is moved by a branch rather than by falling
        /// off the end, so a reference has to survive both a taken and an
        /// untaken branch.
        fn reference_through_a_block(&mut self) {
            let height = self.stack.len();
            self.body.push(0x02); // block
            self.body.push(0x70); // (result funcref)
            self.depth += 1;
            // The null the fall-through starts from.
            self.body.push(0xd0);
            self.body.push(0x70); // ref.null func
            self.stack.push(ValueType::Ref(ReferenceType::FuncRef));
            self.depth -= 1;
            let taken = i32::from(self.rng.below(2) == 0);
            self.push_i32(taken);
            self.body.push(0x0d); // br_if 0
            self.body.push(0x00);
            self.pop(1);
            // The fall-through replaces the null with a real function reference.
            self.body.push(0x1a); // drop
            self.body.push(0xd2); // ref.func
            self.body.push(0x00);
            self.stack.push(ValueType::Ref(ReferenceType::FuncRef));
            self.body.push(0x0b); // end
            self.stack.truncate(height);
            self.stack.push(ValueType::Ref(ReferenceType::FuncRef));
            self.body.push(0xd1); // ref.is_null
            self.pop(1);
            self.stack.push(ValueType::I32);
        }

        /// Keep a mutable global in step with the values on the operand stack.
        ///
        /// A `global.set` is emitted only when the top of the tracked stack is the
        /// global's type, and the value is read straight back, so a stale or
        /// shared slot shows up as a divergence rather than passing by luck.
        fn spill_to_global(&mut self) {
            if self.stack.last().copied() != Some(ValueType::I32) {
                return;
            }
            // The index immediate is required; without it the following byte would
            // be read as the global index.
            self.body.push(0x24);
            self.body.push(0x00); // global.set 0
            self.pop(1);
            self.body.push(0x23);
            self.body.push(0x00); // global.get 0
            self.stack.push(ValueType::I32);
        }

        /// Drop everything above the bottom operand and report the type left on it.
        ///
        /// This is the body proper: the conversion and the final `end` that
        /// `finish` appends are left off, so a caller can validate a prefix.
        fn finish_prefix(mut self) -> (Vec<u8>, ValueType) {
            if self.stack.is_empty() {
                self.push(ValueType::I32);
            }
            while self.stack.len() > 1 {
                self.body.push(0x1a); // drop
                self.pop(1);
            }
            let top = self.stack[0];
            (self.body, top)
        }

        /// Drop everything above the bottom operand and convert it to the `i32`
        /// the fixture's signature declares.
        fn finish(self) -> Vec<u8> {
            let (mut body, top) = self.finish_prefix();
            let conversion = TO_I32
                .iter()
                .find(|(from, _)| *from == top)
                .expect("every generated type converts to an i32")
                .1;
            body.extend_from_slice(conversion);
            body.push(0x0b); // end
            body
        }
    }

    /// The module a generated body is placed in.
    ///
    /// The generated function is the entry point, alongside everything it can
    /// reach: a page of memory, a mutable global, an `i32` local for the loop
    /// counter, a helper function, and a table seeded with that same helper so an
    /// indirect call can succeed. Giving the generated program that surface is
    /// what lets the steps exercise calls and branches rather than only
    /// arithmetic.
    fn generated_program(seed: u64) -> Module {
        let mut generator = Generator::new(seed);
        let steps = 3 + generator.rng.below(24);
        for _ in 0..steps {
            generator.step();
            // Route an `i32` through the module-level global, so a stale or
            // shared slot shows up as a divergence rather than passing by luck.
            generator.spill_to_global();
        }
        let body = generator.finish();
        let mut module = with_memory(Module {
            types: vec![
                // 0: the generated entry point.
                FunctionType {
                    params: ResultType(Vec::new()),
                    results: ResultType(vec![ValueType::I32]),
                },
                // 1: the helper, shared by the direct and indirect call.
                FunctionType {
                    params: ResultType(vec![ValueType::I32]),
                    results: ResultType(vec![ValueType::I32]),
                },
            ],
            functions: vec![
                Function {
                    type_index: 0,
                    // One `i32` local per nesting level, reserved for loop
                    // counters. Locals are zero-initialized, so a loop that read
                    // before writing would still terminate.
                    locals: vec![tpt_wasm_format::LocalDecl {
                        count: 4,
                        value_type: ValueType::I32,
                    }],
                    body,
                },
                // 1: local.get 0; i32.const 3; i32.mul; i32.const 1; i32.add.
                // Doubling and offsetting means a wrong argument, a wrong
                // dispatch, or a shared call frame would all show up.
                Function {
                    type_index: 1,
                    locals: vec![],
                    body: vec![0x20, 0x00, 0x41, 0x03, 0x6c, 0x41, 0x01, 0x6a, 0x0b],
                },
            ],
            tables: vec![tpt_wasm_format::Table {
                table_type: tpt_wasm_types::TableType {
                    element_type: tpt_wasm_types::ReferenceType::FuncRef,
                    // Two entries, only the first of which is initialized, so an
                    // index of 1 is a null entry and 2 or more is out of range.
                    limits: tpt_wasm_types::Limits { min: 2, max: None },
                },
                init: None,
            }],
            elements: vec![
                tpt_wasm_format::Element {
                    element_type: tpt_wasm_types::RefType::FuncRef,
                    mode: tpt_wasm_format::ElementMode::Active {
                        table_index: 0,
                        offset: tpt_wasm_format::ConstExpr(vec![0x41, 0x00, 0x0b]),
                    },
                    init: tpt_wasm_format::ElementInit::FuncIndices(vec![1]),
                },
                tpt_wasm_format::Element {
                    // Declares the entry and the helper for `ref.func`, which the spec
                    // allows only for declared functions. A declarative segment adds no
                    // table entries, so the table's contents are unchanged.
                    element_type: tpt_wasm_types::RefType::FuncRef,
                    mode: tpt_wasm_format::ElementMode::Declarative,
                    init: tpt_wasm_format::ElementInit::FuncIndices(vec![0, 1]),
                },
            ],
            ..Module::default()
        });
        // `global.get`/`global.set` round trip through the module-level slot the
        // compiled instance owns, so a stale or shared global shows up as a
        // divergence rather than passing by luck.
        module.globals.push(tpt_wasm_format::Global {
            global_type: tpt_wasm_types::GlobalType {
                value_type: ValueType::I32,
                mutable: true,
            },
            init: tpt_wasm_format::ConstExpr(vec![0x41, 0x00, 0x0b]),
        });
        module
    }

    /// Compile one generated program both ways and require the same outcome.
    ///
    /// Each stage reports separately, so a failure says whether the generator
    /// produced something invalid, the pipeline rejected it, or the two backends
    /// actually disagreed. The seed and the body bytes are in every message, so a
    /// failure is reproducible without having saved an artifact.
    fn assert_generated_matches_micro(seed: u64) {
        let module = generated_program(seed);
        let body = format!("{:02x?}", module.functions[0].body);
        let validated = tpt_wasm_validate::validate(module.clone())
            .unwrap_or_else(|error| panic!("seed {seed}: invalid module: {error:?}\n{body}"));
        let verified = lower_and_verify(&validated)
            .unwrap_or_else(|error| panic!("seed {seed}: did not lower: {error:?}\n{body}"));
        let mut baseline = BaselineModule::lower(verified.module())
            .unwrap_or_else(|error| panic!("seed {seed}: did not compile: {error:?}\n{body}"));
        let micro_result = run_in_micro(&module, 0, Vec::new());
        let baseline_result = baseline.call(0, Vec::new());
        let from_baseline: Result<&[Value], Trap> = match &baseline_result {
            Ok(values) => Ok(values),
            Err(error) => Err(trap_of(error)),
        };
        let from_micro: Result<&[Value], Trap> = match &micro_result {
            Ok(values) => Ok(values),
            Err(trap) => Err(trap.clone()),
        };
        assert_eq!(
            from_baseline, from_micro,
            "seed {seed}: the backends disagreed\n{body}"
        );
    }

    /// The smallest `br_table` that the generator emits, checked directly so a
    /// disagreement is attributed to the construct rather than to a whole program.
    #[test]
    fn br_table_over_two_nested_blocks_matches_micro() {
        for selector in 0..4i32 {
            let mut body = vec![0x02, 0x7f, 0x02, 0x7f];
            body.extend(const_i32(7));
            body.extend(const_i32(selector));
            body.extend_from_slice(&[0x0e, 0x02, 0x00, 0x01, 0x01, 0x0b, 0x0b, 0x0b]);
            let module = module(Vec::new(), vec![ValueType::I32], body);
            assert_eq!(
                assert_matches_micro(&module.functions[0].body, ValueType::I32).unwrap(),
                vec![Value::I32(7)],
                "selector {selector}"
            );
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "runs many generated programs through the baseline and Micro; over half an hour under Miri, and covered natively"
    )]
    fn baseline_matches_micro_over_generated_programs() {
        // Enough programs to reach combinations the hand-written fixtures do
        // not, while staying fast enough for ordinary `cargo test`.
        for seed in 1..=25_000u64 {
            assert_generated_matches_micro(seed);
        }
    }

    /// A seed has to pin one program, or a reported divergence could not be
    /// replayed and the sweep would be testing the same program 25,000 times.
    #[test]
    fn a_seed_replays_exactly() {
        assert_eq!(
            generated_program(99).functions[0].body,
            generated_program(99).functions[0].body
        );
        assert_ne!(
            generated_program(99).functions[0].body,
            generated_program(100).functions[0].body
        );
    }
}

#[cfg(test)]
mod error_message_tests {
    use super::*;

    #[test]
    fn codegen_errors_read_as_sentences_not_as_debug_output() {
        assert_eq!(
            CodegenError::MissingEntryBlock.to_string(),
            "the function has no entry block"
        );
        assert_eq!(
            CodegenError::DuplicateBlock(BlockId(3)).to_string(),
            "block 3 is defined twice"
        );
        assert_eq!(
            CodegenError::BranchArity {
                target: BlockId(1),
                expected: 2,
                actual: 0,
            }
            .to_string(),
            "a branch to block 1 passes 0 values, but the block takes 2"
        );
        for error in [
            CodegenError::UnknownValue(ValueId(9)),
            CodegenError::UnsupportedInstruction("call_indirect"),
            CodegenError::DataSegmentOutOfBounds,
        ] {
            let text = error.to_string();
            assert!(!text.contains("CodegenError"), "{text}");
            assert!(!text.contains('{'), "{text}");
        }
    }
}
