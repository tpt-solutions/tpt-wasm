// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Module-level WebAssembly validation.

use std::collections::HashSet;

use tpt_wasm_format::{ElementInit, ExportDesc, ImportDesc, Module};
use tpt_wasm_types::{
    FunctionType, GlobalType, Limits, RefType, TableType, TypeIdentity, ValueType,
};

use super::{body, ValidationError};

#[derive(Debug)]
pub(crate) struct ModuleContext {
    pub types: Vec<FunctionType>,
    pub function_types: Vec<FunctionType>,
    pub table_types: Vec<TableType>,
    pub memory_count: usize,
    pub global_types: Vec<GlobalType>,
    /// The type of each tag, imported tags first, then the module's own.
    pub tag_types: Vec<FunctionType>,
    /// The data count section's value, if the module declares one.
    pub data_count: Option<u32>,
    /// The element type of each element segment, in segment order.
    pub elem_types: Vec<RefType>,
    /// The functions a `ref.func` in a function body may name: those that an export, an element
    /// segment, or a global initializer declares. A function named only by a start function or
    /// by a body is not in it.
    pub declared_functions: HashSet<u32>,
    /// The canonical index of each type index: the first type with the same structure. Two equal
    /// function types are one type, so a typed reference to either is a reference to both.
    pub canonical: Vec<u32>,
}

/// The index of every function the module declares for reference: each function export, each
/// function in an element segment, and each `ref.func` in an element or global constant
/// expression.
fn declared_functions(module: &Module) -> HashSet<u32> {
    let mut declared = HashSet::new();
    for export in &module.exports {
        if let ExportDesc::Function(index) = export.desc {
            declared.insert(index);
        }
    }
    for global in &module.globals {
        ref_funcs_in_const(&global.init.0, &mut declared);
    }
    for element in &module.elements {
        match &element.init {
            ElementInit::FuncIndices(indices) => declared.extend(indices.iter().copied()),
            ElementInit::Expressions(expressions) => {
                for expression in expressions {
                    ref_funcs_in_const(&expression.0, &mut declared);
                }
            }
        }
    }
    declared
}

/// Collect the function index of every `ref.func` in one constant expression. The expression has
/// already been decoded, so its immediates are read only to step over them. An unknown opcode
/// stops the scan rather than being guessed at.
fn ref_funcs_in_const(bytes: &[u8], declared: &mut HashSet<u32>) {
    let mut pos = 0usize;
    while pos < bytes.len() {
        let opcode = bytes[pos];
        pos += 1;
        match opcode {
            0x0b => break,
            // `i32.const` and `i64.const` take a signed LEB128; `global.get` and `ref.func` an
            // unsigned one. Stepping over either needs only the continuation bits.
            0x41 | 0x42 | 0x23 => pos = leb_end(bytes, pos),
            0x43 => pos += 4,
            0x44 => pos += 8,
            // `ref.null` takes its heap type byte.
            0xd0 => pos = leb_end(bytes, pos),
            0xd2 => {
                let (index, next) = leb_u32(bytes, pos);
                declared.insert(index);
                pos = next;
            }
            // The integer arithmetic of an extended constant expression takes no immediate.
            0x6a..=0x6c | 0x7c..=0x7e => {}
            _ => break,
        }
    }
}

/// The position just past an LEB128 integer that starts at `pos`.
fn leb_end(bytes: &[u8], mut pos: usize) -> usize {
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        if byte & 0x80 == 0 {
            break;
        }
    }
    pos
}

/// The unsigned LEB128 integer at `pos` and the position just past it. Bits past the 32nd are
/// dropped, which is harmless here: the index is checked against the function count elsewhere.
fn leb_u32(bytes: &[u8], mut pos: usize) -> (u32, usize) {
    let mut value = 0u64;
    let mut shift = 0u32;
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        if shift < 32 {
            value |= u64::from(byte & 0x7f) << shift;
        }
        shift += 7;
        if byte & 0x80 == 0 {
            break;
        }
    }
    (value as u32, pos)
}

pub(crate) fn validate_module(module: &Module) -> Result<(), ValidationError> {
    validate_types(&module.types)?;
    let context = build_context(module)?;
    validate_exports(module, &context)?;
    validate_start(module, &context)?;
    validate_segments(module, &context)?;
    for function in &module.functions {
        let function_type = context
            .types
            .get(function.type_index as usize)
            .ok_or(ValidationError::UnknownType(function.type_index))?;
        body::validate_function(function, function_type, &context)?;
    }
    Ok(())
}

