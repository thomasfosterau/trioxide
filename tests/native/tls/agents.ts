// The agents of `node:https`: how they tell connections apart, which ones they use again, and the
// options that `node:tls` refuses.

import http from 'node:http';
import https, { Agent, createServer, get, type RequestOptions, Server } from 'node:https';
import { type AddressInfo, connect, Server as NetServer } from 'node:net';
import { Duplex } from 'node:stream';
import tls, { type TlsOptions } from 'node:tls';

const { CERT: cert, KEY: key, CA: ca } = process.env as Record<string, string>;
type Failure = Error & { code?: string };
type Named = { getName(options?: object): string };

function attempt(title: string, run: () => unknown): void {
  try {
    console.log(title, run());
  } catch (error) {
    const { name, code, message } = error as Failure;
    console.log(title, name, code, message.split('\n')[0]);
  }
}

function classes(): void {
  console.log(Object.keys(https).sort(), https.Agent === Agent);
  console.log(new Agent() instanceof http.Agent, Agent.prototype.constructor.name, Agent.length);
  console.log(Server.prototype instanceof tls.Server, Server.prototype instanceof NetServer);
  const agent = new Agent({ keepAlive: true, maxCachedSessions: 1 });
  const { defaultPort, protocol, maxCachedSessions, maxSockets } = agent as unknown as Record<string, unknown>;
  console.log(defaultPort, protocol, maxCachedSessions, maxSockets);
  const call = https.Server as unknown as (options: object) => unknown;
  attempt('without new', () => call({}) instanceof Server);
  const kept = https.globalAgent;
  https.globalAgent = agent;
  console.log(https.globalAgent === agent);
  https.globalAgent = kept;
  attempt('protocol', () => get('http://localhost/'));
}

function names(): void {
  const agent = new Agent() as unknown as Named;
  const context = {};
  const all: (object | undefined)[] = [
    undefined, { host: 'x', port: 1, family: 6, servername: 'x' }, { host: 'x', servername: 'y', socketPath: '/z' },
    { key: 'a' }, { key: 'a', passphrase: 'zz' }, { key: ['a', Buffer.from('b')] },
    { key: [{ pem: 'a', passphrase: 'q' }, { pem: Buffer.from('b') }], passphrase: 's' },
    { pfx: 'a', passphrase: 'q' }, { pfx: [{ buf: 'a', passphrase: 'q' }, 'b'] }, { cert: Buffer.from('abc') },
    { ca: [], crl: null }, { sigalgs: 'z', rejectUnauthorized: false, ALPNProtocols: ['h2', 'x'] },
    { secureContext: context }, { secureContext: {} }, { secureContext: context }, { ALPNProtocols: new Uint8Array(2) },
  ];
  for (const options of all) console.log(agent.getName(options));
}

function options(): void {
  const all: [string, unknown][] = [
    ['key', 1], ['key', 'x'], ['key', key], ['cert', 1], ['cert', 'x'], ['cert', cert], ['ciphers', 1], ['minVersion', 'x'],
    ['sessionTimeout', 'x'], ['ticketKeys', 'x'], ['ticketKeys', Buffer.alloc(3)], ['ticketKeys', Buffer.alloc(48)],
    ['sessionIdContext', 1], ['SNICallback', 1], ['handshakeTimeout', 'x'],
  ];
  for (const [name, value] of all) {
    attempt(name, () => typeof tls.createServer({ [name]: value } as TlsOptions));
    attempt(name, () => typeof createServer({ [name]: value } as TlsOptions));
  }
  const convert = (tls as unknown as { convertALPNProtocols(list: string[], out: object): void }).convertALPNProtocols;
  const out = {};
  convert(['a', 'bc'], out);
  console.log(out);
  attempt('protocols', () => convert(['x', 'y'.repeat(256)], out));
}

async function again(): Promise<void> {
  const server = createServer({ key, cert }, (request, response) => response.end(request.url));
  server.on('clientError', (error: Failure, socket) => {
    console.log(error.code);
    socket.destroy();
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address() as AddressInfo;
  const agent = new Agent({ keepAlive: true });
  const checkServerIdentity = () => undefined;
  const all: RequestOptions[] = [
    {}, {}, { checkServerIdentity }, { checkServerIdentity }, {}, { rejectUnauthorized: true }, { lookup() {} },
    { checkServerIdentity: tls.checkServerIdentity }, { agent: false },
  ];
  for (const own of all) {
    await new Promise<void>((resolve) => {
      const request = get({ port, host: '127.0.0.1', servername: 'localhost', ca, agent, ...own }, (response) => {
        response.resume().on('end', () => {
          console.log(Object.keys(own), request.reusedSocket);
          resolve();
        });
      });
    });
  }
  // Something that isn't TLS.
  const socket = connect(port, '127.0.0.1', () => socket.write('GET / HTTP/1.1\r\n\r\n'));
  await new Promise((resolve) => socket.on('data', () => {}).on('error', () => {}).on('close', resolve));
  agent.destroy();
  await new Promise((resolve) => server.close(resolve));
}

/** Both sides of a connection over streams that aren't sockets. */
async function overStreams(): Promise<void> {
  const sides: Duplex[] = [];
  for (const other of [1, 0]) {
    sides.push(new Duplex({
      read() {},
      write(chunk, _encoding, callback) {
        sides[other]!.push(chunk);
        callback();
      },
      final(callback) {
        sides[other]!.push(null);
        callback();
      },
    }));
  }
  const secureContext = tls.createSecureContext({ key, cert });
  const server = new tls.TLSSocket(sides[0]!, { isServer: true, secureContext, ALPNProtocols: ['zz', 'yy'] });
  server.on('data', (data) => {
    console.log('server', String(data), server.alpnProtocol, (server as { servername?: string }).servername);
    server.end('bye');
  });
  const client = tls.connect({ socket: sides[1]!, ca, servername: 'localhost', ALPNProtocols: ['yy'] }, () => {
    console.log('client', client.authorized, client.alpnProtocol, client.getProtocol());
    client.write('hi');
  });
  await new Promise((resolve) => client.on('data', (data) => console.log('client', String(data))).on('end', resolve));
}

classes();
names();
options();
await again();
await overStreams();
