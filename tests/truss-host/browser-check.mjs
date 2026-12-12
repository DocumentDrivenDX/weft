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
    if (path !== root && !path.startsWith(root + sep)) throw new Error('path escape');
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
      const raw = item.name === 'not_a_truss_operation'
        ? wasm.call_truss_host_json(item.name, JSON.stringify(item.input))
        : item.name.startsWith('check_')
          ? wasm[item.name](JSON.stringify(item.input.program), JSON.stringify(item.input.results))
          : wasm[item.name](JSON.stringify(item.input));
      const value = JSON.parse(raw);
      if (item.programProtocol && value.program?.protocol !== item.programProtocol) throw Error(`${item.id}: protocol`);
      for (const [key, field] of [['expectedOutcome', 'outcome'], ['expectedCode', 'code'], ['expectedClass', 'class']]) {
        if (item[key] && value[field] !== item[key]) throw Error(`${item.id}: ${field}`);
      }
      if (item.programProtocol) {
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
