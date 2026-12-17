// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

//! A text format for a recorded run: the export that was called, its arguments, the host effects
//! it caused, and the result it returned. A trace can be replayed against the same module with
//! [`crate::Host::install_replay`], and the replay checks that the module makes the same calls.
//!
//! The format is line-based and versioned, so it can be read and diffed by hand:
//!
//! ```text
//! tpt-wasm-trace 1
//! module-sha256 <64 hex digits>          optional: the module the trace was recorded from
//! export <name>
//! arg <value>                            zero or more, in call order
//! effect <capability> <read|write|execute> <operation> <value>...
//! result <value>...                      optional: the result the recorded call returned
//! ```
//!
//! A value is written with its type, as `i32:5`, `i64:-1`, `f32:0x3f800000` or `f64:0x4000000000000000`.
//! Floats are written as their exact bit patterns, so NaN payloads survive a round trip. Reading also
//! accepts decimal floats, such as `f64:2.5`. Capability and operation names must be non-empty and
//! contain no whitespace.

use std::fmt;

use tpt_wasm_capability::{CapabilityId, Effect, Operation, Permission};
use tpt_wasm_types::Value;

use crate::EffectRecord;

/// The first line of every trace, which names the format version.
pub const HEADER: &str = "tpt-wasm-trace 1";

/// A recorded run. See the module documentation for the text format.
#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    /// Lowercase hex SHA-256 of the module the trace was recorded from, when it was recorded.
    pub module_sha256: Option<String>,
    /// The export that was called.
    pub export: String,
    /// The arguments the export was called with.
    pub args: Vec<Value>,
    /// The host effects, in the order they happened.
    pub effects: Vec<EffectRecord>,
    /// The result the recorded call returned, when one was recorded.
    pub result: Option<Vec<Value>>,
}

/// A trace that cannot be read, with the 1-based line it failed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "trace line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for TraceError {}

impl Trace {
    /// Writes the trace in the text format. Fails when a name cannot be written, or a value has
    /// no text form (vector and reference values are not traced yet).
    pub fn to_text(&self) -> Result<String, String> {
        let mut out = String::new();
        out.push_str(HEADER);
        out.push('\n');
        if let Some(digest) = &self.module_sha256 {
            out.push_str(&format!("module-sha256 {digest}\n"));
        }
        check_name("export", &self.export)?;
        out.push_str(&format!("export {}\n", self.export));
        for arg in &self.args {
            out.push_str(&format!("arg {}\n", format_value(arg)?));
        }
        for effect in &self.effects {
            check_name("capability", effect.capability.as_str())?;
            check_name("operation", effect.operation.as_str())?;
            let mut line = format!(
                "effect {} {} {}",
                effect.capability.as_str(),
                permission_name(effect.operation.permission()),
                effect.operation.as_str(),
            );
            for value in &effect.result {
                line.push(' ');
                line.push_str(&format_value(value)?);
            }
            out.push_str(&line);
            out.push('\n');
        }
        if let Some(result) = &self.result {
            let mut line = String::from("result");
            for value in result {
                line.push(' ');
                line.push_str(&format_value(value)?);
            }
            out.push_str(&line);
            out.push('\n');
        }
        Ok(out)
    }

    /// Reads a trace from its text form.
    pub fn parse(text: &str) -> Result<Self, TraceError> {
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line.trim()))
            .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));

        let (header_line, header) = lines.next().ok_or_else(|| error(1, "the trace is empty"))?;
        if header != HEADER {
            return Err(error(
                header_line,
                format!("expected `{HEADER}`, found `{header}`"),
            ));
        }

        let mut trace = Trace {
            module_sha256: None,
            export: String::new(),
            args: Vec::new(),
            effects: Vec::new(),
            result: None,
        };
        let mut saw_export = false;
        for (number, line) in lines {
            let mut words = line.split_whitespace();
            let keyword = words.next().unwrap_or_default();
            let rest: Vec<&str> = words.collect();
            match keyword {
                "module-sha256" => {
                    let [digest] = rest.as_slice() else {
                        return Err(error(number, "module-sha256 takes one digest"));
                    };
                    if trace.module_sha256.is_some() {
                        return Err(error(number, "module-sha256 is given twice"));
                    }
                    trace.module_sha256 = Some((*digest).to_owned());
                }
                "export" => {
                    let [name] = rest.as_slice() else {
                        return Err(error(number, "export takes one name"));
                    };
                    if saw_export {
                        return Err(error(number, "export is given twice"));
                    }
                    saw_export = true;
                    trace.export = (*name).to_owned();
                }
                "arg" => {
                    let [value] = rest.as_slice() else {
                        return Err(error(number, "arg takes one value"));
                    };
                    trace
                        .args
                        .push(parse_value(value).map_err(|m| error(number, m))?);
                }
                "effect" => {
                    let [capability, permission, operation, values @ ..] = rest.as_slice() else {
                        return Err(error(
                            number,
                            "effect takes a capability, a permission, an operation and results",
                        ));
                    };
                    let permission = parse_permission(permission).map_err(|m| error(number, m))?;
                    let results = values
                        .iter()
                        .map(|value| parse_value(value).map_err(|m| error(number, m)))
                        .collect::<Result<Vec<_>, _>>()?;
                    let capability = CapabilityId::new(*capability);
                    let operation = Operation::with_permission(*operation, permission);
                    trace.effects.push(EffectRecord {
                        effect: Effect::for_operation(&capability, &operation),
                        capability,
                        operation,
                        result: results,
                    });
                }
                "result" => {
                    if trace.result.is_some() {
                        return Err(error(number, "result is given twice"));
                    }
                    let values = rest
                        .iter()
                        .map(|value| parse_value(value).map_err(|m| error(number, m)))
                        .collect::<Result<Vec<_>, _>>()?;
                    trace.result = Some(values);
                }
                other => {
                    return Err(error(number, format!("unknown line `{other}`")));
                }
            }
        }
        if !saw_export {
            return Err(error(0, "the trace names no export"));
        }
        Ok(trace)
    }
}

