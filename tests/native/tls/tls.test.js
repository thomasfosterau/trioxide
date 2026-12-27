// `fetch` of `https:` URLs and `node:https`: programs compiled by `trioxide native` against Node,
// with servers whose certificates are right and wrong.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { Agent, createServer, request } from 'node:https';
import { connect as connectTcp, createServer as createTcpServer } from 'node:net';
import path from 'node:path';
import { after, before, test as testWith } from 'node:test';
import { connect } from 'node:tls';
import { setTimeout } from 'node:timers/promises';
import { promisify } from 'node:util';

const here = import.meta.dirname;
const repo = path.resolve(here, '../../..');
const out = path.join(here, '../.out/tls');
const run = promisify(execFile);
const servers = [];

/** So that what hangs fails instead of using up the time of the CI job. Building has no such limit. */
const timeout = 60_000;
const test = (name, check) => testWith(name, { timeout: 2 * timeout }, check);

function openssl(...args) {
  execFileSync('openssl', args, { cwd: out, stdio: 'pipe' });
}

/** A certificate for a host, by our own authority or by itself. */
function certify(name, host, isSigned, algorithm = ['rsa:2048']) {
  const key = ['-newkey', ...algorithm, '-nodes', '-keyout', `${name}.key`, '-subj', `/CN=${host}`];
  if (isSigned) {
    openssl('req', ...key, '-out', `${name}.csr`);
    writeFileSync(path.join(out, `${name}.ext`), `subjectAltName=DNS:${host}`);
    openssl(
      'x509', '-req', '-in', `${name}.csr`, '-CA', 'ca.pem', '-CAkey', 'ca.key', '-CAcreateserial',
      '-out', `${name}.pem`, '-extfile', `${name}.ext`,
    );
  } else {
    openssl('req', '-x509', ...key, '-out', `${name}.pem`, '-addext', `subjectAltName=DNS:${host}`);
  }
}

async function listen(server) {
  servers.push(server);
  server.listen(0);
  await once(server, 'listening');
  return `https://localhost:${server.address().port}`;
}

function serve(name, options = {}) {
  const read = (extension) => readFileSync(path.join(out, `${name}.${extension}`));
  return listen(createServer({ key: read('key'), cert: read('pem'), ...options }, (request, response) => {
    const { socket, httpVersion, headers, url } = request;
    response.setHeader('x-connection', [httpVersion, socket.getProtocol(), socket.alpnProtocol, socket.servername].join());
    if (url === '/redirect') response.writeHead(302, { location: '/big' });
    const body = url === '/big' ? 'x'.repeat(3_000_000) : JSON.stringify({ ...headers, host: '' });
    // Node resets the connection ("Parse Error: Paused") if more of a request arrives while the answer
    // waits to be sent.
    request.on('end', () => response.end(body)).resume();
  }));
}

let urls;

before(async () => {
  let trioxide = process.env.TRIOXIDE_BIN;
  if (!trioxide) {
    execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
    trioxide = path.join(repo, 'target/debug/trioxide');
  }
  mkdirSync(out, { recursive: true });
  writeFileSync(path.join(out, 'package.json'), '{ "type": "module" }');
  await Promise.all(['client', 'request', 'server', 'module', 'options', 'agents', 'http2'].map(async (name) => {
    const source = path.join(here, `${name}.ts`);
    writeFileSync(path.join(out, `${name}.js`), (await run(trioxide, ['strip', '--root', here, source])).stdout);
    await run(trioxide, ['native', source, '--root', here, '-o', path.join(out, name)]);
  }));

  certify('ca', 'Test CA', false);
  certify('localhost', 'localhost', true);
  certify('other', 'other.example', true);
  certify('self', 'localhost', false);
  certify('person', 'someone', true);
  certify('elliptic', 'localhost', true, ['ec', '-pkeyopt', 'ec_paramgen_curve:P-384']);
  openssl('pkcs8', '-topk8', '-in', 'localhost.key', '-passout', 'pass:secret', '-out', 'locked.key');
  const right = await serve('localhost');
  urls = [
    `${right}/`, `${right}/big`, `${right}/redirect`, right.replace('localhost', '127.0.0.1'),
    await serve('localhost', { maxVersion: 'TLSv1.2' }),
    await serve('localhost', { minVersion: 'TLSv1', maxVersion: 'TLSv1.1' }),
    await serve('other'),
    await serve('self'),
    await listen(createTcpServer((socket) => socket.on('error', () => {}).end('plain text\r\n'))),
    await listen(createTcpServer((socket) => socket.on('error', () => {}).end())),
    await serve('elliptic', { ciphers: 'TLS_CHACHA20_POLY1305_SHA256', ecdhCurve: 'P-256' }),
  ];
});
after(() => servers.forEach((server) => {
  server.closeAllConnections?.();
  server.close();
}));

