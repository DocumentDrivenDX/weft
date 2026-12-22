// SPDX-License-Identifier: MIT OR Apache-2.0
// After bun install --frozen-lockfile, using wasm-bindgen-cli 0.2.105:
// cargo build --locked -p weft-wasm --target wasm32-unknown-unknown --target-dir .cache/target
// wasm-bindgen --target nodejs --out-dir .cache/node .cache/target/wasm32-unknown-unknown/debug/weft_wasm.wasm
// echo '{"type":"commonjs"}' > .cache/node/package.json
// node tests/truss-host/lone-surrogate-export-check.mjs .cache/node/weft_wasm.js
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {createRequire} from 'node:module';

const wasm = createRequire(import.meta.url)(resolve(process.argv[2]));
const json = JSON.stringify;

// A raw unpaired high surrogate embedded directly in hand-built JSON text.
// A host that escapes it through JSON.stringify gets invalid_request from the
// core instead; only this transport path can smuggle U+D800 past the compiler.
const badPosition = '{"protocol":"weft-copy/0.1","operation":"copy.finish","input":{"position":"finish\ud800"}}';
const badName = 'compile_truss_object_read_by_key_\ud800_json';

test('the copy pair refuses raw lone surrogates instead of substituting U+FFFD', () => {
  assert.throws(() => wasm.compile_truss_copy_json(badPosition));
  const program = JSON.parse(wasm.compile_truss_copy_json(json({protocol: 'weft-copy/0.1', operation: 'copy.position', input: {}})));
  assert.equal(program.program.format, '2');
  assert.throws(() => wasm.check_truss_copy_json(json(program.program), '{"statements":[\ud800]}'));
});

test('the dispatcher refuses raw lone surrogates in both arguments', () => {
  assert.doesNotThrow(() => wasm.call_truss_host_json('not_an_operation', '{}'));
  assert.throws(() => wasm.call_truss_host_json(badName, '{}'));
  assert.throws(() => wasm.call_truss_host_json('compile_truss_installation_inspect_json', '{"protocol":"truss-host/0.3"\ud800}'));
});

test('a graph export refuses raw lone surrogates', () => {
  assert.throws(() => wasm.compile_truss_object_read_by_key_json('{"model":"inventory\ud800"}'));
  assert.throws(() => wasm.check_truss_graph_apply_json('{}', '{\ud800}'));
});