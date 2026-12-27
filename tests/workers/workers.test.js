// Compiles the Worker in `worker/` to a workers-rs project (`trioxide native --target workers`),
// builds it as `wrangler` does, and has workerd, the runtime of Cloudflare Workers, run it and the
// original with its types stripped. Both have to answer every request alike.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.
// Set WORKER_BUILD to use a `worker-build` that is installed; otherwise cargo installs it in `.out`.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { FormData, Miniflare, Response } from 'miniflare';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../..');
const source = path.join(here, 'worker');
const project = path.join(here, '.out/worker');

/** What both answer. */
const REQUESTS = [
  '/text',
  '/none',
  '/request?a=1&b=%20',
  ['/request', { method: 'PUT', headers: { 'x-test': 'ä', 'content-type': 'text/own' }, body: 'a body' }],
  ['/request', { method: 'DELETE', redirect: 'manual' }],
  '/response',
  '/empty',
  '/redirect',
  '/visits',
  '/visits',
  ['/clone', { method: 'POST', body: 'twice' }],
  '/fetch',
  ['/fetch/pass', { method: 'POST', body: 'passed on', headers: { 'x-test': 'kept' } }],
  '/service',
  ['/json', { method: 'POST', body: '{"name":"ada","tags":["a","b"]}' }],
  ['/json', { method: 'POST', body: 'not JSON' }],
  ['/form', { method: 'POST', body: new URLSearchParams({ a: '1', b: 'ü' }) }],
  ['/form', { method: 'POST', body: multipart() }],
  '/form/made',
  ['/bytes', { method: 'POST', body: Uint8Array.from({ length: 100_000 }, (_, at) => at % 251) }],
  ['/blob', { method: 'POST', body: 'blob' }],
  ['/blob/stored', { method: 'POST', body: 'blob' }],
  '/stream',
  ['/stream/pass', { method: 'POST', body: 'through' }],
  ['/stream/upper', { method: 'POST', body: 'shout'.repeat(10_000) }],
  '/stream/later',
  ['/stream/tee', { method: 'POST', body: 'tee' }],
  '/rewriter',
  ['/crypto/digest', { method: 'POST', body: 'digest' }],
  '/crypto/hmac',
  '/crypto/random',
  '/timers',
  '/environment',
  '/date',
  '/now',
  '/deep',
  '/text',
  '/error',
  '/abort',
  '/cache',
  '/kv',
  '/kv/stream',
  '/r2',
  '/r2/list',
  '/d1',
  ['/node/buffer', { method: 'POST', body: 'ä buffer' }],
  '/node/buffer/sent',
  '/node/process',
  '/node/storage',
  '/node/crypto',
  '/node/events',
  ['/node/stream', { method: 'POST', body: 'a stream' }],
  ['/node/stream/web', { method: 'POST', body: 'a web stream' }],
  '/node/zlib',
  '/node/text',
  '/node/assert',
  '/node/others',
  '/object',
  '/object/again',
  '/object/sql',
  '/object/fetch',
  '/object/error',
  '/object/copies',
  '/object/callback',
  '/object/alarm',
  '/object/id',
  '/entrypoint',
  '/entrypoint/fetch',
  '/entrypoint/exports',
  '/stub',
  '/socket',
  '/socket/client',
  '/socket/status',
  '/stream/fixed',
  ['/stream/identity', { method: 'POST', body: 'unchanged' }],
];

function multipart() {
  const form = new FormData();
  form.set('field', 'value');
  form.set('file', new File(['contents'], 'a.txt', { type: 'text/plain' }));
  return form;
}

let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

/** The `worker-build` that the project's own configuration asks for. */
function workerBuild() {
  if (process.env.WORKER_BUILD) return process.env.WORKER_BUILD;
  const [, version] = /worker-build@(\S+)/.exec(readFileSync(path.join(project, 'wrangler.toml'), 'utf8'));
  const root = path.join(here, '.out/tools', version);
  const program = path.join(root, 'bin/worker-build');
  if (!existsSync(program)) {
    execFileSync('cargo', ['install', '--quiet', '--locked', `worker-build@${version}`, '--root', root], { stdio: 'inherit' });
  }
  return program;
}

