import {createServer} from 'node:http';
import {readFile, writeFile} from 'node:fs/promises';
import {basename, join, resolve, sep} from 'node:path';
import {createRequire} from 'node:module';

const [moduleDirectory, transcriptPath, outputPath, playwrightPath = 'playwright'] = process.argv.slice(2);
if (!moduleDirectory || !transcriptPath || !outputPath) throw new Error('module directory, transcript, output required');
const {chromium} = createRequire(import.meta.url)(playwrightPath);
const root = resolve(moduleDirectory);
const server = createServer(async (request, response) => {
  try {
    const path = resolve(root, `.${new URL(request.url, 'http://localhost').pathname}`);
    if (path === root) return response.end('<!doctype html>');
    if (!path.startsWith(root + sep)) throw new Error('path escape');
    const body = await readFile(path);
    response.setHeader('content-type', path.endsWith('.wasm') ? 'application/wasm' : 'text/javascript');
    response.end(body);
  } catch {
    response.statusCode = 404;
    response.end();
  }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const browser = await chromium.launch({headless: true});
try {
  const page = await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const transcript = JSON.parse(await readFile(transcriptPath, 'utf8'));
  const result = await page.evaluate(async ({transcript, moduleFile}) => {
    const wasm = await import(moduleFile);
    await wasm.default();
    if (wasm.truss_host_protocol() !== transcript.protocol) throw Error('WASM protocol mismatch');
    for (const item of transcript.cases) {
      if (['installation.install', 'module_access.grant', 'catalog.accept'].includes(item.input.operation)) {
        for (const name of [item.name, item.name.replace('compile_', 'check_')]) {
          if (name in wasm || JSON.parse(wasm.call_truss_host_json(name, '{}')).code !== 'unknown_operation') {
            throw Error(`${name} exposed in browser`);
          }
        }
        continue;
      }
      const raw = item.name === 'not_a_truss_operation'
        ? wasm.call_truss_host_json(item.name, JSON.stringify(item.input))
        : item.name.startsWith('check_')
          ? item.name === 'check_truss_graph_changes_row_json'
            ? wasm[item.name](JSON.stringify(item.input.program), JSON.stringify(item.input.state), JSON.stringify(item.input.row))
            : wasm[item.name](JSON.stringify(item.input.program), JSON.stringify(item.input.results))
          : wasm[item.name](JSON.stringify(item.input));
      const value = JSON.parse(raw);
      if (item.programProtocol && value.program?.protocol !== item.programProtocol) throw Error(`${item.id}: protocol`);
      if (item.expectedObligations && JSON.stringify(value.program.obligations) !== JSON.stringify(item.expectedObligations)) {
        throw Error(`${item.id}: obligations`);
      }
      for (const [key, field] of [['expectedOutcome', 'outcome'], ['expectedCode', 'code'], ['expectedClass', 'class']]) {
        if (item[key] && value[field] !== item[key]) throw Error(`${item.id}: ${field}`);
      }
      if (item.responseSha256) {
        const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(raw));
        const hex = Array.from(new Uint8Array(digest), n => n.toString(16).padStart(2, '0')).join('');
        if (hex !== item.responseSha256) throw Error(`${item.id}: response bytes`);
      }
      if (item.programProtocol && item.name === 'compile_truss_installation_inspect_json') {
        const checked = JSON.parse(wasm.call_truss_host_json('check_truss_installation_inspect_json', JSON.stringify({
          program: value.program,
          results: {statements: [{rows: [['false', null, null, null, null, null, null]]}]},
        })));
        if (checked.outcome !== 'ok') throw Error(`${item.id}: check pair`);
      }
    }
    return {protocol: transcript.protocol, cases: transcript.cases.length};
  }, {transcript, moduleFile: `http://127.0.0.1:${server.address().port}/${basename(join(root, 'weft_wasm.js'))}`});
  await writeFile(outputPath, JSON.stringify({browser: browser.version(), ...result}) + '\n');
  console.log(JSON.stringify({browser: browser.version(), ...result}));
} finally {
  await browser.close();
  server.close();
}
