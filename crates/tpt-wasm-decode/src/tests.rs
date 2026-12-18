// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! Tests for the structural WebAssembly MVP binary codec.

use tpt_wasm_format::{
    ConstExpr, CustomSection, DataMode, DataSegment, Element, ElementInit, ElementMode, Export,
    ExportDesc, Function, Global, Import, ImportDesc, Memory, Module, Table, Tag,
};
use tpt_wasm_types::{
    FunctionType, GlobalType, Limits, MemoryType, RefType, ResultType, TableType, TagType,
    TypeIdentity, ValueType,
};

use super::{decode, encode, DecodeError};

fn function_type(params: Vec<ValueType>, results: Vec<ValueType>) -> FunctionType {
    FunctionType {
        params: ResultType(params),
        results: ResultType(results),
    }
}

fn const_i32(value: i32) -> ConstExpr {
    let mut bytes = vec![0x41];
    let mut value = value;
    loop {
        let byte = (value as u8) & 0x7f;
        value >>= 7;
        let sign_bit = byte & 0x40 != 0;
        if (value == 0 && !sign_bit) || (value == -1 && sign_bit) {
            bytes.push(byte);
            break;
        }
        bytes.push(byte | 0x80);
    }
    bytes.push(0x0b);
    ConstExpr(bytes)
}

fn sample_module() -> Module {
    Module {
        types: vec![function_type(Vec::new(), vec![ValueType::I32])],
        type_identities: vec![TypeIdentity::Structural],
        imports: vec![Import {
            module: "env".into(),
            name: "answer".into(),
            desc: ImportDesc::Function(0),
        }],
        functions: vec![Function {
            type_index: 0,
            locals: vec![],
            body: vec![0x41, 0x2a, 0x0b],
        }],
        tables: vec![Table {
            table_type: TableType {
                element_type: RefType::FuncRef,
                limits: Limits {
                    min: 1,
                    max: Some(2),
                },
            },
            init: None,
        }],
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
            init: const_i32(7),
        }],
        exports: vec![Export {
            name: "run".into(),
            desc: ExportDesc::Function(1),
        }],
        start: None,
        elements: vec![Element {
            element_type: RefType::FuncRef,
            mode: ElementMode::Active {
                table_index: 0,
                offset: const_i32(0),
            },
            init: tpt_wasm_format::ElementInit::FuncIndices(vec![1]),
        }],
        data: vec![DataSegment {
            mode: DataMode::Active {
                memory_index: 0,
                offset: const_i32(0),
            },
            data: vec![1, 2, 3],
        }],
        tags: vec![],
        data_count: Some(1),
        custom_sections: vec![CustomSection {
            name: "producers".into(),
            data: vec![1, 2, 3],
        }],
    }
}

#[test]
fn negative_constants_round_trip() {
    let mut module = sample_module();
    module.globals[0].init = const_i32(-1);
    module.functions[0].body = vec![0x41, 0x7f, 0x0b];
    let bytes = encode(&module).unwrap();
    assert_eq!(decode(&bytes).unwrap(), module);
}

#[test]
fn arbitrary_and_mutated_inputs_do_not_panic() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for length in 0..=256usize {
        for _ in 0..8 {
            let mut input = Vec::with_capacity(length);
            for _ in 0..length {
                state ^= state << 7;
                state ^= state >> 9;
                state ^= state << 8;
                input.push(state as u8);
            }
            let _ = decode(&input);
        }
    }

    let valid = encode(&sample_module()).unwrap();
    for index in 0..valid.len() {
        for replacement in [0x00, 0x7f, 0x80, 0xff] {
            let mut mutated = valid.clone();
            mutated[index] = replacement;
            let _ = decode(&mutated);
        }
    }
    for length in 0..valid.len() {
        let _ = decode(&valid[..length]);
    }
}

#[test]
fn empty_module_round_trips() {
    let bytes = encode(&Module::default()).unwrap();
    assert_eq!(bytes, b"\0asm\x01\0\0\0");
    assert_eq!(decode(&bytes).unwrap(), Module::default());
}

#[test]
fn representative_module_round_trips() {
    let module = sample_module();
    let bytes = encode(&module).unwrap();
    assert_eq!(decode(&bytes).unwrap(), module);
    assert_eq!(encode(&decode(&bytes).unwrap()).unwrap(), bytes);
}

#[test]
fn custom_sections_are_accepted_between_known_sections() {
    let mut bytes = Vec::from(*b"\0asm\x01\0\0\0");
    bytes.extend_from_slice(&[0, 1, 0]);
    bytes.extend_from_slice(&[1, 1, 0]);
    assert_eq!(decode(&bytes).unwrap().custom_sections.len(), 1);
}