fn validate_types(types: &[FunctionType]) -> Result<(), ValidationError> {
    for function_type in types {
        for value in function_type
            .params
            .0
            .iter()
            .chain(function_type.results.0.iter())
        {
            if !value.is_supported() {
                return Err(ValidationError::UnsupportedFeature(
                    "unsupported value type",
                ));
            }
        }
    }
    Ok(())
}

fn build_context(module: &Module) -> Result<ModuleContext, ValidationError> {
    let mut function_types = Vec::new();
    let mut table_types = Vec::new();
    let mut memory_count = 0usize;
    let mut global_types = Vec::new();
    let mut tag_types = Vec::new();
    for import in &module.imports {
        match &import.desc {
            ImportDesc::Function(index) => {
                let function_type = module
                    .types
                    .get(*index as usize)
                    .ok_or(ValidationError::UnknownType(*index))?;
                function_types.push(function_type.clone());
            }
            ImportDesc::Table(table_type) => {
                validate_table_type(table_type)?;
                table_types.push(*table_type);
            }
            ImportDesc::Memory(memory_type) => {
                if memory_type.memory64 {
                    return Err(ValidationError::UnsupportedFeature("memory64"));
                }
                validate_limits(&memory_type.limits, 65536, "memory")?;
                memory_count += 1;
            }
            ImportDesc::Global(global_type) => {
                validate_global_type(*global_type)?;
                global_types.push(*global_type);
            }
            ImportDesc::Tag(tag_type) => {
                validate_tag_type(&tag_type.function_type)?;
                tag_types.push(tag_type.function_type.clone());
            }
        }
    }
    for function in &module.functions {
        let function_type = module
            .types
            .get(function.type_index as usize)
            .ok_or(ValidationError::UnknownType(function.type_index))?;
        function_types.push(function_type.clone());
    }
    for table in &module.tables {
        validate_table_type(&table.table_type)?;
        table_types.push(table.table_type);
    }
    for memory in &module.memories {
        if memory.memory_type.memory64 {
            return Err(ValidationError::UnsupportedFeature("memory64"));
        }
        validate_limits(&memory.memory_type.limits, 65536, "memory")?;
        memory_count += 1;
    }
    for global in &module.globals {
        validate_global_type(global.global_type)?;
        global_types.push(global.global_type);
    }
    for tag in &module.tags {
        validate_tag_type(&tag.tag_type.function_type)?;
        tag_types.push(tag.tag_type.function_type.clone());
    }
    let elem_types = module
        .elements
        .iter()
        .map(|element| element.element_type)
        .collect();
    let types = module.types.clone();
    let canonical = canonical_indices(&types, &module.type_identities);
    let mut context = ModuleContext {
        data_count: module.data_count,
        elem_types,
        types,
        function_types,
        table_types,
        memory_count,
        global_types,
        tag_types,
        declared_functions: declared_functions(module),
        canonical,
    };
    canonicalize_context(&mut context)?;
    Ok(context)
}

/// The first index of each type's identity: `canonical[i]` is the least `j` with the same structure
/// and the same identity as `types[i]`. A type in a `rec` group of several is only ever its own
/// canonical index, because its identity is its position in the group. Recursive references inside a
/// group are not represented, so the structure compared is the declared one.
fn canonical_indices(types: &[FunctionType], identities: &[TypeIdentity]) -> Vec<u32> {
    let default = TypeIdentity::Structural;
    let identity = |index: usize| identities.get(index).unwrap_or(&default);
    (0..types.len())
        .map(|index| {
            (0..=index)
                .find(|other| types[*other] == types[index] && identity(*other) == identity(index))
                .unwrap_or(index) as u32
        })
        .collect()
}

