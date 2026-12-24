// `fetch` of `https:` URLs and `node:https`: programs compiled by `trioxide native` against Node,
// with servers whose certificates are right and wrong.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:https';
import { createServer as createTcpServer } from 'node:net';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { setTimeout } from 'node:timers/promises';
import { promisify } from 'node:util';

const here = import.meta.dirname;
const repo = path.resolve(here, '../../..');
const out = path.join(here, '../.out/tls');
const run = promisify(execFile);
const servers = [];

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
    response.end(url === '/big' ? 'x'.repeat(3_000_000) : JSON.stringify({ ...headers, host: '' }));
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
  await Promise.all(['client', 'request'].map(async (name) => {
    const source = path.join(here, `${name}.ts`);
    writeFileSync(path.join(out, `${name}.js`), (await run(trioxide, ['strip', '--root', here, source])).stdout);
    await run(trioxide, ['native', source, '--root', here, '-o', path.join(out, name)]);
  }));

  certify('ca', 'Test CA', false);
  certify('localhost', 'localhost', true);
  certify('other', 'other.example', true);
  certify('self', 'localhost', false);
  certify('elliptic', 'localhost', true, ['ec', '-pkeyopt', 'ec_paramgen_curve:P-384']);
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
    run(process.execPath, [path.join(out, `${name}.js`)], { env }),
    run(path.join(out, name), { env }),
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
  certify('person', 'someone', true);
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
