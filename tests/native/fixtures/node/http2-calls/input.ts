// The rarer methods of `node:http2`: files, the objects of the older interface, and what programs see
// of sockets.

import events, { once } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { open } from 'node:fs/promises';
import {
  connect,
  constants,
  createServer,
  sensitiveHeaders,
  type ClientHttp2Session,
  type Http2Server,
  type Http2ServerRequest,
  type Http2ServerResponse,
  type OutgoingHttpHeaders,
  type ServerHttp2Session,
  type ServerHttp2Stream,
} from 'node:http2';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';

const describe = (error: unknown): string => {
  const { code, message } = error as { code?: string; message: string };
  return `${code} ${message.split('\n')[0]}`;
};

function attempt(name: string, action: () => unknown): void {
  try {
    console.log(name, action());
  } catch (error) {
    console.log(name, 'threw', describe(error));
  }
}

const clean = (headers: object): string => {
  const own = { ...headers } as Record<string, unknown>;
  if (own['date']) own['date'] = 'some';
  if (own[':authority']) own[':authority'] = 'HOST';
  if (own['last-modified']) own['last-modified'] = 'some';
  return JSON.stringify(own);
};

async function listening(server: Http2Server): Promise<string> {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}

async function fetchText(client: ClientHttp2Session, headers: OutgoingHttpHeaders, body?: string): Promise<string> {
  const stream = client.request(headers, { endStream: body === undefined });
  if (body !== undefined) stream.end(body);
  let response = 'no response';
  stream.on('response', (own) => (response = clean(own)));
  stream.on('headers', (own) => console.log('  information', clean(own)));
  stream.on('trailers', (own) => console.log('  trailers', clean(own)));
  stream.setEncoding('utf8');
  let text = '';
  stream.on('data', (chunk: string) => (text += chunk));
  try {
    await once(stream, 'close');
  } catch (error) {
    return `${response} ${describe(error)}`;
  }
  return `${response} ${JSON.stringify(text)}`;
}

async function files(): Promise<void> {
  console.log('== files');
  const directory = mkdtempSync(join(tmpdir(), 'trioxide-http2-'));
  const file = join(directory, 'file.txt');
  writeFileSync(file, 'the content of a file');
  const large = join(directory, 'large.txt');
  writeFileSync(large, 'x'.repeat(200_000));
  const handle = await open(file);
  const answers: Record<string, (stream: ServerHttp2Stream) => void> = {
    '/file': (stream) => stream.respondWithFile(file),
    '/large': (stream) => stream.respondWithFile(large, { 'content-type': 'text/plain' }),
    '/part': (stream) => stream.respondWithFile(file, { ':status': 206 }, { offset: 4, length: 7 }),
    '/beyond': (stream) => stream.respondWithFile(file, {}, { offset: 15, length: 100 }),
    '/check': (stream) =>
      stream.respondWithFile(
        file,
        {},
        {
          statCheck(stat, headers, ...rest) {
            headers['x-size'] = stat.size;
            console.log('  check', this === stream, rest.length);
          },
        },
      ),
    '/refused': (stream) =>
      stream.respondWithFile(
        file,
        {},
        {
          statCheck() {
            stream.respond({ ':status': 304 });
            return false;
          },
        },
      ),
    '/missing': (stream) =>
      stream.respondWithFile(
        join(directory, 'none'),
        {},
        {
          onError(error) {
            console.log('  error', error.code);
            stream.respond({ ':status': 404 });
            stream.end();
          },
        },
      ),
    '/directory': (stream) =>
      stream.respondWithFile(
        directory,
        {},
        {
          onError(error) {
            console.log('  error', describe(error));
            stream.respond({ ':status': 500 }, { endStream: true });
          },
        },
      ),
    '/descriptor': (stream) => stream.respondWithFD(handle.fd, {}, { offset: 0, length: 3 }),
    '/handle': (stream) =>
      stream.respondWithFD(
        handle,
        { 'x-a': 'b' },
        {
          offset: 4,
          statCheck(stat, _headers, options) {
            console.log('  check', stat.size, options);
            (options as { length?: number }).length = 3;
          },
        },
      ),
    '/trailers': (stream) => {
      stream.respondWithFile(file, {}, { waitForTrailers: true });
      stream.on('wantTrailers', () => stream.sendTrailers({ 'x-end': 'yes' }));
    },
    '/wrong': (stream) => {
      attempt('  no body', () => stream.respondWithFile(file, { ':status': 204 }));
      attempt('  offset', () => stream.respondWithFile(file, {}, { offset: 'a' as never }));
      attempt('  descriptor', () => stream.respondWithFD('a' as never));
      stream.respond({}, { endStream: true });
      attempt('  twice', () => stream.respondWithFile(file));
    },
  };
  const server = createServer();
  server.on('stream', (stream, headers) => answers[headers[':path'] as string]!(stream));
  const client = connect(await listening(server));
  for (const path of Object.keys(answers)) {
    console.log(path);
    const text = await fetchText(client, { ':path': path });
    console.log(' ', path === '/large' ? text.length : text);
  }
  client.close();
  server.close();
  await once(server, 'close');
  await handle.close();
  rmSync(directory, { recursive: true });
}