/// Rewrite every typed reference in the context to its canonical index, so that equal types compare
/// equal. A reference to a type the module does not declare is an error here, at its first use.
fn canonicalize_context(context: &mut ModuleContext) -> Result<(), ValidationError> {
    let canonical = context.canonical.clone();
    for function_type in context
        .types
        .iter_mut()
        .chain(context.function_types.iter_mut())
        .chain(context.tag_types.iter_mut())
    {
        for value in function_type
            .params
            .0
            .iter_mut()
            .chain(function_type.results.0.iter_mut())
        {
            *value = canonical_value(*value, &canonical)?;
        }
    }
    for global in &mut context.global_types {
        global.value_type = canonical_value(global.value_type, &canonical)?;
    }
    for table in &mut context.table_types {
        table.element_type = canonical_reference(table.element_type, &canonical)?;
    }
    for element in &mut context.elem_types {
        *element = canonical_reference(*element, &canonical)?;
    }
    Ok(())
}

fn canonical_value(value: ValueType, canonical: &[u32]) -> Result<ValueType, ValidationError> {
    match value {
        ValueType::Ref(reference) => Ok(ValueType::Ref(canonical_reference(reference, canonical)?)),
        other => Ok(other),
    }
}

fn canonical_reference(reference: RefType, canonical: &[u32]) -> Result<RefType, ValidationError> {
    match reference {
        RefType::Typed { index, nullable } => {
            let index = *canonical
                .get(index as usize)
                .ok_or(ValidationError::UnknownType(index))?;
            Ok(RefType::Typed { index, nullable })
        }
        other => Ok(other),
    }
}

/// Erase the typed function references from a validated module.
///
/// The validator is the only stage that tells typed references apart, so everything after it sees the
/// run-time form, a `funcref`. A validated module's function bodies still hold the heap-type indices
/// they were written with, which is why the readers after the validator accept an index too.
pub(crate) fn erase_typed_references(module: &mut Module) {
    fn erase_value(value: &mut ValueType) {
        if let ValueType::Ref(reference) = value {
            *reference = reference.erased();
        }
    }
    fn erase_function_type(function_type: &mut FunctionType) {
        for value in function_type
            .params
            .0
            .iter_mut()
            .chain(function_type.results.0.iter_mut())
        {
            erase_value(value);
        }
    }
    for function_type in &mut module.types {
        erase_function_type(function_type);
    }
    for import in &mut module.imports {
        match &mut import.desc {
            ImportDesc::Table(table) => table.element_type = table.element_type.erased(),
            ImportDesc::Global(global) => erase_value(&mut global.value_type),
            ImportDesc::Tag(tag) => erase_function_type(&mut tag.function_type),
            ImportDesc::Function(_) | ImportDesc::Memory(_) => {}
        }
    }
    for function in &mut module.functions {
        for local in &mut function.locals {
            erase_value(&mut local.value_type);
        }
    }
    for table in &mut module.tables {
        table.table_type.element_type = table.table_type.element_type.erased();
    }
    for global in &mut module.globals {
        erase_value(&mut global.global_type.value_type);
    }
    for element in &mut module.elements {
        element.element_type = element.element_type.erased();
    }
    for tag in &mut module.tags {
        erase_function_type(&mut tag.tag_type.function_type);
    }
}

/// A tag's type takes parameters, the values an exception carries, and no results.
fn validate_tag_type(function_type: &FunctionType) -> Result<(), ValidationError> {
    if !function_type.results.0.is_empty() {
        return Err(ValidationError::InvalidTagResult);
    }
    Ok(())
}

fn validate_limits(limits: &Limits, maximum: u64, kind: &str) -> Result<(), ValidationError> {
    if limits.min > maximum {
        return Err(ValidationError::InvalidLimits(format!(
            "{kind} minimum exceeds the MVP limit"
        )));
    }
    if let Some(max) = limits.max {
        if max > maximum || max < limits.min {
            return Err(ValidationError::InvalidLimits(format!(
                "invalid {kind} maximum"
            )));
        }
    }
    Ok(())
}

fn validate_table_type(table_type: &TableType) -> Result<(), ValidationError> {
    validate_limits(&table_type.limits, u64::from(u32::MAX), "table")
}

fn validate_global_type(global_type: GlobalType) -> Result<(), ValidationError> {
    if !global_type.value_type.is_supported() {
        return Err(ValidationError::UnsupportedFeature(
            "unsupported global type",
        ));
    }
    Ok(())
}