async function compare(ca, name = 'client', own = {}) {
  const env = { ...process.env, URLS: urls.join(' '), NODE_EXTRA_CA_CERTS: ca, NODE_NO_WARNINGS: '1', ...own };
  const [node, native] = await Promise.all([
    run(process.execPath, [path.join(out, `${name}.js`)], { env, timeout }),
    run(path.join(out, name), { env, timeout }),
  ]);
  assert.equal(native.stdout, node.stdout);
  return node.stdout.split('\n');
}

test('certificates of an authority that the user trusts', async () => {
  const lines = await compare(path.join(out, 'ca.pem'));
  assert.match(lines[0], /^200 1\.1,TLSv1\.3,http\/1\.1,localhost /);
  assert.match(lines[4], /TLSv1\.2/);
  assert.match(lines[10], /^200 1\.1,TLSv1\.3/);
});

test('certificates of an unknown authority', async () => {
  const lines = await compare('');
  assert.match(lines[0], /UNABLE_TO_VERIFY_LEAF_SIGNATURE/);
});

test('node:https', async () => {
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const asking = createServer(
    {
      key: read('localhost.key'), cert: read('localhost.pem'), ca: read('ca.pem'),
      requestCert: true, rejectUnauthorized: false,
    },
    ({ socket }, response) => response.end(`${socket.getPeerCertificate().subject?.CN} ${socket.authorized}`),
  );
  // Its last second is the one in which it's made.
  openssl('x509', '-in', 'self.pem', '-signkey', 'self.key', '-days', '0', '-out', 'expired.pem');
  copyFileSync(path.join(out, 'self.key'), path.join(out, 'expired.key'));
  const env = {
    EXPIRED: await serve('expired'), EXPIRED_CA: read('expired.pem'), ASKING: await listen(asking), CA: read('ca.pem'), SELF: read('self.pem'), CERT: read('person.pem'),
    KEY: read('person.key'),
  };
  await setTimeout(1100);
  const lines = await compare('', 'request', env);
  assert.match(lines[0], /^200 /);
  assert.ok(lines.includes('someone true'));
  await compare('', 'request', { ...env, NODE_TLS_REJECT_UNAUTHORIZED: '0' });
});

/** Everything that a server sends, or its error. */
async function talk(socket, data) {
  let all = '';
  socket.setEncoding('latin1').on('data', (chunk) => (all += chunk));
  const failed = new Promise((resolve) => socket.on('error', ({ code }) => resolve(code)));
  socket.write(data);
  return Promise.race([failed, new Promise((resolve) => socket.on('close', () => resolve(all)))]);
}