#[test]
fn decoder_rejects_bad_header_and_section_order() {
    assert_eq!(decode(b"wasm"), Err(DecodeError::InvalidMagic));
    assert_eq!(decode(b"\0asm\x02\0\0\0"), Err(DecodeError::InvalidVersion));

    let mut duplicate = Vec::from(*b"\0asm\x01\0\0\0");
    duplicate.extend_from_slice(&[1, 1, 0, 1, 1, 0]);
    assert_eq!(decode(&duplicate), Err(DecodeError::DuplicateSection(1)));
}

#[test]
fn decoder_rejects_invalid_utf8_and_overlong_leb() {
    let mut invalid_utf8 = Vec::from(*b"\0asm\x01\0\0\0");
    invalid_utf8.extend_from_slice(&[0, 2, 1, 0xff]);
    assert_eq!(decode(&invalid_utf8), Err(DecodeError::InvalidUtf8));

    let mut overlong = Vec::from(*b"\0asm\x01\0\0\0");
    overlong.extend_from_slice(&[1, 7, 1, 0x60, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00]);
    assert_eq!(decode(&overlong), Err(DecodeError::InvalidLeb128));
}

#[test]
fn decoder_rejects_function_and_code_count_mismatch() {
    let mut bytes = Vec::from(*b"\0asm\x01\0\0\0");
    bytes.extend_from_slice(&[3, 2, 1, 0]);
    assert_eq!(decode(&bytes), Err(DecodeError::MismatchedCodeSection));
}

/// A one-segment element section holding exactly `payload`, which is the bytes
/// after the section's own length and vector count.
fn element_section(payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::from(*b"\0asm\x01\0\0\0");
    let mut body = vec![0x09, (payload.len() + 1) as u8, 0x01];
    body.extend_from_slice(payload);
    bytes.extend_from_slice(&body);
    bytes
}

#[test]
fn every_element_segment_form_decodes_to_its_own_mode_and_family() {
    // The core format has eight forms. Four spell their entries as function
    // indices and four as constant expressions; the forms also differ in whether
    // they are active, passive, or declarative, and in whether the table is
    // named or implied to be table 0. Each is checked against what it encodes,
    // because a form read as a different form of the same kind still decodes.
    // `i32.const 0 end` is the offset; `ref.func 0 end` and `ref.null funcref end`
    // are the two expression entries.
    let offset = [0x41, 0x00, 0x0b];
    let cases: &[(u8, &str, ElementMode, ElementInit)] = &[
        // Active, table 0, no element kind byte, indices.
        (
            0,
            "active in table 0, indices",
            ElementMode::Active {
                table_index: 0,
                offset: ConstExpr(offset.to_vec()),
            },
            ElementInit::FuncIndices(vec![0]),
        ),
        // Passive, element kind byte, indices.
        (
            1,
            "passive, indices",
            ElementMode::Passive,
            ElementInit::FuncIndices(vec![0]),
        ),
        // Active in an explicitly named table, indices.
        (
            2,
            "active in table 0, indices, named",
            ElementMode::Active {
                table_index: 0,
                offset: ConstExpr(offset.to_vec()),
            },
            ElementInit::FuncIndices(vec![0]),
        ),
        // Declarative, element kind byte, indices.
        (
            3,
            "declarative, indices",
            ElementMode::Declarative,
            ElementInit::FuncIndices(vec![0]),
        ),
        // The same four, with a reference type and expression entries.
        (
            4,
            "active in table 0, expressions",
            ElementMode::Active {
                table_index: 0,
                offset: ConstExpr(offset.to_vec()),
            },
            ElementInit::Expressions(vec![ConstExpr(vec![0xd2, 0x00, 0x0b])]),
        ),
        (
            5,
            "passive, expressions",
            ElementMode::Passive,
            ElementInit::Expressions(vec![ConstExpr(vec![0xd0, 0x70, 0x0b])]),
        ),
        (
            6,
            "active in table 0, expressions, named",
            ElementMode::Active {
                table_index: 0,
                offset: ConstExpr(offset.to_vec()),
            },
            ElementInit::Expressions(vec![ConstExpr(vec![0xd2, 0x00, 0x0b])]),
        ),
        (
            7,
            "declarative, expressions",
            ElementMode::Declarative,
            ElementInit::Expressions(vec![ConstExpr(vec![0xd0, 0x70, 0x0b])]),
        ),
    ];
    for (kind, what, mode, init) in cases {
        // The kind byte leads the segment and selects the shape of everything
        // after it, so it is written first and the form-specific bytes follow.
        let mut bytes = vec![*kind];
        match kind {
            // Active in table 0: the offset, then the entries. Form 0 has no
            // element kind byte; form 4 implies `funcref` and so has none either.
            0 | 4 => {
                bytes.extend_from_slice(&offset);
                bytes.push(1);
                if *kind == 4 {
                    bytes.extend_from_slice(&[0xd2, 0x00, 0x0b]);
                } else {
                    bytes.push(0);
                }
            }
            // Passive and declarative: the element kind byte, then the entries.
            1 | 3 => bytes.extend_from_slice(&[0x00, 0x01, 0x00]),
            // Active in a named table: the index, the offset, the kind, entries.
            2 => {
                bytes.push(0x00);
                bytes.extend_from_slice(&offset);
                bytes.extend_from_slice(&[0x00, 0x01, 0x00]);
            }
            // The expression forms name their reference type where the index
            // forms name their element kind.
            5 | 7 => bytes.extend_from_slice(&[0x70, 0x01, 0xd0, 0x70, 0x0b]),
            _ => {
                bytes.push(0x00);
                bytes.extend_from_slice(&offset);
                bytes.extend_from_slice(&[0x70, 0x01, 0xd2, 0x00, 0x0b]);
            }
        }
        let decoded = decode(&element_section(&bytes))
            .unwrap_or_else(|error| panic!("form {kind} ({what}) did not decode: {error:?}"));
        let element = &decoded.elements[0];
        assert_eq!(&element.mode, mode, "form {kind} ({what}) mode");
        assert_eq!(&element.init, init, "form {kind} ({what}) entries");
    }
}