fn validate_exports(module: &Module, context: &ModuleContext) -> Result<(), ValidationError> {
    let mut names = HashSet::new();
    for export in &module.exports {
        if !names.insert(export.name.as_str()) {
            return Err(ValidationError::DuplicateExport(export.name.clone()));
        }
        match export.desc {
            ExportDesc::Function(index) => {
                if index as usize >= context.function_types.len() {
                    return Err(ValidationError::UnknownFunction(index));
                }
            }
            ExportDesc::Table(index) => {
                if index as usize >= context.table_types.len() {
                    return Err(ValidationError::UnknownTable(index));
                }
            }
            ExportDesc::Memory(index) => {
                if index as usize >= context.memory_count {
                    return Err(ValidationError::UnknownMemory(index));
                }
            }
            ExportDesc::Global(index) => {
                if index as usize >= context.global_types.len() {
                    return Err(ValidationError::UnknownGlobal(index));
                }
            }
            ExportDesc::Tag(index) => {
                if index as usize >= context.tag_types.len() {
                    return Err(ValidationError::UnknownTag(index));
                }
            }
        }
    }
    Ok(())
}

fn validate_start(module: &Module, context: &ModuleContext) -> Result<(), ValidationError> {
    let Some(index) = module.start else {
        return Ok(());
    };
    let function_type = context
        .function_types
        .get(index as usize)
        .ok_or(ValidationError::UnknownFunction(index))?;
    if !function_type.params.0.is_empty() || !function_type.results.0.is_empty() {
        return Err(ValidationError::InvalidStartFunction);
    }
    Ok(())
}

fn validate_segments(module: &Module, context: &ModuleContext) -> Result<(), ValidationError> {
    // A declared data count must be the number of data segments, since the count is what an instruction
    // that names a segment is checked against.
    if let Some(declared) = module.data_count {
        if declared as usize != module.data.len() {
            return Err(ValidationError::DataCountMismatch {
                declared,
                found: module.data.len(),
            });
        }
    }
    for table in &module.tables {
        if let Some(init) = &table.init {
            validate_const_expr(
                init,
                ValueType::Ref(table.table_type.element_type),
                context,
                true,
            )?;
        }
    }
    for global in &module.globals {
        validate_const_expr(&global.init, global.global_type.value_type, context, true)?;
    }
    for element in &module.elements {
        // A plain index list spells only function references, so it cannot initialize an
        // `externref` segment; that segment's entries are constant expressions.
        if element.element_type == RefType::ExternRef
            && matches!(element.init, ElementInit::FuncIndices(_))
        {
            return Err(ValidationError::TypeMismatch {
                expected: "externref entries".into(),
                actual: "function indices".into(),
            });
        }
        let ElementModeDetails {
            table_index,
            offset,
        } = match &element.mode {
            tpt_wasm_format::ElementMode::Active {
                table_index,
                offset,
            } => ElementModeDetails {
                table_index: Some(*table_index),
                offset: Some(offset),
            },
            // A passive or declarative segment writes no table at instantiation
            // and so has no table or offset to check. It is still validated: its
            // entries must be well-formed references. Executing one is a
            // separate matter, and the runtime reports that it is not yet
            // supported rather than the module being treated as invalid.
            tpt_wasm_format::ElementMode::Passive | tpt_wasm_format::ElementMode::Declarative => {
                ElementModeDetails {
                    table_index: None,
                    offset: None,
                }
            }
        };
        if let Some(table_index) = table_index {
            let table_type = context
                .table_types
                .get(table_index as usize)
                .ok_or(ValidationError::UnknownTable(table_index))?;
            if !body::is_subtype(
                ValueType::Ref(element.element_type),
                ValueType::Ref(table_type.element_type),
            ) {
                return Err(ValidationError::TypeMismatch {
                    expected: format!("{:?} table", table_type.element_type),
                    actual: format!("{:?} segment", element.element_type),
                });
            }
        }
        if let Some(offset) = offset {
            validate_const_expr(offset, ValueType::I32, context, true)?;
        }
        // The two families are validated differently. A plain index is checked
        // against the function index space; an expression is a constant
        // expression that must produce a reference of the segment's element type.
        match &element.init {
            ElementInit::FuncIndices(indices) => {
                for function in indices {
                    if *function as usize >= context.function_types.len() {
                        return Err(ValidationError::UnknownFunction(*function));
                    }
                }
            }
            ElementInit::Expressions(expressions) => {
                for expression in expressions {
                    validate_const_expr(
                        expression,
                        ValueType::Ref(element.element_type),
                        context,
                        true,
                    )?;
                }
            }
        }
    }
    for segment in &module.data {
        // A passive segment has no offset or memory to check, and writes nothing at instantiation.
        let tpt_wasm_format::DataMode::Active {
            memory_index,
            offset,
        } = &segment.mode
        else {
            continue;
        };
        if *memory_index as usize >= context.memory_count {
            return Err(ValidationError::UnknownMemory(*memory_index));
        }
        validate_const_expr(offset, ValueType::I32, context, true)?;
    }
    Ok(())
}

