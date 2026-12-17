// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

// Checks the playground's wasm build through its JavaScript wrapper, under Node.js.
//
//   node crates/tpt-wasm-playground/www/check.mjs target/wasm32-unknown-unknown/release/tpt_wasm_playground.wasm

import assert from "node:assert/strict";
import { loadFile } from "./playground.js";

const playground = await loadFile(process.argv[2] ?? "tpt_wasm_playground.wasm");

// (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add)
const ADD = Uint8Array.from([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01,
  0x7f, 0x03, 0x02, 0x01, 0x00, 0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00, 0x0a, 0x09,
  0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b,
]);

// (import "env" "call" (func (result i32))) and (func (export "run") (result i32) call 0)
const CALLS_IMPORT = Uint8Array.from([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f, 0x02,
  0x0c, 0x01, 0x03, 0x65, 0x6e, 0x76, 0x04, 0x63, 0x61, 0x6c, 0x6c, 0x00, 0x00, 0x03, 0x02, 0x01,
  0x00, 0x07, 0x07, 0x01, 0x03, 0x72, 0x75, 0x6e, 0x00, 0x01, 0x0a, 0x06, 0x01, 0x04, 0x00, 0x10,
  0x00, 0x0b,
]);

const version = playground.version();
assert.match(version, /^\d+\.\d+\.\d+/, `version was ${version}`);

assert.equal(playground.run(ADD, "add", "i32:2 i32:3"), "ok\ni32:5");

const agreed = playground.diff(ADD, "add", "i32:2 i32:3");
assert.ok(agreed.startsWith("agree\n"), agreed);
assert.ok(agreed.includes("Optimizing: i32:5"), agreed);

// Wrong arity is refused the same way in every mode.
const refused = playground.diff(ADD, "add", "i32:2");
assert.ok(refused.startsWith("agree\n"), refused);
assert.equal(refused.split("\n").filter((line) => line.includes("type mismatch")).length, 3, refused);

assert.ok(playground.run(ADD, "missing", "").startsWith("error\n"));
assert.ok(playground.run(ADD, "add", "2 3").startsWith("error\n"), "untyped arguments");
assert.ok(playground.run(ADD, "add", "i32:2 i32:3", 9).startsWith("error\n"), "unknown mode");
assert.ok(playground.run(Uint8Array.from([1, 2, 3]), "add", "").startsWith("error\n"), "not wasm");

// A module that imports a host function has nothing to back it in the playground.
const imported = playground.run(CALLS_IMPORT, "run", "");
assert.ok(imported.startsWith("error\n"), imported);

// Many calls in a row: every buffer must be released, or memory grows without bound.
for (let i = 0; i < 2000; i += 1) {
  assert.equal(playground.run(ADD, "add", `i32:${i} i32:1`), `ok\ni32:${i + 1}`);
}

console.log(`playground ${version}: all checks passed`);
