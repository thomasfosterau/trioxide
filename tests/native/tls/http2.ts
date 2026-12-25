// `node:http2` over TLS: a server, what a client sees of one, and mistakes on both sides.

import { once } from 'node:events';
import { closeSync, openSync } from 'node:fs';
import { open } from 'node:fs/promises';
import * as http2 from 'node:http2';
import type { ClientHttp2Session, IncomingHttpHeaders, ServerHttp2Stream } from 'node:http2';
import * as https from 'node:https';
import type { AddressInfo } from 'node:net';
import { text } from 'node:stream/consumers';
import { connect } from 'node:tls';

const { CA: ca, CERT: cert, KEY: key, FILE: file = '' } = process.env;

const shown = (headers: IncomingHttpHeaders) =>
  JSON.stringify({ ...headers, ...(headers.date && { date: 'some' }), ...(headers['last-modified'] && { 'last-modified': 'some' }) });

function respond(stream: ServerHttp2Stream, path: string) {
  stream.on('error', (error: any) => console.log(path, error.code, error.message));
  switch (path) {
    case '/echo':
      stream.respond({ 'x-end': String(stream.endAfterHeaders) });
      stream.pipe(stream);
      break;
    case '/large':
      stream.respond();
      stream.end(Buffer.alloc(2_000_000, 'large'));
      break;
    case '/file':
      stream.respondWithFile(file, { 'content-type': 'text/plain' }, {
        statCheck(stat, headers) {
          headers['last-modified'] = stat.mtime.toUTCString();
          headers['x-size'] = stat.size;
        },
      });
      break;
    case '/part':
      stream.respondWithFile(file, {}, { offset: 70_000, length: 11, waitForTrailers: true });
      stream.on('wantTrailers', () => stream.sendTrailers({ 'x-after': 'file' }));
      break;
    case '/missing':
      stream.respondWithFile(`${file}.missing`, {}, {
        onError(error) {
          console.log('onError', error.code);
          stream.respond({ ':status': 404 });
          stream.end('no such file');
        },
      });
      break;
    case '/directory':
      stream.respondWithFile('/', {});
      break;
    case '/unchanged':
      stream.respondWithFile(file, {}, {
        statCheck() {
          stream.respond({ ':status': 304 }, { endStream: true });
          return false;
        },
      });
      break;
    case '/descriptor': {
      const fd = openSync(file, 'r');
      stream.respondWithFD(fd, {}, { offset: 5, length: 10 });
      stream.on('close', () => closeSync(fd));
      break;
    }
    case '/handle':
      open(file).then((handle) => {
        stream.respondWithFD(handle, { 'x-handle': '1' }, { statCheck: (stat, headers) => void (headers['x-size'] = stat.size) });
        stream.on('close', () => void handle.close());
      });
      break;
    case '/slow':
      stream.setTimeout(30, () => {
        console.log('slow');
        stream.close(http2.constants.NGHTTP2_ENHANCE_YOUR_CALM);
      });
      break;
    default:
      stream.respond({ ':status': 404 });
      stream.end('unknown');
  }
}

async function serve() {
  const server = http2.createSecureServer({ key, cert, origins: ['https://a.example', 'https://b.example/x'] });
  server.on('stream', (stream, headers) => respond(stream, headers[':path'] ?? ''));
  server.on('session', ({ type, encrypted, alpnProtocol, originSet, socket }) => {
    console.log('session', type, encrypted, alpnProtocol, originSet?.length, (socket as any).getProtocol());
  });
  server.on('secureConnection', () => console.log('connection'));
  server.listen(0);
  await once(server, 'listening');
  console.log(JSON.stringify((server.address() as AddressInfo).port));
  process.stdin.on('end', () => server.close(() => console.log('closed')));
  process.stdin.resume();
}