struct ElementModeDetails<'a> {
    table_index: Option<u32>,
    offset: Option<&'a tpt_wasm_format::ConstExpr>,
}

fn validate_const_expr(
    expr: &tpt_wasm_format::ConstExpr,
    expected: ValueType,
    context: &ModuleContext,
    allow_global_get: bool,
) -> Result<(), ValidationError> {
    let mut reader = body::Reader::new(&expr.0);
    let mut stack: Vec<ValueType> = Vec::new();
    loop {
        match reader.byte()? {
            0x0b => break,
            0x6a..=0x6c => integer_operation(&mut stack, ValueType::I32)?,
            0x7c..=0x7e => integer_operation(&mut stack, ValueType::I64)?,
            opcode => stack.push(const_leaf(opcode, &mut reader, context, allow_global_get)?),
        }
    }
    if reader.remaining() != 0 {
        return Err(ValidationError::InvalidConstantExpression);
    }
    match stack.as_slice() {
        [actual] if body::is_subtype(*actual, expected) => Ok(()),
        [actual] => Err(ValidationError::TypeMismatch {
            expected: format!("{expected:?}"),
            actual: format!("{actual:?}"),
        }),
        _ => Err(ValidationError::InvalidConstantExpression),
    }
}

/// An `add`, `sub` or `mul` of two values of `ty`, which leaves one value of `ty`.
fn integer_operation(stack: &mut Vec<ValueType>, ty: ValueType) -> Result<(), ValidationError> {
    for _ in 0..2 {
        if stack.pop() != Some(ty) {
            return Err(ValidationError::InvalidConstantExpression);
        }
    }
    stack.push(ty);
    Ok(())
}

/// One constant or global read, and the type it produces.
fn const_leaf(
    opcode: u8,
    reader: &mut body::Reader<'_>,
    context: &ModuleContext,
    allow_global_get: bool,
) -> Result<ValueType, ValidationError> {
    Ok(match opcode {
        0x41 => {
            let _ = reader.i32()?;
            ValueType::I32
        }
        0x42 => {
            let _ = reader.i64()?;
            ValueType::I64
        }
        0x43 => {
            let _ = reader.f32()?;
            ValueType::F32
        }
        0x44 => {
            let _ = reader.f64()?;
            ValueType::F64
        }
        0x23 if allow_global_get => {
            let index = reader.u32()?;
            let global = context
                .global_types
                .get(index as usize)
                .ok_or(ValidationError::UnknownGlobal(index))?;
            // A constant expression may read any immutable global, imported or defined, as the
            // pinned spec revision has it. A mutable one is not a constant.
            if global.mutable {
                return Err(ValidationError::InvalidConstantExpression);
            }
            global.value_type
        }
        // The two reference-producing forms. `ref.null` carries the reference type it produces, and
        // `ref.func` names a function, which must exist in the index space.
        0xd0 => {
            let actual = body::heap_type(reader, context)
                .map_err(|_| ValidationError::InvalidConstantExpression)?;
            ValueType::Ref(actual)
        }
        0xd2 => {
            let index = reader.u32()?;
            if index as usize >= context.function_types.len() {
                return Err(ValidationError::UnknownFunction(index));
            }
            // As in a body, the reference is non-null and typed by the function's own type.
            let function_type = &context.function_types[index as usize];
            let type_index = context
                .types
                .iter()
                .position(|declared| declared == function_type)
                .ok_or(ValidationError::UnknownFunction(index))?
                as u32;
            ValueType::Ref(RefType::Typed {
                index: type_index,
                nullable: false,
            })
        }
        _ => return Err(ValidationError::InvalidConstantExpression),
    })
}