/** What a client sees of the servers of `server.ts`, and what they say themselves. */
async function visit(command, args) {
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const env = {
    ...process.env, CA: read('ca.pem'), CERT: read('localhost.pem'), KEY: read('localhost.key'),
    EC_CERT: read('elliptic.pem'), EC_KEY: read('elliptic.key'), OTHER_CERT: read('other.pem'),
    OTHER_KEY: read('other.key'), SELF: read('self.pem'), SELF_KEY: read('self.key'),
  };
  const child = spawn(command, args, { env, timeout, stdio: ['ignore', 'pipe', 'inherit'] });
  const closed = once(child, 'close');
  let stdout = '';
  child.stdout.setEncoding('utf8').on('data', (chunk) => (stdout += chunk));
  while (!stdout.includes('\n')) await once(child.stdout, 'data');
  const ports = JSON.parse(stdout.split('\n')[0]);
  const seen = [];
  const ask = async (name, options = {}, body = undefined) => {
    const own = request({
      host: '127.0.0.1', port: ports[name], servername: 'localhost', rejectUnauthorized: false, agent: false, ...options,
    });
    own.end(body);
    try {
      const [response] = await once(own, 'response');
      const { CN } = response.socket.getPeerCertificate().subject;
      const { asn1Curve } = response.socket.getPeerCertificate();
      const { statusCode, headers } = response;
      let text = '';
      for await (const chunk of response) text += chunk;
      seen.push([name, statusCode, headers, CN, asn1Curve, text.length, text.slice(0, 200), own.reusedSocket]);
    } catch ({ code }) {
      seen.push([name, code]);
    }
    // For the server to notice.
    await setTimeout(20);
  };
  const agent = new Agent({ keepAlive: true });
  await ask('plain', { agent });
  await ask('plain', { agent, method: 'POST', path: '/big' }, 'y'.repeat(1_000_000));
  await ask('plain', { agent, path: '/again' });
  agent.destroy();
  await ask('plain', { maxVersion: 'TLSv1.2' });
  await ask('plain', { servername: '' });
  await ask('plain', { ALPNProtocols: ['http/1.1'] });
  await ask('plain', { ALPNProtocols: ['h2'] });
  const person = { cert: read('person.pem'), key: read('person.key') };
  const self = { cert: read('self.pem'), key: read('self.key') };
  for (const maxVersion of ['TLSv1.3', 'TLSv1.2']) {
    for (const name of ['asking', 'strict']) {
      for (const identity of [person, self, {}]) await ask(name, { ...identity, maxVersion });
    }
  }
  for (const servername of ['localhost', 'a.example', 'a.b.example', 'example']) {
    await ask('hosts', { servername });
  }
  await ask('both');
  await ask('both', { maxVersion: 'TLSv1.2', ciphers: 'ECDHE-ECDSA-AES128-GCM-SHA256' });
  await ask('both', { maxVersion: 'TLSv1.2', ciphers: 'ECDHE-RSA-AES128-GCM-SHA256' });
  await ask('old', { ALPNProtocols: ['http/1.1', 'x'] });
  await ask('old', { minVersion: 'TLSv1.3' });
  await ask('empty');
  const { plain: port } = ports;
  const secure = () => connect({ port, host: '127.0.0.1', rejectUnauthorized: false });
  const raw = () => connectTcp(port, '127.0.0.1');
  for (const [socket, data] of [
    [raw(), 'GET / HTTP/1.1\r\n\r\n'],
    [raw(), 'nonsense that is long enough'],
    [secure(), 'nonsense\r\n\r\n'],
    [secure(), 'GET /last HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n'],
  ]) {
    const answer = await talk(socket, data);
    // The alerts of a server that gives up aren't always the same.
    seen.push(answer.startsWith('HTTP') ? answer : '');
    await setTimeout(20);
  }
  raw().end();
  await setTimeout(50);
  const upgraded = secure();
  upgraded.on('data', (chunk) => String(chunk).endsWith('ping') && upgraded.end());
  setTimeout(100).then(() => upgraded.write('ping'));
  seen.push(await talk(upgraded, 'GET / HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n'));
  await ask('plain', { path: '/renew' });
  await ask('plain');
  await ask('plain', { path: '/quit' });
  const [code] = await closed;
  // What the server says of two connections can come in either order.
  return { seen, code, lines: stdout.split('\n').slice(1).sort() };
}

test('servers of node:https', async () => {
  const [node, native] = await Promise.all([
    visit(process.execPath, [path.join(out, 'server.js')]),
    visit(path.join(out, 'server'), []),
  ]);
  assert.deepEqual(native, node);
  assert.equal(node.code, 0);
  assert.equal(node.seen[0][1], 200);
});

test('node:tls', async () => {
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const lines = await compare(path.join(out, 'ca.pem'), 'module', {
    CA: read('ca.pem'), CERT: read('localhost.pem'), KEY: read('localhost.key'), LOCKED_KEY: read('locked.key'),
    EC_CERT: read('elliptic.pem'), EC_KEY: read('elliptic.key'), OTHER_CERT: read('other.pem'),
    OTHER_KEY: read('other.key'), PERSON: read('person.pem'), PERSON_KEY: read('person.key'), SELF: read('self.pem'),
    SELF_KEY: read('self.key'),
  });
  assert.equal(lines[0], 'TLSv1.3 {');
});