async function answer(client: ClientHttp2Session, headers: http2.OutgoingHttpHeaders, body?: string) {
  const request = client.request(headers);
  if (body !== undefined) request.end(body);
  const trailers = once(request, 'trailers').then(([own]) => shown(own), () => '');
  try {
    const [response] = await once(request, 'response');
    const all = await text(request);
    if (!request.closed) await once(request, 'close');
    console.log(headers[':path'], shown(response), all.length, all.slice(0, 40).replaceAll('\n', '|'), request.rstCode);
    if (headers[':path'] === '/part') console.log(await trailers);
  } catch (error: any) {
    console.log(headers[':path'], error.code, error.message);
  }
}

async function visit(url: string) {
  const client = http2.connect(url, { ca });
  const origins = once(client, 'origin');
  const [session, socket] = await once(client, 'connect');
  console.log(session === client, client.encrypted, client.alpnProtocol, socket.authorized, socket.getProtocol());
  console.log((await origins)[0], client.originSet?.map((origin) => origin.replace(/:\d+$/, '')));
  await answer(client, { ':path': '/echo', ':method': 'POST' }, 'x'.repeat(300_000));
  for (const path of ['echo', 'large', 'file', 'part', 'missing', 'directory', 'unchanged', 'descriptor', 'handle', 'slow', 'other']) {
    await answer(client, { ':path': `/${path}` });
  }
  await Promise.all(Array.from({ length: 5 }, () => answer(client, { ':path': '/large' })));
  client.close();
  await once(client, 'close');
}

/** One server for both versions of HTTP. */
async function fallback() {
  const server = http2.createSecureServer({ key, cert, allowHTTP1: true }, async (request, response) => {
    console.log(request.httpVersion, request.method, request.url, (request.socket as any).alpnProtocol);
    response.setHeader('x-body', await text(request));
    response.end('either');
  });
  server.listen(0);
  await once(server, 'listening');
  const { port } = server.address() as AddressInfo;
  for (const ALPNProtocols of [['http/1.1'], []]) {
    const request = https.request({ port, host: 'localhost', ca, agent: false, method: 'POST', path: '/old', ALPNProtocols } as any);
    request.end('body');
    const [response] = await once(request, 'response');
    console.log(response.statusCode, response.httpVersion, response.headers['x-body'], await text(response));
  }
  const client = http2.connect(`https://localhost:${port}`, { ca });
  await answer(client, { ':path': '/new', ':method': 'POST' }, 'body');
  client.close();
  await once(client, 'close');
  server.close();
  await once(server, 'close');
}

async function mistakes() {
  // A server without HTTP/1 tells clients of it so.
  const server = http2.createSecureServer({ key, cert }, (request, response) => {
    response.end(`${request.scheme} ${request.stream.session?.alpnProtocol}`);
  });
  server.on('sessionError', (error: any) => console.log('session error', error.code));
  server.listen(0);
  await once(server, 'listening');
  const { port } = server.address() as AddressInfo;
  const old = https.get({ port, host: 'localhost', ca, agent: false, ALPNProtocols: [] } as any);
  const [response] = await once(old, 'response');
  console.log(response.statusCode, response.headers['content-type'], (await text(response)).length);

  const distrusting = http2.connect(`https://localhost:${port}`);
  const [error] = await once(distrusting, 'error');
  console.log(error.code, distrusting.destroyed);

  const other = connect({ port, host: 'localhost', ca, ALPNProtocols: ['h2'] });
  await once(other, 'secureConnect');
  console.log(other.alpnProtocol);
  const own = http2.connect('https://localhost', { createConnection: () => other });
  await answer(own, { ':path': '/' });
  own.close();
  await once(own, 'close');

  const idle = http2.connect(`https://localhost:${port}`, { ca });
  idle.setTimeout(40, () => {
    console.log('idle');
    idle.destroy();
  });
  await once(idle, 'close');
  server.close();
}

const { VISIT: url } = process.env;
if (url) await visit(url);
else if (process.env.SERVE) await serve();
else {
  await fallback();
  await mistakes();
}