async function olderInterface(): Promise<void> {
  console.log('== requests and responses');
  const answers: Record<string, (request: Http2ServerRequest, response: Http2ServerResponse) => unknown> = {
    '/head': (request, response) => {
      response.writeHead(201, { 'x-a': 'b', 'X-Many': ['1', '2'] });
      attempt('  after', () => response.setHeader('a', 'b'));
      attempt('  removed', () => response.removeHeader('a'));
      attempt('  information', () => response.writeContinue());
      response.end('body', () => console.log('  ended', response.writableEnded, response.finished));
      request.resume();
    },
    '/list': (_request, response) => {
      response.setHeader('a', 'old');
      response.writeHead(200, ['a', '1', 'b', '2', 'a', '3'] as never);
      response.end();
    },
    '/pairs': (_request, response) => {
      response.writeHead(200, [['a', '1'], ['b', '2']] as never);
      response.end();
    },
    '/headers': (_request, response) => {
      response.setHeader('  Name ', 'value');
      response.appendHeader('name', 'more');
      response.appendHeader('name', ['and', 'more']);
      response.setHeader('connection', 'close');
      console.log(' ', response.getHeaders(), response.hasHeader('NAME'), response.getHeader('none'));
      attempt('  pseudo', () => response.setHeader(':status', 1));
      attempt('  empty', () => response.setHeader('', 1));
      attempt('  nothing', () => response.setHeader('a', undefined as never));
      attempt('  kind', () => response.getHeader(1 as never));
      attempt('  code', () => (response.statusCode = 700));
      attempt('  code', () => (response.statusCode = 100));
      attempt('  hints', () => response.writeEarlyHints({ link: 'wrong' }));
      attempt('  hints', () => response.writeEarlyHints({ link: '</a>; rel=preload; as="b"', 'x-b': 'c' }));
      response.sendDate = false;
      response.statusCode = 203;
      response.setTrailer('x-sum', '1');
      response.addTrailers({ 'x-other': '2' });
      response.flushHeaders();
      console.log(' ', response.headersSent, response.writableLength, response.writableHighWaterMark);
      response.write('one ');
      response.end('two');
    },
    '/request': (request, response) => {
      console.log(' ', request.httpVersion, request.httpVersionMajor, request.httpVersionMinor);
      console.log(' ', request.method, request.url, request.scheme, request.authority.length > 5);
      request.method = 'PATCH';
      request.url = '/other';
      attempt('  method', () => (request.method = ' '));
      console.log(' ', request.method, request.url, request.complete, request.aborted);
      let text = '';
      request.setEncoding('utf8');
      request.on('data', (chunk: string) => (text += chunk));
      request.on('end', () => {
        console.log('  got', text, request.complete);
        response.end(text.toUpperCase());
      });
      request.on('close', () => console.log('  closed', request.socket === undefined));
    },
    '/socket': (request, response) => {
      const { socket } = request;
      console.log(' ', socket === request.connection, socket === request.socket, socket === response.socket);
      console.log(' ', socket.remoteAddress, socket.destroyed, socket.readable, socket.writable, 'on' in socket);
      attempt('  write', () => socket.write('a'));
      attempt('  pause', () => (socket.pause = () => socket));
      (socket as unknown as { own: number }).own = 1;
      console.log(' ', (socket as unknown as { own: number }).own, 'own' in request.stream);
      response.end();
    },
    '/push': (_request, response) => {
      response.createPushResponse({ ':path': '/pushed' }, (error, pushed) => {
        console.log('  pushed', error, pushed.constructor.name);
        pushed.setHeader('x-pushed', 'yes');
        pushed.end('pushed');
        response.end('main');
      });
    },
    '/after': (_request, response) => {
      response.end('a');
      response.on('error', (error) => console.log('  heard', describe(error)));
      console.log(' ', response.write('b', (error) => console.log('  write', describe(error))));
      response.end(() => console.log('  end again'));
    },
    '/destroy': (_request, response) => {
      response.stream.on('error', (error) => console.log('  server', describe(error)));
      response.destroy(new Error('no more'));
      response.destroy();
    },
    '/rejected': async () => {
      await Promise.resolve();
      throw new Error('rejected');
    },
  };
  events.captureRejections = true;
  const server = createServer((request, response) => {
    const { url } = request;
    return answers[url]!(request, response) as void;
  });
  events.captureRejections = false;
  server.on('checkExpectation', (_request, response: Http2ServerResponse) => {
    response.statusCode = 417;
    response.end();
  });
  server.on('connect', (request: Http2ServerRequest, response: Http2ServerResponse) => {
    console.log('  connect', request.method, request.authority);
    response.end();
  });
  const client = connect(await listening(server));
  client.on('stream', (stream, headers) => {
    stream.on('push', (own) => console.log('  push', clean(headers), clean(own)));
    stream.resume();
  });
  for (const path of Object.keys(answers)) {
    console.log(path);
    const body = path === '/request' ? 'some text' : undefined;
    const method = body ? 'POST' : 'GET';
    console.log(' ', await fetchText(client, { ':path': path, ':method': method }, body));
  }
  console.log('HEAD', await fetchText(client, { ':path': '/headers', ':method': 'HEAD' }));
  console.log('expect', await fetchText(client, { ':path': '/', expect: 'more' }));
  console.log('connect', await fetchText(client, { ':method': 'CONNECT', ':authority': 'a.example:80' }));
  client.close();
  server.close();
  await once(server, 'close');
}

