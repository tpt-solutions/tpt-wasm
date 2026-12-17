//! A component type alias of a type an instance exports. The alias copies the definition into the
//! component's own type space, so a function the component imports can take it.

use std::sync::{Arc, Mutex};

use tpt_wasm_capability::{
    CapabilityDescriptor, CapabilityGrant, CapabilityId, CapabilitySet, Operation, Permissions,
};
use tpt_wasm_component::{
    Component, ComponentError, ComponentFuncType, ComponentType, ComponentTypeDef, Imports,
    RecordField, Scalar,
};

const ALIAS: &[u8] = include_bytes!("fixtures/type_alias.wasm");
const NESTED: &[u8] = include_bytes!("fixtures/type_alias_nested.wasm");

/// Imports with `log` granted, since every function import is a capability.
fn granted_imports() -> Imports {
    let mut set = CapabilitySet::default();
    set.register(CapabilityDescriptor {
        id: CapabilityId::new("log"),
        operations: vec![Operation::execute("call")],
    })
    .expect("registers");
    set.grant(CapabilityGrant {
        capability: CapabilityId::new("log"),
        permissions: Permissions {
            execute: true,
            ..Permissions::default()
        },
    })
    .expect("grants");
    Imports::with_capabilities(Arc::new(Mutex::new(set)))
}

fn engine() -> tpt_wasm_runtime::Engine {
    tpt_wasm_runtime::Engine::new(tpt_wasm_runtime::Config::default()).expect("engine")
}

/// The type the component's `log` import has: `func(entry: record { key: string, count: u32 })`.
fn entry_record(count: Scalar) -> (Vec<ComponentTypeDef>, ComponentFuncType) {
    let table = vec![ComponentTypeDef::Record(vec![
        RecordField {
            name: "key".to_owned(),
            ty: ComponentType::Scalar(Scalar::String),
        },
        RecordField {
            name: "count".to_owned(),
            ty: ComponentType::Scalar(count),
        },
    ])];
    let ty = ComponentFuncType {
        params: vec![ComponentType::Record(0)],
        result: None,
    };
    (table, ty)
}

#[test]
fn an_import_that_takes_the_aliased_record_is_accepted() {
    let component = Component::decode(ALIAS).expect("the component decodes");
    let (table, ty) = entry_record(Scalar::U32);
    let mut imports = granted_imports();
    imports.define_typed_function("log", table, ty, |_| Ok(Vec::new()));
    component
        .instantiate_with(&engine(), &imports)
        .expect("the aliased record is the type the import declares");
}

#[test]
fn an_import_with_a_different_field_type_is_refused_before_anything_runs() {
    let component = Component::decode(ALIAS).expect("the component decodes");
    // The record's `count` is signed here, so it is not the type the alias copied.
    let (table, ty) = entry_record(Scalar::S32);
    let mut imports = granted_imports();
    imports.define_typed_function("log", table, ty, |_| Ok(Vec::new()));
    let error = component
        .instantiate_with(&engine(), &imports)
        .expect_err("the record's fields differ");
    assert!(
        matches!(error, ComponentError::ImportMismatch { ref name, .. } if name == "log"),
        "{error:?}"
    );
}

#[test]
fn an_alias_of_a_record_that_holds_a_list_is_refused_by_name() {
    // The aliased record refers to `list<u8>`, another definition, so copying it would add indices
    // this component does not number. The refusal says so.
    let error = Component::decode(NESTED).expect_err("the nested alias is refused");
    match error {
        ComponentError::UnsupportedAlias { what, .. } => {
            assert_eq!(what, "alias of a type that refers to other types");
        }
        other => panic!("expected the alias refusal, got {other:?}"),
    }
}
