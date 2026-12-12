// SPDX-License-Identifier: MIT OR Apache-2.0
// After bun install --frozen-lockfile, using wasm-bindgen-cli 0.2.105:
// cargo build --locked -p weft-wasm --release --target wasm32-unknown-unknown --target-dir .cache/target
// wasm-bindgen --target nodejs --out-dir .cache/node .cache/target/wasm32-unknown-unknown/release/weft_wasm.wasm
// echo '{"type":"commonjs"}' > .cache/node/package.json
// node tests/truss-host/pglite-copy.mjs .cache/node/weft_wasm.js
import {test, after} from 'node:test';
import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {createRequire} from 'node:module';
import {PGlite} from '@electric-sql/pglite';

const wasm = createRequire(import.meta.url)(resolve(process.argv[2]));
const json = JSON.stringify;
let db = new PGlite();
after(() => db.close());

function ok(result) {
  if (result.outcome !== 'ok') throw Error(json(result));
  return result.value;
}

function compile(operation, input = {}) {
  const request = {protocol:'weft-copy/0.1', operation:'copy.' + operation, input};
  const result = JSON.parse(wasm.compile_truss_copy_json(json(request)));
  if (!result.program) throw Error(json(result));
  assert.equal(result.program.format, '2');
  return result.program;
}

async function run(tx, operation, input) {
  const program = compile(operation, input);
  const statements = [];
  for (const {sql, params, columns} of program.statements) {
    const {rows, fields} = await tx.query(sql, params.map(p => p.value), {rowMode:'array'});
    assert.equal(fields.length, columns);
    statements.push({rows});
  }
  return ok(JSON.parse(wasm.check_truss_copy_json(json(program), json({statements}))));
}

// The page receives batches and a final message only after Changes succeeds.
async function sync(parts, position, {full = false, started, last} = {}) {
  return db.transaction(async tx => {
    const held = await run(tx, 'position');
    started?.();
    if (full || held === null) await run(tx, 'clear');
    let applied = 0;
    for (const items of parts) {
      await run(tx, 'apply', {items});
      applied += items.length;
    }
    const end = last ? await last() : position && {position, items:parts.reduce((n, part) => n + part.length, 0)};
    if (!end || end.items !== applied) throw Error('Incomplete answer');
    await run(tx, 'finish', {position:end.position});
    return held;
  });
}

const cell = text => ({kind:'string', text});
const address = (scope, id) => ({type:['docs','docs','Document'], key:[cell(scope), cell(id)]});
const node = (key, version = '1') => ({node:{...key, version, values:{title:cell("a'b")}}});
const edge = id => ({type:['docs','docs','links'], key:[cell(id)]});
const link = (id, source, target) => ({link:{...edge(id), source, target, version:'1', values:{}}});
const a = address('alpha','same'), b = address('beta','same'), ab = link('l', a, b);
const read = key => run(db, 'node', key);
const neighbors = (key, direction) => run(db, 'neighborhood', {...key, direction});

test('full copy replaces old rows even with no parts', async () => {
  await run(db, 'schema');
  assert.equal(await sync([[node(a), node(b), ab]], 'P'), null);
  assert.deepEqual(await read(a), node(a).node);
  assert.equal(await sync([], 'Q', {full:true}), 'P');
  assert.equal(await read(a), null);
  assert.deepEqual(await neighbors(a,'both'), []);
  assert.equal(await run(db, 'position'), 'Q');
});