async function sessions(): Promise<void> {
  console.log('== sessions');
  const server = createServer({ settings: { maxConcurrentStreams: 50 } });
  let serverSession!: ServerHttp2Session;
  server.on('session', (session) => (serverSession = session));
  server.on('stream', (stream, headers) => {
    if (headers[':path'] === '/slow') {
      stream.setTimeout(20, () => {
        console.log('server timeout');
        stream.respond();
        stream.end('late');
      });
      return;
    }
    stream.respond();
    stream.end(clean(headers));
  });
  attempt('settings', () => server.updateSettings({ maxFrameSize: 1 }));
  attempt('settings', () => server.updateSettings({ headerTableSize: 100 }));
  attempt('timeout', () => server.setTimeout(100, 1 as never));
  const address = await listening(server);
  const client = await promisify(connect)(address);
  console.log(client.constructor.name, client.connecting, client.type, serverSession.type);
  if (!client.remoteSettings.maxConcurrentStreams) await once(client, 'remoteSettings');
  console.log(client.remoteSettings.maxConcurrentStreams, client.remoteSettings.headerTableSize);
  client.setNextStreamID(101);
  attempt('next', () => client.setNextStreamID(0));
  attempt('window', () => client.setLocalWindowSize(-1));
  console.log(client.state.nextStreamID, client.state.effectiveLocalWindowSize);
  attempt('ping', () => client.ping(Buffer.from('short'), () => {}));
  const [duration, payload] = await new Promise<[number, Buffer]>((resolve, reject) => {
    client.ping(Buffer.from('12345678'), (error, time, own) => (error ? reject(error) : resolve([time, own])));
  });
  console.log(typeof duration, payload.toString());

  const headers = { ':path': '/', authorization: 'secret', [sensitiveHeaders]: ['authorization'] };
  const stream = client.request(headers as OutgoingHttpHeaders);
  attempt('sent', () => clean(stream.sentHeaders));
  console.log(stream.id, stream.pending, stream.endAfterHeaders, stream.session === client);
  stream.resume();
  await once(stream, 'close');
  console.log(stream.rstCode, stream.closed, stream.destroyed, stream.session === undefined);
  console.log(await fetchText(client, { ':path': '/slow' }));

  const { socket } = client;
  console.log(socket === client.socket, socket.remotePort === new URL(address).port as never, socket.destroyed);
  attempt('socket', () => socket.end());
  attempt('socket', () => (socket.write = () => true));

  const controller = new AbortController();
  const aborted = client.request({ ':path': '/slow' }, { signal: controller.signal });
  aborted.on('error', (error) => console.log(error.name, describe(error)));
  controller.abort();
  await new Promise((resolve) => aborted.on('close', resolve));
  const late = client.request({ ':path': '/slow' }, { signal: controller.signal });
  late.on('error', (error) => console.log(error.name, describe(error)));
  await new Promise((resolve) => late.on('close', resolve));

  attempt('method', () => client.request({ ':method': 'CONNECT' }));
  attempt('headers', () => client.request(1 as never));
  attempt('header', () => client.request({ connection: 'close' }));
  attempt('header', () => client.request({ ':other': 'a' }));
  attempt('ends', () => client.request({}, { endStream: 1 as never }));

  serverSession.goaway(constants.NGHTTP2_NO_ERROR, 0, Buffer.from('bye'));
  const [code, , data] = (await once(client, 'goaway')) as [number, number, Buffer];
  console.log('goaway', code, data.toString(), client.closed);
  attempt('request', () => client.request());
  if (!client.destroyed) await once(client, 'close');
  attempt('request', () => client.request());
  attempt('ping', () => client.ping(() => {}));
  attempt('socket', () => socket.remotePort);
  console.log(client.state, client.localSettings);

  const idle = connect(address);
  idle.setTimeout(20, () => {
    console.log('client timeout');
    idle.destroy();
  });
  await once(idle, 'close');
  server.close();
  await once(server, 'close');
  await promisify(connect)(address).catch((error: unknown) => console.log((error as { code: string }).code));
}

export async function main(): Promise<void> {
  process.on('warning', (warning) => console.log('  warning', warning.name, warning.message));
  await files();
  await olderInterface();
  await sessions();
}