#[test]
fn an_expression_segment_round_trips_without_losing_its_null() {
    // A `ref.null` entry cannot be written as a function index, so an encoder
    // that narrowed the segment to indices would silently turn a null slot into
    // a call to function 0. The round trip has to preserve the family.
    let mut module = sample_module();
    module.elements = vec![Element {
        element_type: RefType::FuncRef,
        mode: ElementMode::Active {
            table_index: 0,
            offset: const_i32(0),
        },
        init: ElementInit::Expressions(vec![
            ConstExpr(vec![0xd2, 0x00, 0x0b]),
            ConstExpr(vec![0xd0, 0x70, 0x0b]),
        ]),
    }];
    let bytes = encode(&module).unwrap();
    let decoded = decode(&bytes).unwrap();
    assert_eq!(decoded, module);
    assert_eq!(encode(&decoded).unwrap(), bytes);
}

/// A module with one imported tag, one defined tag, and both exported, so every tag form is
/// exercised: the import and the export kinds and the tag section.
fn tagged_module() -> Module {
    let int_tag = function_type(vec![ValueType::I32], Vec::new());
    Module {
        types: vec![int_tag.clone()],
        type_identities: vec![TypeIdentity::Structural],
        imports: vec![Import {
            module: "host".into(),
            name: "exc".into(),
            desc: ImportDesc::Tag(TagType {
                function_type: int_tag.clone(),
                identity: TypeIdentity::Structural,
            }),
        }],
        tags: vec![Tag {
            tag_type: TagType {
                function_type: int_tag,
                identity: TypeIdentity::Structural,
            },
        }],
        exports: vec![Export {
            name: "own".into(),
            desc: ExportDesc::Tag(1),
        }],
        ..Module::default()
    }
}

#[test]
fn tags_round_trip_as_imports_definitions_and_exports() {
    let module = tagged_module();
    let bytes = encode(&module).expect("a tagged module encodes");
    assert_eq!(decode(&bytes).expect("a tagged module decodes"), module);
}

#[test]
fn a_tag_with_a_result_type_is_still_decodable_and_left_to_the_validator() {
    let mut module = tagged_module();
    module.types = vec![function_type(Vec::new(), vec![ValueType::I32])];
    module.imports.clear();
    module.tags[0].tag_type.function_type = module.types[0].clone();
    let bytes = encode(&module).expect("the encoder does not check result types");
    assert_eq!(decode(&bytes).expect("it decodes"), module);
}

#[test]
fn a_tag_whose_type_is_missing_from_the_type_section_is_not_encodable() {
    let mut module = tagged_module();
    module.types.clear();
    assert!(encode(&module).is_err());
}

#[test]
fn a_tag_type_index_out_of_range_is_refused_by_the_decoder() {
    let module = tagged_module();
    let mut bytes = encode(&module).expect("encodes");
    // The tag section is id 13 with its payload's last byte the type index; rewrite that index.
    let position = bytes
        .windows(2)
        .rposition(|pair| pair == [0x00, 0x00])
        .expect("the tag entry is present");
    bytes[position + 1] = 0x05;
    assert!(decode(&bytes).is_err());
}

#[test]
fn a_tag_section_comes_after_memories_and_before_globals() {
    let mut module = tagged_module();
    module.globals = vec![Global {
        global_type: GlobalType {
            value_type: ValueType::I32,
            mutable: false,
        },
        init: const_i32(0),
    }];
    let bytes = encode(&module).expect("encodes");
    assert_eq!(decode(&bytes).expect("decodes"), module);
}
