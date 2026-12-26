// The traffic of a `node:http` server (server.ts), byte for byte: the same requests go over raw
// sockets to the server in Node and to the one `trioxide native` compiles.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, writeFileSync } from 'node:fs';
import { connect } from 'node:net';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';

const here = import.meta.dirname;
const repo = path.resolve(here, '../../..');
const out = path.join(here, '../.out/http');
const servers = [];

async function start(command, args) {
  const child = spawn(command, args, { env: { ...process.env, PORT: '0' }, stdio: ['ignore', 'pipe', 'pipe'] });
  const server = { child, stdout: '', stderr: '' };
  child.stderr.on('data', (chunk) => (server.stderr += chunk));
  child.stdout.on('data', (chunk) => (server.stdout += chunk));
  await Promise.race([
    once(child.stdout, 'data'),
    once(child, 'exit').then(([code]) => assert.fail(`exited with ${code}: ${server.stderr}`)),
  ]);
  server.port = JSON.parse(server.stdout).port;
  return server;
}

before(async () => {
  let trioxide = process.env.TRIOXIDE_BIN;
  if (!trioxide) {
    execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
    trioxide = path.join(repo, 'target/debug/trioxide');
  }
  mkdirSync(out, { recursive: true });
  writeFileSync(path.join(out, 'package.json'), '{ "type": "module" }');
  const source = path.join(here, 'server.ts');
  writeFileSync(path.join(out, 'server.js'), execFileSync(trioxide, ['strip', '--root', here, source]));
  execFileSync(trioxide, ['native', source, '--root', here, '-o', path.join(out, 'server')], { stdio: 'inherit' });
  servers.push(await start(process.execPath, [path.join(out, 'server.js')]));
  servers.push(await start(path.join(out, 'server'), []));
});
after(() => servers.forEach(({ child }) => child.kill()));

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Sends `parts` over one connection, waiting where a part is a number of milliseconds or what the
 * server has to have sent, and returns all that comes back until the server closes the
 * connection. A part `null` ends the client's side, and `false` cuts the connection.
 */
async function exchange({ port }, parts) {
  const socket = connect({ port, host: '127.0.0.1', allowHalfOpen: true });
  const received = [];
  socket.on('data', (chunk) => received.push(chunk));
  socket.on('error', () => {});
  const closed = Promise.race([once(socket, 'close'), once(socket, 'end')]).then(() => 'closed');
  const receive = async (text) => {
    const deadline = AbortSignal.timeout(2000);
    while (!text.test(Buffer.concat(received).toString())) await once(socket, 'data', { signal: deadline });
  };
  for (const part of parts) {
    if (typeof part === 'number') await sleep(part);
    else if (part instanceof RegExp) await receive(part);
    else if (part === null) socket.end();
    else if (part === false) socket.destroy();
    else socket.write(part);
  }
  const how = await Promise.race([closed, sleep(2000).then(() => 'still open')]);
  socket.destroy();
  const text = Buffer.concat(received).toString();
  return { how, text: text.replace(/^Date: .{29}\r$/gm, 'Date: now\r') };
}

async function same(...parts) {
  const [node, native] = await Promise.all(servers.map((server) => exchange(server, parts)));
  assert.deepEqual(native, node);
  return native.text;
}

const get = (target, headers = '') => `GET ${target} HTTP/1.1\r\nHost: a\r\n${headers}\r\n`;
const last = 'Connection: close\r\n';
const post = (target, body, headers = '') =>
  `POST ${target} HTTP/1.1\r\nHost: a\r\n${headers}Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`;
const chunked = (target, body, headers = '') =>
  `POST ${target} HTTP/1.1\r\nHost: a\r\n${headers}Transfer-Encoding: chunked\r\n\r\n${body}`;

/** Requests that need nothing but their own connection. */
const traffic = {
  'a request': [get('/', last)],
  'an idle connection': [get('/')],
  'HTTP/1.0': ['GET / HTTP/1.0\r\n\r\n'],
  'HTTP/1.0 with keep-alive': ['GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n'],
  'HTTP/1.0 with a body of unknown length': ['GET /chunks HTTP/1.0\r\n\r\n'],
  'a request in pieces': ['GE', 5, 'T / HT', 5, 'TP/1.1\r\nHo', 5, 'st: a\r', 5, '\nConnection: close\r\n\r', 5, '\n'],
  'requests one after another': [get('/'), 20, get('/chunks'), 20, get('/', last)],
  'pipelined requests': [get('/order?ms=30') + get('/order?ms=1') + get('/', last)],
  'pipelined bodies': [post('/inspect', 'one') + chunked('/inspect', '3\r\ntwo\r\n0\r\n\r\n') + post('/inspect', 'three', last)],
  'what a request holds': [get('/inspect?a=%20b', 'X-A: 1\r\nx-a: 2\r\nCookie: a=1\r\nCookie: b=2\r\nUser-Agent: x\r\nUser-Agent: y\r\nX-Empty:\r\nX-Space:  v  \r\n' + last)],
  'a chunked body': [chunked('/inspect', '5;ext=1\r\nhello\r\n', last), 5, '6\r\n wor', 5, 'ld\r\n0\r\nX-T: 1\r\nx-t: 2\r\n\r\n'],
  'a body with a length': [post('/inspect', 'héllo', last)],
  'a response of chunks': [get('/chunks', last)],
  'a HEAD request': [`HEAD /chunks HTTP/1.1\r\nHost: a\r\n\r\n`, 20, `HEAD / HTTP/1.1\r\nHost: a\r\n${last}\r\n`],
  'a length and a message': [get('/length', last)],
  'headers of a response': [get('/headers', last)],
  ...Object.fromEntries([0, 1, 2, 3, 4, 5, 6].map((choice) => [
    `a response that says how it is sent, ${choice}`,
    [get('/framing', `X-Choice: ${choice}\r\n${last}`)],
  ])),
  'wrong uses of a response': [get('/wrong', last)],
  'a pipeline': [post('/upper', 'make this loud', last)],
  'a body nobody reads': [post('/ignore', 'x'.repeat(100_000)), 20, get('/', last)],
  trailers: [get('/trailers', last)],
  'no date': [get('/no-date')],
  'no content': [get('/empty'), 20, get('/not-modified', last)],
  'informational responses': [get('/informed', last)],
  'an error in a handler': [get('/throw'), 20, post('/reject', 'x'), 20, get('/nowhere', last)],
  'a destroyed response': [get('/destroy')],
  'a large response': [get('/large', last)],
  'expect continue': [chunked('/inspect', '', 'Expect: 100-continue\r\n' + last), 20, '2\r\nhi\r\n0\r\n\r\n'],
  'a refused expectation': [chunked('/', '', 'Expect: 100-continue\r\nX-Refuse: 1\r\n' + last), 20, '0\r\n\r\n'],
  'an unknown expectation': [get('/', 'Expect: more\r\n' + last)],
  'an upgrade': [get('/', 'Connection: Upgrade\r\nUpgrade: echo\r\n') + 'first', /first;/, 'second', /second;/, null],
  'CONNECT': ['CONNECT a.example:443 HTTP/1.1\r\nHost: a.example:443\r\n\r\n'],
  'an end after the request': [get('/'), 20, null],
  'an absolute target': [get('http://b.example/inspect?x', last)],
  'OPTIONS *': [`OPTIONS * HTTP/1.1\r\nHost: a\r\n${last}\r\n`],
};