/** Lists of revoked certificates by our authority: one that is good and one that is too old soon. */
function revoke(name) {
  writeFileSync(path.join(out, 'authority.cnf'), `[ca]
default_ca = own
[own]
database = ./index.txt
crlnumber = ./number
default_md = sha256
default_crl_days = 30
crl_extensions = extensions
[extensions]
authorityKeyIdentifier = keyid
`);
  writeFileSync(path.join(out, 'index.txt'), '');
  writeFileSync(path.join(out, 'number'), '01');
  const authority = ['ca', '-config', 'authority.cnf', '-keyfile', 'ca.key', '-cert', 'ca.pem'];
  openssl(...authority, '-revoke', `${name}.pem`);
  openssl(...authority, '-gencrl', '-out', 'crl.pem');
  openssl(...authority, '-gencrl', '-crlsec', '1', '-out', 'old-crl.pem');
}

test('the rarer options of node:tls', async () => {
  certify('revoked', 'localhost', true);
  revoke('revoked');
  const pack = (name, ...args) => openssl('pkcs12', '-export', '-in', 'localhost.pem', '-out', `${name}.pfx`, ...args);
  const [key, secret] = [['-inkey', 'localhost.key'], ['-passout', 'pass:secret']];
  pack('all', ...key, '-certfile', 'ca.pem', ...secret);
  pack('open', ...key, '-passout', 'pass:');
  pack('old', ...key, '-legacy', ...secret);
  pack('no-key', '-nokeys', ...secret);
  // Until the short list is too old.
  await setTimeout(2100);
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const encoded = (name) => readFileSync(path.join(out, `${name}.pfx`), 'base64');
  const lines = await compare('', 'options', {
    CA: read('ca.pem'), CERT: read('localhost.pem'), KEY: read('localhost.key'), REVOKED: read('revoked.pem'),
    REVOKED_KEY: read('revoked.key'), CRL: read('crl.pem'), OLD_CRL: read('old-crl.pem'), PFX: encoded('all'),
    OPEN_PFX: encoded('open'), OLD_PFX: encoded('old'), NO_KEY_PFX: encoded('no-key'),
  });
  assert.match(lines[0], /Failed to parse CRL/);
  assert.ok(lines.includes('https undefined true'));
});

test('agents and options of node:https', async () => {
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const env = { CA: read('ca.pem'), CERT: read('localhost.pem'), KEY: read('localhost.key') };
  const lines = await compare('', 'agents', env);
  assert.ok(lines.includes("[ 'checkServerIdentity' ] false"));
});

test('node:http2 over TLS', async () => {
  const read = (name) => readFileSync(path.join(out, name), 'utf8');
  const file = path.join(out, 'file.txt');
  writeFileSync(file, 'some text\n'.repeat(20_000));
  const env = { CA: read('ca.pem'), CERT: read('localhost.pem'), KEY: read('localhost.key'), FILE: file };
  const lines = await compare('', 'http2', env);
  assert.ok(lines.includes('403 text/plain 187'), lines.join('\n'));

  // Each side in Node and compiled.
  const commands = { node: [process.execPath, [path.join(out, 'http2.js')]], native: [path.join(out, 'http2'), []] };
  const visitWith = async ([server, serverArgs], [client, clientArgs]) => {
    const own = { ...process.env, ...env, NODE_NO_WARNINGS: '1' };
    const child = spawn(server, serverArgs, { env: { ...own, SERVE: '1' }, timeout, stdio: ['pipe', 'pipe', 'inherit'] });
    const closed = once(child, 'close');
    let served = '';
    child.stdout.setEncoding('utf8').on('data', (chunk) => (served += chunk));
    while (!served.includes('\n')) await once(child.stdout, 'data');
    const [port, ...rest] = served.split('\n');
    assert.deepEqual(rest, ['']);
    const { stdout } = await run(client, clientArgs, { env: { ...own, VISIT: `https://localhost:${port}` }, timeout });
    child.stdin.end();
    await closed;
    return { seen: stdout.split('\n'), served: served.split('\n').slice(1) };
  };
  const expected = await visitWith(commands.node, commands.node);
  assert.match(expected.seen[0], /^true true h2 true TLSv1\.3/);
  for (const [server, client] of [['node', 'native'], ['native', 'node'], ['native', 'native']]) {
    assert.deepEqual(await visitWith(commands[server], commands[client]), expected, `${server} and ${client}`);
  }
});
