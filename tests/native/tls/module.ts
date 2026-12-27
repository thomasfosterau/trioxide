// `node:tls`: servers and clients in one program, over sockets and over other streams.

import { X509Certificate, createHash } from 'node:crypto';
import { connect as connectTcp, createServer as createTcpServer, type AddressInfo, type Server } from 'node:net';
import { Duplex } from 'node:stream';
import tls, {
  checkServerIdentity, connect, createSecureContext, createServer, SecureContext, TLSSocket,
  type ConnectionOptions, type PeerCertificate, type TlsOptions,
} from 'node:tls';

const env = process.env as Record<string, string>;
const { CA, CERT, EC_CERT, EC_KEY, KEY, LOCKED_KEY, OTHER_CERT, OTHER_KEY, PERSON, PERSON_KEY, SELF, SELF_KEY } = env;
const identity = { key: KEY, cert: CERT };
type Failure = Error & { code?: string };

function show(...values: unknown[]): void {
  console.log(...values);
}

const pause = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 40));

const described = (error: unknown): string => {
  const { name, code, message } = error as Failure;
  // OpenSSL's messages have the number of a thread and places in its source.
  return `${name} ${code} ${/^ERR_(OS)?SSL|^EPROTO/.test(code ?? '') ? '' : message}`;
};

async function listen(server: Server): Promise<number> {
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return (server.address() as AddressInfo).port;
}

/** A server that says back what it gets, with one connection at a time. The last function waits until
 * so many connections are over for the server too. */
async function serve(
  options: TlsOptions, onSecure?: (socket: TLSSocket) => void,
): Promise<[Server, number, unknown[], (count: number) => Promise<void>]> {
  const log: unknown[] = [];
  let ended = 0;
  const server = createServer(options, (socket) => {
    onSecure?.(socket);
    log.push(['secure', socket.authorized, socket.authorizationError, socket.servername, socket.alpnProtocol]);
    socket.on('data', (data) => log.push(String(data)));
    socket.on('error', (error) => log.push(described(error)));
    socket.on('close', () => ended++);
    socket.pipe(socket);
  });
  server.on('tlsClientError', (error) => {
    log.push(`refused ${described(error)}`);
    ended++;
  });
  const isOver = async (count: number) => {
    while (ended < count) await pause();
  };
  return [server, await listen(server), log, isOver];
}

/** Connects, says something and returns what comes back. */
async function talk(options: ConnectionOptions, onSecure?: (socket: TLSSocket) => void): Promise<string> {
  const socket = connect({ host: '127.0.0.1', servername: 'localhost', ca: CA, ...options });
  let answer = '';
  try {
    await new Promise<void>((resolve, reject) => {
      socket.on('error', reject);
      socket.on('close', () => resolve());
      socket.on('data', (data) => (answer += data));
      socket.on('secureConnect', () => {
        onSecure?.(socket);
        setTimeout(() => socket.end(), 30);
      });
      socket.write('hello');
    });
  } catch (error) {
    return described(error);
  }
  return `${answer} ${socket.authorized} ${socket.authorizationError} ${socket.alpnProtocol}`;
}

async function attempt(
  name: string, serverOptions: TlsOptions, clients: ConnectionOptions[],
  onClient?: (socket: TLSSocket) => void, onServer?: (socket: TLSSocket) => void,
): Promise<void> {
  const [server, port, log, isOver] = await serve(serverOptions, onServer);
  for (const [index, client] of clients.entries()) {
    show(name, await talk({ port, ...client }, onClient));
    await isOver(index + 1);
    show(...log.splice(0));
  }
  await new Promise((resolve) => server.close(resolve));
}

/** What a certificate says, and those of its issuers. */
function chain(certificate: PeerCertificate): unknown[] {
  const seen: unknown[] = [];
  let own = certificate as PeerCertificate & { issuerCertificate?: PeerCertificate };
  for (;;) {
    seen.push(Object.keys(own).join(), own.subject, own.issuer, own.subjectaltname, own.bits, own.fingerprint256);
    if (own.issuerCertificate === undefined || own.issuerCertificate === own) break;
    own = own.issuerCertificate as typeof own;
  }
  seen.push(own.issuerCertificate === own);
  return seen;
}

function aboutConnection(socket: TLSSocket): void {
  const kind = socket.getEphemeralKeyInfo() as { type?: string } | null;
  // Node's newest way to exchange keys has no name there.
  const type = socket.getProtocol() === 'TLSv1.3' ? undefined : kind && kind.type;
  show(socket.getProtocol(), socket.getCipher(), type, socket.isSessionReused());
  show(chain(socket.getPeerCertificate(true) as PeerCertificate), Object.keys(socket.getPeerCertificate()));
  show((socket.getCertificate() as PeerCertificate).subject);
  show(socket.getPeerX509Certificate()?.subject, socket.getX509Certificate()?.subject);
}