fn error(line: usize, message: impl Into<String>) -> TraceError {
    TraceError {
        line,
        message: message.into(),
    }
}

fn check_name(what: &str, name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return Err(format!(
            "{what} `{name}` must be non-empty and contain no whitespace"
        ));
    }
    Ok(())
}

fn permission_name(permission: Permission) -> &'static str {
    match permission {
        Permission::Read => "read",
        Permission::Write => "write",
        Permission::Execute => "execute",
    }
}

fn parse_permission(text: &str) -> Result<Permission, String> {
    match text {
        "read" => Ok(Permission::Read),
        "write" => Ok(Permission::Write),
        "execute" => Ok(Permission::Execute),
        other => Err(format!(
            "unknown permission `{other}` (expected read, write or execute)"
        )),
    }
}

/// Writes a value as `type:text`. Floats are written as their bit patterns.
pub fn format_value(value: &Value) -> Result<String, String> {
    match value {
        Value::I32(n) => Ok(format!("i32:{n}")),
        Value::I64(n) => Ok(format!("i64:{n}")),
        Value::F32(bits) => Ok(format!("f32:0x{bits:08x}")),
        Value::F64(bits) => Ok(format!("f64:0x{bits:016x}")),
        other => Err(format!("a value of this kind cannot be traced: {other:?}")),
    }
}

/// Reads a value written as `type:text`, such as `i32:5`. Floats may be bit patterns (`0x...`)
/// or decimal.
pub fn parse_value(word: &str) -> Result<Value, String> {
    let Some((kind, text)) = word.split_once(':') else {
        return Err(format!("`{word}` needs a type prefix, such as i32:5"));
    };
    let bad = || format!("`{text}` is not a valid {kind} value");
    match kind {
        "i32" => Ok(Value::I32(text.parse().map_err(|_| bad())?)),
        "i64" => Ok(Value::I64(text.parse().map_err(|_| bad())?)),
        "f32" => match text.strip_prefix("0x") {
            Some(hex) => Ok(Value::F32(u32::from_str_radix(hex, 16).map_err(|_| bad())?)),
            None => Ok(Value::F32(
                text.parse::<f32>().map_err(|_| bad())?.to_bits(),
            )),
        },
        "f64" => match text.strip_prefix("0x") {
            Some(hex) => Ok(Value::F64(u64::from_str_radix(hex, 16).map_err(|_| bad())?)),
            None => Ok(Value::F64(
                text.parse::<f64>().map_err(|_| bad())?.to_bits(),
            )),
        },
        other => Err(format!(
            "unknown value type `{other}` (expected i32, i64, f32 or f64)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Trace {
        let capability = CapabilityId::new("sensor");
        let operation = Operation::read("read");
        Trace {
            module_sha256: Some("ab".repeat(32)),
            export: "run".to_owned(),
            args: vec![Value::I32(-7), Value::I64(1 << 40)],
            effects: vec![EffectRecord {
                effect: Effect::for_operation(&capability, &operation),
                capability,
                operation,
                result: vec![Value::I32(42), Value::F64(2.5f64.to_bits())],
            }],
            result: Some(vec![Value::I32(42)]),
        }
    }

    #[test]
    fn a_trace_round_trips_through_its_text_form() {
        let trace = sample();
        let text = trace.to_text().unwrap();
        assert!(text.starts_with("tpt-wasm-trace 1\n"));
        assert_eq!(Trace::parse(&text).unwrap(), trace);
    }

    #[test]
    fn float_bit_patterns_survive_a_round_trip() {
        // A quiet NaN with a payload: a decimal printout would lose the payload.
        let value = Value::F32(0x7fc0_1234);
        let text = format_value(&value).unwrap();
        assert_eq!(parse_value(&text).unwrap(), value);
    }

    #[test]
    fn decimal_floats_are_accepted_when_reading() {
        assert_eq!(
            parse_value("f32:1.5").unwrap(),
            Value::F32(1.5f32.to_bits())
        );
        assert_eq!(
            parse_value("f64:-0.25").unwrap(),
            Value::F64((-0.25f64).to_bits())
        );
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() {
        let text = "tpt-wasm-trace 1\n\n# recorded by hand\nexport run\n";
        assert_eq!(Trace::parse(text).unwrap().export, "run");
    }

    #[test]
    fn a_missing_header_is_refused_on_line_one() {
        let error = Trace::parse("export run\n").unwrap_err();
        assert_eq!(error.line, 1);
        assert!(error.message.contains("expected `tpt-wasm-trace 1`"));
    }

    #[test]
    fn a_bad_line_is_reported_with_its_number() {
        let error = Trace::parse("tpt-wasm-trace 1\nexport run\narg i32:x\n").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(error.message.contains("not a valid i32"), "{error}");
    }

    #[test]
    fn a_trace_without_an_export_is_refused() {
        assert!(Trace::parse("tpt-wasm-trace 1\n").is_err());
    }

    #[test]
    fn names_with_whitespace_cannot_be_written() {
        let mut trace = sample();
        trace.export = "two words".to_owned();
        assert!(trace.to_text().unwrap_err().contains("no whitespace"));
    }

    #[test]
    fn an_unknown_permission_is_refused() {
        let text = "tpt-wasm-trace 1\nexport run\neffect sensor modify read\n";
        let error = Trace::parse(text).unwrap_err();
        assert!(error.message.contains("unknown permission `modify`"));
    }
}