/** The modules in directories of `root`, as Miniflare takes them. `read` gives their text. */
function modulesIn(root, directories, read) {
  const files = directories.flatMap((own) =>
    readdirSync(path.join(root, own), { recursive: true, withFileTypes: true }));
  const modules = {};
  for (const { parentPath, name } of files.filter((file) => file.isFile())) {
    const file = path.join(parentPath, name);
    const own = path.relative(root, file);
    if (own.includes('.tmp')) continue;
    if (name.endsWith('.wasm')) modules[own] = { type: 'wasm', contents: new Uint8Array(readFileSync(file)) };
    else if (/\.(ts|m?js)$/.test(name)) modules[own.replace(/\.ts$/, '.js')] = { type: 'esm', contents: read(file) };
  }
  return { mainModule: 'src/index.js', modulesRoot: root, modules };
}

/** What `fetch` reaches. */
async function upstream(request) {
  const { pathname, search } = new URL(request.url);
  if (pathname === '/slow') await new Promise((resolve) => setTimeout(resolve, 200));
  if (pathname === '/pass') {
    return new Response(`${request.method} ${await request.text()} ${request.headers.get('x-test')}`, {
      status: 202,
      statusText: 'Passed',
      headers: { 'x-upstream': 'yes' },
    });
  }
  const seen = { method: request.method, search, test: request.headers.get('x-test'), body: await request.text() };
  return Response.json(seen, { status: 203 });
}

const OTHER = `export default {
  fetch: (request) => new Response(request.url + ' ' + request.headers.get('x-test'), { headers: { 'x-other': '1' } }),
};`;

function run(manifest) {
  const compatibilityDate = '2026-12-01';
  return new Miniflare({
    // Otherwise it looks for the details of this machine's connection.
    cf: false,
    workers: [
      {
        config: {
          name: 'worker',
          compatibilityDate,
          manifest,
          env: {
            NAME: { type: 'text', value: 'World' },
            SETTINGS: { type: 'json', value: { retries: 3, hosts: ['a', 'b'] } },
            KV: { type: 'kv', id: 'kv' },
            BUCKET: { type: 'r2', name: 'bucket' },
            DB: { type: 'd1', id: 'db' },
            QUEUE: { type: 'queue', name: 'messages' },
            OTHER: { type: 'worker', worker: 'other' },
            COUNTER: { type: 'durable-object', worker: 'worker', exportName: 'Counter' },
            ROOM: { type: 'durable-object', worker: 'worker', exportName: 'Room' },
            ACCOUNTS: { type: 'worker', worker: 'worker', exportName: 'Accounts' },
          },
          exports: {
            Counter: { type: 'durable-object', storage: 'sqlite' },
            Room: { type: 'durable-object', storage: 'sqlite' },
          },
          triggers: [{ type: 'queue', name: 'messages', maxBatchTimeout: 0.05 }],
        },
        dev: { outboundService: { type: 'fetcher', handler: upstream } },
      },
      {
        config: {
          name: 'other',
          compatibilityDate,
          manifest: { mainModule: 'index.js', modulesRoot: '/', modules: { 'index.js': { type: 'esm', contents: OTHER } } },
        },
      },
    ],
  });
}

let original;
let compiled;

before(async () => {
  rmSync(project, { recursive: true, force: true });
  execFileSync(trioxide, ['native', '--target', 'workers', path.join(source, 'src/index.ts'), '-o', project], { stdio: 'inherit' });
  // Outside of the project, so that cargo's directory survives the next run.
  const env = { ...process.env, CARGO_TARGET_DIR: path.join(here, '.out/target') };
  execFileSync(workerBuild(), ['--release'], { cwd: project, env, stdio: ['ignore', 'ignore', 'inherit'] });
  original = run(modulesIn(source, ['src'], (file) => execFileSync(trioxide, ['strip', file], { encoding: 'utf8' })));
  compiled = run(modulesIn(project, ['src', 'build'], (file) => readFileSync(file, 'utf8')));
  await Promise.all([original.ready, compiled.ready]);
});