await attempt('plain', identity, [
  {}, { maxVersion: 'TLSv1.2' }, { servername: '' }, { servername: undefined, host: 'localhost' },
  { ciphers: 'TLS_CHACHA20_POLY1305_SHA256' }, { ciphers: 'ECDHE-RSA-CHACHA20-POLY1305', maxVersion: 'TLSv1.2' },
  { ciphers: 'AES256:!SHA', maxVersion: 'TLSv1.2' }, { ca: SELF }, { ca: undefined }, { servername: 'wrong.example' },
  { servername: 'wrong.example', rejectUnauthorized: false }, { cert: PERSON, key: PERSON_KEY },
], aboutConnection);
await attempt('elliptic', { key: EC_KEY, cert: EC_CERT, minVersion: 'TLSv1.3' }, [{}, { maxVersion: 'TLSv1.2' }], aboutConnection);
await attempt('locked', { key: LOCKED_KEY, passphrase: 'secret', cert: CERT }, [{}]);
await attempt('suites', { ...identity, ciphers: 'ECDHE-RSA-AES256-GCM-SHA384:ECDHE-RSA-AES128-GCM-SHA256', maxVersion: 'TLSv1.2' }, [
  {}, { ciphers: 'ECDHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384' }, { ciphers: 'ECDHE-RSA-CHACHA20-POLY1305' },
], (socket) => show(socket.getCipher()));

// Client certificates
const person = { cert: PERSON, key: PERSON_KEY };
const asks = { ...identity, ca: [CA], requestCert: true };
await attempt('asks', { ...asks, rejectUnauthorized: false }, [person, { cert: SELF, key: SELF_KEY }, {}], undefined, aboutConnection);
await attempt('insists', asks, [person, { secureContext: createSecureContext({ ...person, ca: CA }) }]);

// Whose certificate it is, by the program
const checks: Record<string, NonNullable<ConnectionOptions['checkServerIdentity']>> = {
  fine: (host, certificate) => (show(host, chain(certificate)), undefined),
  refuses: (host) => Object.assign(new Error(`not ${host}`), { code: 'NO' }),
  plain: () => new Error('no code'),
  same: checkServerIdentity,
};
for (const [name, check] of Object.entries(checks)) {
  await attempt(`check ${name}`, identity, [
    { checkServerIdentity: check }, { checkServerIdentity: check, servername: 'other' },
    { checkServerIdentity: check, rejectUnauthorized: false }, { checkServerIdentity: check, ca: SELF },
  ]);
}

// Certificates and protocols that callbacks choose
const other = createSecureContext({ key: OTHER_KEY, cert: OTHER_CERT });
const chooses: TlsOptions['SNICallback'] = (name, done) => {
  if (name === 'other.example') setTimeout(() => done(null, other), 10);
  else if (name === 'bad.example') done(new Error('no such host'));
  else if (name === 'thrown.example') throw new Error('thrown');
  else if (name === 'wrong.example') done(null, {} as SecureContext);
  else done(null);
};
const names = ['other.example', 'localhost', 'bad.example', 'thrown.example', ''];
await attempt('names', { ...identity, SNICallback: chooses }, names.map((servername) => ({ servername, rejectUnauthorized: false })),
  (socket) => show(socket.getPeerCertificate().subject.CN), (socket) => show((socket.getCertificate() as PeerCertificate).subject.CN));
await attempt('protocols', {
  ...identity,
  ALPNCallback: ({ servername, protocols }) => {
    show(servername, protocols);
    return protocols.includes('invalid') ? 'x' : protocols.find((it) => it.startsWith('b'));
  },
}, [{ ALPNProtocols: ['a', 'b1', 'b2'] }, { ALPNProtocols: ['a'] }, {}, { ALPNProtocols: ['invalid'] }]);
await attempt('own order', { ...identity, ALPNProtocols: ['one', 'two'] }, [
  { ALPNProtocols: ['two', 'one'] }, { ALPNProtocols: Buffer.from('\x03two') }, { ALPNProtocols: ['three'] }, {},
]);

// Key material that both sides have
{
  let own = '';
  const material = (socket: TLSSocket) => socket.exportKeyingMaterial(20, 'label', Buffer.from('context')).toString('hex');
  await attempt('material', identity, [{}, { maxVersion: 'TLSv1.2' }],
    (socket) => socket.once('data', () => show(material(socket) === own, own.length)), (socket) => (own = material(socket)));
}