test('node pages use an exclusive key even after deletion', async () => {
  const type = a.type, other = {...a, type:['docs','docs','Other']};
  const keys = ['é','e','A','a','10','2','e\u0301'].map(id => address('one',id));
  await sync([[...keys.map(k => node(k)), node(other)]], 'P', {full:true});
  const list = input => run(db, 'list', {type, limit:2, ...input});
  assert.deepEqual(await list({type:['docs','docs','Absent']}), []);
  const program = compile('list', {type,limit:1});
  for (const rows of [[[json(node(other).node)]], [[json(node(a).node)], [json(node(b).node)]]]) {
    assert.equal(JSON.parse(wasm.check_truss_copy_json(json(program),json({statements:[{rows}]}))).outcome, 'error');
  }
  const all = await list({limit:1000});
  assert.deepEqual(all.map(n => n.key), [...keys].sort((x,y) =>
    Buffer.compare(Buffer.from(json(x.key)), Buffer.from(json(y.key)))).map(k => k.key));
  const pages = [];
  for (let i=0; i<all.length; i+=2) {
    const page = await list(i ? {after:pages.at(-1).key} : {});
    assert.deepEqual(page, all.slice(i,i+2));
    pages.push(...page);
  }
  assert.deepEqual(pages, all);
  assert.deepEqual(await list({after:all.at(-1).key}), []);
  const after = all[1].key;
  await sync([[{deletedNode:{type,key:after}}]], 'Q');
  assert.deepEqual(await list({after,limit:1}), [all[2]]);
  for (const input of [{limit:0},{limit:1001},{limit:1.5},{limit:'1'},{after:null},
                       {after:[{}]},{type:[]},{extra:true}]) {
    await assert.rejects(list(input), /invalid_request/);
  }
});

test('long types and keys with identical index prefixes stay distinct', async () => {
  const prefix = '😀'.repeat(400), type = ['a','b',prefix + 'A'];
  const keys = ['a','b','c'].map(id => ({type,key:[cell(prefix + id)]}));
  const other = {...keys[0],type:['a','b',prefix + 'B']};
  await sync([[node(keys[2]), node(other), node(keys[0]), node(keys[1])]], 'L', {full:true});
  assert.deepEqual(await run(db,'list',{type,limit:2,after:keys[0].key}), keys.slice(1).map(k=>node(k).node));
});

test('links before nodes, both directions across scopes, self-loop once', async () => {
  await sync([[ab], [node(a), node(b)]], 'P', {full:true});
  assert.deepEqual(await neighbors(a,'out'), [ab.link]);
  assert.deepEqual(await neighbors(b,'in'), [ab.link]);
  assert.deepEqual(await neighbors(a,'in'), []);
  assert.deepEqual(await neighbors(b,'both'), [ab.link]);
  const loop = link('loop', b, b);
  await sync([[loop]], 'Q');
  assert.deepEqual(await neighbors(b,'both').then(rows => rows.map(r => r.key[0].text).sort()), ['l','loop']);
});

test('incremental replacement, node before link delete, unknown deletes and replay', async () => {
  await sync([[ab, node(a), node(b)]], 'P', {full:true});
  const parts = [[{deletedNode:b}, node(a,'2')],
    [{deletedLink:edge('l')}, {deletedLink:edge('absent')}, {deletedNode:address('alpha','absent')}]];
  assert.equal(await sync(parts, 'Q'), 'P');
  assert.equal(await sync(parts, 'R'), 'Q');
  assert.equal(await read(b), null);
  assert.deepEqual(await read(a), node(a,'2').node);
  assert.deepEqual(await neighbors(a,'both'), []);
});

test('reject duplicate addresses including deletes within a batch', async () => {
  await sync([[node(a)]], 'P', {full:true});
  const reordered = {...b, key:b.key.map(({kind,text}) => ({text,kind}))};
  for (const items of [
    [node(b), node(reordered,'2')], [node(b), {deletedNode:b}],
    [ab, ab], [{deletedLink:edge('l')}, ab], [{deletedNode:b}, {deletedNode:b}],
  ]) {
    await assert.rejects(sync([items], 'Q'), /invalid_request/);
  }
  assert.equal(await read(b), null);
  assert.equal(await run(db, 'position'), 'P');
});

test('missing final message, wrong count and transport error roll back', async () => {
  await sync([[node(a)]], 'P', {full:true});
  await assert.rejects(sync([[node(b)]], null, {full:true}), /Incomplete answer/);
  await assert.rejects(sync([[node(b)]], null, {last:() => ({position:'Q', items:2})}), /Incomplete answer/);
  const last = () => { throw Error('transport_lost'); };
  await assert.rejects(sync([[{deletedNode:a}]], null, {last}), /transport_lost/);
  assert.deepEqual(await read(a), node(a).node);
  assert.equal(await read(b), null);
  assert.equal(await run(db, 'position'), 'P');
});