/** What isn't HTTP, or only nearly: request smuggling starts with accepting it. */
const malformed = {
  nonsense: 'nonsense\r\n\r\n',
  'TLS': Buffer.from('16030100a5010000a10303', 'hex'),
  'an unknown method': 'FETCH / HTTP/1.1\r\nHost: a\r\n\r\n',
  'a method in lower case': 'get / HTTP/1.1\r\nHost: a\r\n\r\n',
  'an unknown version': 'GET / HTTP/3.0\r\nHost: a\r\n\r\n',
  'no host': 'GET / HTTP/1.1\r\n\r\n',
  'a header without a colon': 'GET / HTTP/1.1\r\nHost: a\r\nbad\r\n\r\n',
  'a space before the colon': 'GET / HTTP/1.1\r\nHost: a\r\nContent-Length : 5\r\n\r\nhello',
  'a control character in a value': 'GET / HTTP/1.1\r\nHost: a\r\nX: a\x01b\r\n\r\n',
  'a length and chunks': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n',
  'chunks and a length': 'POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n',
  'two lengths': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello',
  'a length that is no number': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5x\r\n\r\nhello',
  'a negative length': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: -5\r\n\r\nhello',
  'a length with a plus': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: +5\r\n\r\nhello',
  'a huge length': 'POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 99999999999999999999999\r\n\r\nhello',
  'another transfer encoding': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip\r\n\r\nhello',
  'chunked before another encoding': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked, gzip\r\n\r\n0\r\n\r\n',
  'a chunk size that is no number': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n',
  'a chunk longer than its size': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhello\r\n0\r\n\r\n',
  'a chunk size with 0x': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n0x5\r\nhello\r\n0\r\n\r\n',
  'chunks with bare line feeds': 'POST /inspect HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5\nhello\n0\n\n',
  'a bare carriage return': 'GET / HTTP/1.1\r\nHost: a\rX: b\r\n\r\n',
  'a folded header': 'GET / HTTP/1.1\r\nHost: a\r\nX: a\r\n b\r\n\r\n',
  'headers that are too large': `GET / HTTP/1.1\r\nHost: a\r\nX: ${'x'.repeat(20_000)}\r\n\r\n`,
  'a target that is too large': `GET /${'x'.repeat(20_000)} HTTP/1.1\r\nHost: a\r\n\r\n`,
  'a space in the target': 'GET /a b HTTP/1.1\r\nHost: a\r\n\r\n',
  'data after a last request': 'GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\nGET / HTTP/1.1\r\n\r\n',
  'only line feeds': 'GET / HTTP/1.1\nHost: a\nConnection: close\n\n',
};

describe('a server compiled by trioxide native', () => {
  describe('answers as in Node', { concurrency: 8 }, () => {
    for (const [name, parts] of Object.entries(traffic)) test(name, () => same(...parts));
  });

  describe('refuses what Node refuses', { concurrency: 8 }, () => {
    for (const [name, text] of Object.entries(malformed)) test(name, () => same(text));
  });

  describe('times out as Node does', { concurrency: 4 }, () => {
    test('a head that never ends', async () => assert.match(await same('GET / HTTP/1.1\r\n'), /408/));
    test('a body that never ends', async () => assert.match(await same(post('/inspect', '').replace('0\r', '9\r')), /408/));
    test('a silent connection', () => same());
  });

  test('tells handlers what happened to a connection', async () => {
    await same(get('/log', last));
    await same(get('/slow'), 50, false);
    await same(get('/events', last));
    await same(post('/upper', 'cut').replace('3\r', '9\r'), 50, false);
    await sleep(50);
    assert.match(await same(get('/log', last)), /closed false/);
  });

  test('closes', async () => {
    const exits = servers.map(({ child }) => once(child, 'exit'));
    await Promise.all([same(get('/stop')), ...exits]);
    assert.deepEqual(await exits[1], [0, null]);
    const [node, native] = servers.map(({ stdout }) => stdout.replace(/"port":\d+/, ''));
    assert.equal(native, node);
    assert.equal(servers[1].stderr, '');
  });
});