// A connection that becomes secure once both sides agree, as in SMTP
{
  const log: unknown[] = [];
  const server = createTcpServer((socket) => {
    socket.once('data', (data) => {
      log.push(String(data));
      const secure = new TLSSocket(socket, { isServer: true, secureContext: createSecureContext(identity) });
      secure.on('secure', () => log.push(['secure', secure.authorized, secure.remoteAddress === socket.remoteAddress]));
      secure.on('data', (more) => (log.push(String(more)), secure.end(`echo ${more}`)));
      secure.on('close', () => log.push(['closed', socket.destroyed]));
      socket.write('go ahead');
    });
  });
  const port = await listen(server);
  const socket = connectTcp(port, '127.0.0.1');
  socket.write('STARTTLS');
  await new Promise((resolve) => socket.once('data', resolve));
  show(await talk({ socket }), socket.destroyed);
  await pause();
  show(log.splice(0), socket.bytesRead > 100);
  // Before it's connected
  const early = connectTcp(port, '127.0.0.1');
  early.on('connect', () => early.write('x'));
  early.once('data', () => {
    const secure = new TLSSocket(early);
    secure.write('hi');
    secure.on('secure', () => (show('client', secure.authorized), setTimeout(() => secure.end(), 30)));
    secure.on('data', (data) => show(String(data)));
  });
  await new Promise((resolve) => early.on('close', resolve));
  await pause();
  show(log);
  server.close();
}

// Streams that aren't sockets, and TLS in TLS
class Side extends Duplex {
  other?: Side;
  override _read(): void {}
  override _write(chunk: Buffer, _encoding: string, callback: () => void): void {
    setImmediate(() => (this.other!.push(chunk), callback()));
  }
  override _final(callback: () => void): void {
    this.other!.push(null);
    callback();
  }
}
{
  const [near, far] = [new Side(), new Side()];
  [near.other, far.other] = [far, near];
  const outer = new TLSSocket(far as never, { isServer: true, ...identity });
  const inner = new TLSSocket(outer, { isServer: true, key: EC_KEY, cert: EC_CERT });
  let length = 0;
  inner.on('data', (data: Buffer) => (length += data.length));
  inner.on('end', () => inner.end(`got ${length}`));
  const first = connect({ socket: near as never, ca: CA, servername: 'localhost' });
  const second = connect({ socket: first, ca: CA, servername: 'localhost' }, () => show('both are secure', second.getCipher().name));
  second.end('x'.repeat(300_000));
  let answer = '';
  for await (const data of second) answer += data;
  show(answer, near.destroyed, first.remoteAddress);
}

// Other ways to connect, and what goes wrong
{
  const [server, port] = await serve(identity);
  const options = { ca: CA, servername: 'localhost' };
  for (const start of [
    (done: () => void) => connect(port, '127.0.0.1', options, done),
    (done: () => void) => connect(port, { ...options, host: '127.0.0.1' }, done),
    (done: () => void) => connect({ ...options, host: '127.0.0.1', port }, done),
  ]) {
    const socket: TLSSocket = await new Promise((resolve) => {
      const own = start(() => resolve(own));
    });
    show(socket.authorized, socket.encrypted, socket.remotePort === port);
    socket.destroy();
    show(socket.getPeerCertificate(), socket.getProtocol(), socket.getCipher());
  }
  server.close();
  const silent = createTcpServer((socket) => void socket.end());
  show(await talk({ port: await listen(silent) }));
  silent.close();
}

// A WebSocket over TLS, whose authority is one that the user trusts
{
  const server = createServer({ ...identity, ALPNProtocols: ['http/1.1'] }, (socket) => {
    show(socket.servername, socket.alpnProtocol);
    socket.once('data', (data) => {
      const key = /sec-websocket-key: (.*)\r/i.exec(String(data))![1]!;
      const accept = createHash('sha1').update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
      const head = ['HTTP/1.1 101 X', 'Upgrade: websocket', 'Connection: upgrade', `Sec-WebSocket-Accept: ${accept}`];
      socket.write(`${head.join('\r\n')}\r\n\r\n\x81\x05hello\x88\0`, 'latin1');
      setTimeout(() => socket.end(), 20);
    });
  });
  const port = await listen(server);
  for (const host of ['localhost', '127.0.0.1']) {
    const socket = new WebSocket(`wss://${host}:${port}`);
    socket.onmessage = ({ data, origin }) => show(data, origin === `wss://${host}:${port}`);
    socket.onerror = (event) => show((event as ErrorEvent).message);
    await new Promise((resolve) => (socket.onclose = (event) => (show(event.code, event.wasClean), resolve(0))));
  }
  server.close();
}

