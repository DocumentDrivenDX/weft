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

const badPosition = '{"protocol":"weft-copy/0.1","operation":"copy.finish","input":{"position":"finish\ud800"}}';
const badName = 'compile_truss_object_read_by_key_\ud800_json';

test('the copy pair refuses raw lone surrogates instead of substituting U+FFFD', () => {
  assert.throws(() => wasm.compile_truss_copy_json(badPosition));
  const program = JSON.parse(wasm.compile_truss_copy_json(json({protocol: 'weft-copy/0.1', operation: 'copy.position', input: {}})));
  assert.equal(program.program.format, '2');
  assert.throws(() => wasm.check_truss_copy_json(json(program.program), '{"statements":[\ud800]}'));
});

const refusal = (error) => String(error instanceof Error ? error.message : error) === 'WFT-CURRENT-QUERY-TEXT: Original Unicode text refused';
const hostExports = Object.keys(wasm)
  .filter((name) => name === 'call_truss_host_json' || (/^(compile|check)_truss_/.test(name) && name !== 'compile_truss_runtime_json'))
  .sort();

test('every host and graph export refuses a raw lone surrogate in each string argument with the exact message', () => {
  for (const name of ['call_truss_host_json', 'compile_truss_runtime_page_json', 'compile_truss_installation_inspect_json', 'compile_truss_object_read_by_key_json', 'check_truss_graph_apply_json']) {
    assert.ok(hostExports.includes(name), name);
  }
  const numberArguments = {compile_truss_runtime_page_json: [1]};
  for (const name of hostExports) {
    const arity = wasm[name].length;
    assert.ok(arity >= 1, name);
    const numbers = numberArguments[name] ?? [];
    for (let position = 0; position < arity; position += 1) {
      if (numbers.includes(position)) continue;
      const args = Array.from({length: arity}, (_, index) => (numbers.includes(index) ? 1 : index === position ? '{"value":"\ud800"}' : '{}'));
      assert.throws(() => wasm[name](...args), refusal, `${name} argument ${position}`);
    }
  }
});

test('the dispatcher refuses raw lone surrogates in both arguments', () => {
  const unknown = JSON.parse(wasm.call_truss_host_json('not_an_operation', '{}'));
  assert.equal(unknown.outcome, 'refused');
  assert.equal(unknown.code, 'unknown_operation');
  assert.throws(() => wasm.call_truss_host_json(badName, '{}'), refusal);
  assert.throws(() => wasm.call_truss_host_json('compile_truss_installation_inspect_json', '{"protocol":"truss-host/0.3"\ud800}'), refusal);
});

test('a graph export refuses raw lone surrogates', () => {
  assert.throws(() => wasm.compile_truss_object_read_by_key_json('{"model":"inventory\ud800"}'));
  assert.throws(() => wasm.check_truss_graph_apply_json('{}', '{\ud800}'));
});