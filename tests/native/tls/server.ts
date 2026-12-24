// Servers of `node:https`. Prints their ports, and what happened to them once asked for `/quit`.

import type { IncomingMessage, ServerResponse } from 'node:http';
import https, { createServer, Server, type ServerOptions } from 'node:https';
import type { AddressInfo } from 'node:net';
import type { TLSSocket } from 'node:tls';

const { CA, CERT, EC_CERT, EC_KEY, KEY, OTHER_CERT, OTHER_KEY, SELF, SELF_KEY } = process.env as Record<string, string>;
const log: unknown[] = [];

async function answer(request: IncomingMessage, response: ServerResponse): Promise<void> {
  let length = 0;
  for await (const chunk of request) length += (chunk as Buffer).length;
  const socket = request.socket as TLSSocket;
  const { encrypted, authorized, authorizationError, alpnProtocol } = socket;
  const about = [
    request.method, request.url, length, encrypted, authorized, authorizationError, alpnProtocol,
    socket.servername, socket.getProtocol(),
  ];
  response.setHeader('Date', 'today');
  if (request.url === '/renew') plain.setSecureContext({ key: SELF_KEY, cert: SELF });
  if (request.url === '/quit') setTimeout(quit, 20);
  response.end(request.url === '/big' ? 'x'.repeat(2_000_000) : JSON.stringify(about));
}

const plain = createServer({ key: KEY, cert: CERT }, answer);
plain.on('upgrade', (_request, socket, head) => {
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n${head}`);
  socket.pipe(socket);
});
const asking = createServer({ key: KEY, cert: CERT, ca: CA, requestCert: true, rejectUnauthorized: false }, answer);
const strict = createServer({ key: KEY, cert: CERT, ca: [CA, SELF], requestCert: true }, answer);
const both = createServer({ key: [KEY, EC_KEY], cert: [CERT, Buffer.from(EC_CERT)] }, answer);
const hosts = createServer({ key: KEY, cert: CERT });
hosts.on('request', answer);
hosts.addContext('*.example', { key: OTHER_KEY, cert: OTHER_CERT });
const old = createServer({ key: KEY, cert: CERT, maxVersion: 'TLSv1.2', ALPNProtocols: ['x', 'http/1.1'] }, answer);
const empty = createServer(answer);
const servers = { plain, asking, strict, both, hosts, old, empty };

const ports: Record<string, number> = {};
for (const [name, server] of Object.entries(servers)) {
  server.on('secureConnection', () => log.push(`${name} secure`));
  server.on('tlsClientError', (error, socket) => {
    const { code, message } = error as Error & { code: string };
    log.push(`${name} ${code} ${code.startsWith('ERR_SSL') ? '' : message} ${(socket as TLSSocket).encrypted}`);
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  ports[name] = (server.address() as AddressInfo).port;
}
console.log(JSON.stringify(ports));

function quit(): void {
  for (const server of Object.values(servers)) {
    server.close();
    server.closeAllConnections();
  }
  for (const entry of log) console.log(entry);
  console.log(plain instanceof Server, plain instanceof https.Server, plain.timeout, plain.keepAliveTimeout);
  for (const options of [
    { key: KEY, cert: OTHER_CERT }, { key: 'x', cert: 'y' }, 1 as never, { minVersion: 'x' as never },
    { headersTimeout: 2, requestTimeout: 1 }, { handshakeTimeout: 'x' as never },
  ] satisfies ServerOptions[]) {
    try {
      createServer(options);
      console.log('no error');
    } catch (error) {
      const { name, code, message } = error as Error & { code: string };
      console.log(name, code, code.includes('OSSL') ? '' : message);
    }
  }
  try {
    plain.addContext('', {});
  } catch (error) {
    console.log((error as Error).message);
  }
}