test('a timeout rolls back a stalled sync and releases a queued read', async () => {
  await sync([[node(a)]], 'P', {full:true});
  let pending;
  function last() {
    pending = read(a);
    return new Promise((_, reject) => setTimeout(() => reject(Error('stalled')), 30));
  }
  await assert.rejects(sync([[node(b)]], null, {full:true, last}), /stalled/);
  assert.deepEqual(await pending, node(a).node);
  assert.equal(await read(b), null);
  assert.equal(await run(db, 'position'), 'P');
});

test('incompatible table shape requires deletion of the whole store', async t => {
  const memory = db;
  const path = await mkdtemp(resolve(tmpdir(), 'weft-copy-'));
  t.after(async () => {
    await db.close();
    await rm(path, {recursive:true, force:true});
    db = memory;
  });
  db = new PGlite(path);
  await run(db, 'schema');
  await sync([[node(a)]], 'P');
  await db.query("UPDATE copy_position SET format = '1'");
  await run(db, 'schema');
  await assert.rejects(run(db, 'position'), /format_mismatch/);
  await db.exec('ALTER TABLE copy_nodes DROP COLUMN address');
  await db.close();
  db = new PGlite(path);
  await assert.rejects(run(db, 'schema'), /column "address" does not exist/);
  await db.close();
  await rm(path, {recursive:true});
  db = new PGlite(path);
  await run(db, 'schema');
  assert.equal(await sync([[node(b)]], 'new'), null);
  assert.equal(await read(a), null);
  assert.deepEqual(await read(b), node(b).node);
});

test('300 nodes and 1600 links with a queued read', async t => {
  const keys = Array.from({length:300}, (_, i) => address(String(i%2), String(i)));
  const links = Array.from({length:1600}, (_, i) => link(String(i), keys[i%300], keys[(i+1)%300]));
  const parts = [links.slice(0,500), links.slice(500,1000), links.slice(1000), keys.map(k => node(k))];
  let pending;
  const start = performance.now();
  await sync(parts, 'bench', {full:true, started() {
    const queued = performance.now();
    pending = read(keys[0]).then(value => ({value, elapsed:performance.now()-queued}));
  }});
  const elapsed = performance.now()-start;
  const result = await pending;
  assert.deepEqual(result.value, node(keys[0]).node);
  assert.equal((await neighbors(keys[0],'both')).length, 11);
  const counts = await db.query('SELECT (SELECT count(*) FROM copy_nodes) AS nodes, (SELECT count(*) FROM copy_links) AS links');
  assert.deepEqual(counts.rows, [{nodes:300, links:1600}]);
  t.diagnostic(`full ${elapsed.toFixed(1)} ms, queued node read ${result.elapsed.toFixed(1)} ms`);
});

test('long key, first spelling and reordered JSON fields', async () => {
  const key = address('alpha', Array.from({length:1500}, (_,i) => String(i*i)).join(''));
  key.key.push({kind:'decimal', text:'1.00'});
  await sync([[node(key)]], 'P', {full:true});
  const reordered = {key:key.key.map(({kind,text}) => ({text,kind})), type:key.type};
  assert.deepEqual(await read(reordered), node(key).node);
  await sync([[{deletedNode:reordered}]], 'Q');
  assert.equal(await read(key), null);
});

test('bad part, changed program and missing results fail closed', () => {
  const request = {protocol:'weft-copy/0.1', operation:'copy.apply', input:{items:[node(a), {}]}};
  assert.equal(JSON.parse(wasm.compile_truss_copy_json(json(request))).outcome, 'refused');
  const program = compile('clear');
  const results = {statements:program.statements.map(() => ({rows:[]}))};
  const check = rows => JSON.parse(wasm.check_truss_copy_json(json(program), json(rows)));
  assert.equal(check({statements:[]}).outcome, 'error');
  program.statements[0].sql += ' ';
  assert.equal(check(results).outcome, 'error');
});