after(() => Promise.all([original?.dispose(), compiled?.dispose()]));

/** What a client sees of an answer. */
async function answer(worker, url, init) {
  const response = await worker.dispatchFetch(`https://worker.example${url}`, { redirect: 'manual', ...init });
  const body = Buffer.from(await response.arrayBuffer()).toString('latin1');
  const headers = [...response.headers].filter(([name]) => name !== 'date');
  return { status: response.status, statusText: response.statusText, headers, body };
}

for (const request of REQUESTS) {
  const [url, init] = typeof request === 'string' ? [request] : request;
  test(`${init?.method ?? 'GET'} ${url}`, async () => {
    const [expected, actual] = await Promise.all([answer(original, url, init), answer(compiled, url, init)]);
    assert.deepEqual(actual, expected);
  });
}

/** A client of a WebSocket, and what it hears. */
async function connect(worker, url) {
  const { status, headers, webSocket } = await worker.dispatchFetch(`https://worker.example${url}`, {
    headers: { upgrade: 'websocket' },
  });
  assert.ok(webSocket, `${url} answered ${status} without a socket`);
  const heard = [status, headers.get('x-socket')];
  let wake;
  const hear = (line) => {
    heard.push(line);
    wake?.();
  };
  webSocket.addEventListener('message', ({ data }) => hear(typeof data === 'string' ? data : [...new Uint8Array(data)]));
  webSocket.addEventListener('close', ({ code, reason }) => hear(`closed ${code} ${reason}`));
  webSocket.accept();
  return {
    heard,
    webSocket,
    async until(count) {
      while (heard.length < count) {
        await new Promise((resolve, reject) => {
          wake = resolve;
          setTimeout(reject, 5000, new Error(`heard only ${JSON.stringify(heard)}`)).unref();
        });
      }
    },
  };
}

/** Has both do something and compares what that returns. */
async function compare(action) {
  const [expected, actual] = await Promise.all([action(original), action(compiled)]);
  assert.deepEqual(actual, expected);
}

test('a WebSocket', () => compare(async (worker) => {
  const { heard, until, webSocket } = await connect(worker, '/socket');
  webSocket.send('hello');
  webSocket.send(Uint8Array.of(1, 2, 3));
  await until(4);
  webSocket.send('bye');
  await until(6);
  return heard;
}));

test('WebSockets of a Durable Object', () => compare(async (worker) => {
  const ada = await connect(worker, '/socket/room?name=ada');
  const bob = await connect(worker, '/socket/room?name=bob');
  ada.webSocket.send('hello');
  await Promise.all([ada.until(3), bob.until(3)]);
  bob.webSocket.send(new Uint8Array(10));
  await Promise.all([ada.until(4), bob.until(4)]);
  bob.webSocket.send('ping');
  await bob.until(5);
  bob.webSocket.close(4000, 'enough');
  await ada.until(5);
  return [ada.heard, bob.heard.slice(0, 5)];
}));

test('an error that nothing catches', async () => {
  // Miniflare answers with the error and its stack.
  const answers = await Promise.all([original, compiled].map((worker) => answer(worker, '/uncaught')));
  for (const { status, body } of answers) {
    assert.equal(status, 500);
    assert.match(body, /TypeError: not caught/);
  }
});

test('queues, scheduled events and what goes on after the answer', async () => {
  const seen = async (worker) => {
    await answer(worker, '/queue');
    await answer(worker, '/wait-until');
    const { scheduled } = await worker.getWorker();
    await scheduled({ cron: '* * * * *', scheduledTime: new Date(1000) });
    const deadline = Date.now() + 5000;
    for (;;) {
      const { body } = await answer(worker, '/history');
      const lines = body.trim().split('\n').sort();
      if (lines.length === 4 || Date.now() > deadline) return lines;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  };
  const [expected, actual] = await Promise.all([seen(original), seen(compiled)]);
  assert.equal(expected.length, 4, expected.join('\n'));
  assert.deepEqual(actual, expected);
});