const attempts: (() => unknown)[] = [
  () => createSecureContext({ key: KEY, cert: OTHER_CERT }),
  () => createSecureContext({ key: 'x', cert: 'y' }),
  () => createSecureContext({ minVersion: 'x' as never }),
  () => createSecureContext({ ciphers: 'x' }),
  () => createSecureContext({ ciphers: 1 as never }),
  () => createServer({ ALPNProtocols: ['x'], ALPNCallback: () => 'x' }),
  () => createServer({ SNICallback: 1 as never }),
  () => connect({ port: 1, checkServerIdentity: 1 as never }),
  () => new TLSSocket(new Side() as never, { isServer: true }).exportKeyingMaterial(1, 'x', Buffer.alloc(0)),
  () => createSecureContext() instanceof SecureContext,
  () => Object.keys(createSecureContext()),
];
for (const action of attempts) {
  try {
    show(action());
  } catch (error) {
    show(described(error));
  }
}

const certificate = (subjectaltname?: string, CN?: string | string[]) => ({ subject: { CN }, subjectaltname }) as PeerCertificate;
for (const [host, own] of [
  ['a.example.com', certificate('DNS:*.example.com, DNS:b')], ['A.Example.com.', certificate('DNS:*.example.com')],
  ['a.b.example.com', certificate('DNS:*.example.com')], ['b', certificate('DNS:*, DNS:b*')], ['x.com', certificate('DNS:*.com')],
  ['foobar.a.com', certificate('DNS:f*r.a.com')], ['fr.a.com', certificate('DNS:f**r.a.com')], ['a', certificate(undefined, 'a')],
  ['a', certificate(undefined, ['b', 'a'])], ['a', certificate('IP Address:1.1.1.1', 'a')], ['a', certificate('DNS:b', 'a')],
  ['a', certificate()], ['1.1.1.1', certificate('IP Address:1.1.1.1')], ['1.1.1.1', certificate('DNS:1.1.1.1', '1.1.1.1')],
  ['::1', certificate('IP Address:0:0:0:0:0:0:0:1')], ['[::1]', certificate('IP Address:0:0:0:0:0:0:0:1')],
  ['::2', certificate('IP Address:0:0:0:0:0:0:0:1, IP Address:2001:DB8:0:0:1:0:0:1, IP Address:2.2.2.2')],
  ['evil', certificate('DNS:"a\\u002c DNS:evil"')], ['b', certificate('DNS:"a\\u002c x", DNS:b')], ['b', certificate('DNS:"a')],
  ['xn--a.b.com', certificate('DNS:xn--*.b.com')], ['b', certificate('DNS:"b\\q"')], ['b', certificate('DNS:a,DNS:b')],
  ['a..com', certificate('DNS:a..com')], ['', certificate('DNS:a')],
] as const) {
  try {
    const error = checkServerIdentity(host, own) as (Failure & { reason: string; host: string; cert: unknown }) | undefined;
    show(host, error && [error.code, error.message, error.reason, error.host, error.cert === own]);
  } catch (error) {
    show(host, described(error));
  }
}

const out: { ALPNProtocols?: Buffer } = {};
(tls as unknown as { convertALPNProtocols(list: string[], out: object): void }).convertALPNProtocols(['h2', 'http/1.1'], out);
show(out, tls.DEFAULT_MIN_VERSION, tls.DEFAULT_MAX_VERSION, tls.DEFAULT_ECDH_CURVE, tls.CLIENT_RENEG_LIMIT, tls.DEFAULT_CIPHERS);
show(tls.getCiphers().includes('tls_aes_128_gcm_sha256'), tls.rootCertificates.length > 100, Object.isFrozen(tls.rootCertificates));
show(tls.rootCertificates.every((it) => new X509Certificate(it).issuer !== ''), tls.getCACertificates('extra').length);
show(tls.getCACertificates().at(-1) === tls.getCACertificates('extra')[0], tls.rootCertificates[0]?.slice(0, 28));
try {
  createSecureContext({ key: LOCKED_KEY, cert: CERT, passphrase: 'wrong' });
} catch (error) {
  // What OpenSSL says depends on what the key looks like then.
  show((error as Failure).code?.startsWith('ERR_OSSL_'));
}

// Over a Unix socket, which has a path but no name to check.
const path = `/tmp/trioxide-tls-${process.pid}.sock`;
const local = createServer(identity, (socket) => {
  show('path', socket.remoteAddress, socket.address(), socket.servername);
  socket.pipe(socket);
});
await new Promise<void>((resolve) => local.listen(path, resolve));
show(await talk({ host: undefined, path }), local.address() === path);
show(await talk({ host: undefined, path, servername: undefined }));
await new Promise((resolve) => local.close(resolve));
show(await talk({ host: undefined, path }).then((error) => error.replace(path, 'PATH')));
