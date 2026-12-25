// Servers and clients of `node:http2`, over TCP and over streams of the program's own.
import { once } from 'node:events';
import http2, {
  type ClientHttp2Session,
  type ClientHttp2Stream,
  type Http2Server,
  type IncomingHttpHeaders,
  type ServerHttp2Session,
  type ServerHttp2Stream,
} from 'node:http2';
import type { AddressInfo } from 'node:net';
import { duplexPair } from 'node:stream';

const { constants } = http2;

/** Headers without the ones that change. */
function shown(headers: IncomingHttpHeaders) {
  const { date, ...rest } = headers;
  return JSON.stringify({ ...rest, ...(date === undefined ? {} : { date: 'some' }) }).replace(/localhost:\d+/g, 'HOST');
}

function failure(label: string, action: () => unknown) {
  try {
    console.log(label, action());
  } catch (error: any) {
    console.log(label, error.name, error.code, error.message);
  }
}

async function text(stream: AsyncIterable<any>) {
  let all = '';
  for await (const chunk of stream) all += chunk;
  return all;
}

async function open(server: Http2Server, options?: http2.ClientSessionOptions) {
  server.listen(0);
  await once(server, 'listening');
  const client = http2.connect(`http://localhost:${(server.address() as AddressInfo).port}`, options);
  await once(client, 'connect');
  return client;
}

async function close(client: ClientHttp2Session, server: Http2Server) {
  client.close();
  await once(client, 'close');
  server.close();
  await once(server, 'close');
}

async function answer(request: ClientHttp2Stream) {
  const [headers] = (await once(request, 'response')) as [IncomingHttpHeaders];
  const body = await text(request);
  return `${shown(headers)} ${body}`;
}

function settings() {
  console.log(http2.getDefaultSettings());
  const packed = http2.getPackedSettings({ enablePush: false, maxFrameSize: 20_000, headerTableSize: 0 });
  console.log(packed.toString('hex'), http2.getUnpackedSettings(packed));
  console.log(http2.getUnpackedSettings(Buffer.from('00090000000100080000000100060000ffff', 'hex')));
  failure('range', () => http2.getPackedSettings({ maxFrameSize: 1 }));
  failure('switch', () => http2.getPackedSettings({ enablePush: 1 as any }));
  failure('length', () => http2.getUnpackedSettings(Buffer.alloc(5)));
  failure('bytes', () => http2.getUnpackedSettings('a' as any));
  failure('validate', () => http2.getUnpackedSettings(Buffer.from('000500000001', 'hex'), { validate: true } as any));
  failure('options', () => http2.createServer({ settings: 3 as any }));
  failure('protocol', () => http2.connect('ftp://localhost'));
  failure('authority', () => http2.connect(1 as any));
  console.log(Object.keys(constants).length, constants.HTTP2_HEADER_CONTENT_TYPE, constants.HTTP_STATUS_TEAPOT);
}

async function streams() {
  const server = http2.createServer();
  server.on('stream', async (stream: ServerHttp2Stream, headers, flags, raw) => {
    const path = headers[':path'];
    console.log('stream', stream.id, shown(headers), flags, (raw as any).length);
    if (path === '/echo') {
      stream.respond({ 'content-type': 'text/plain', 'x-many': ['a', 'b'], 'set-cookie': ['c=1', 'd=2'] });
      stream.end((await text(stream)).toUpperCase());
    } else if (path === '/info') {
      stream.additionalHeaders({ ':status': 103, link: '</a.css>; rel=preload' });
      stream.respond({ ':status': 404 });
      stream.end('nothing');
      failure('late', () => stream.additionalHeaders({ ':status': 102 }));
      failure('twice', () => stream.respond());
    } else if (path === '/trailers') {
      stream.respond({}, { waitForTrailers: true });
      stream.on('wantTrailers', () => stream.sendTrailers({ 'x-sum': '42' }));
      stream.write('one ');
      stream.end('two');
    } else if (path === '/empty') {
      stream.respond({ ':status': 204 }, { endStream: true });
    } else if (path === '/large') {
      stream.respond();
      stream.end(Buffer.alloc(300_000, 'abc'));
    } else if (path === '/refuse') {
      stream.on('error', (error: any) => console.log('refusing', error.code, error.message));
      stream.close(constants.NGHTTP2_REFUSED_STREAM);
    } else if (path === '/list') {
      stream.respond([':status', 201, 'X-Name', 'v', 'date', 'today'] as any);
      stream.end();
    }
  });
  const client = await open(server);
  console.log(client.type, client.encrypted, client.alpnProtocol, client.closed, client.destroyed, client.connecting);

  const echo = client.request({ ':method': 'POST', ':path': '/echo', 'x-name': 'value', cookie: ['a=1', 'b=2'] });
  console.log(echo.pending, echo.id, echo.sentHeaders?.[':path']);
  echo.write('hello ');
  echo.end('there');
  console.log(await answer(echo), echo.rstCode, echo.closed);

  const info = client.request({ ':path': '/info' });
  info.on('headers', (headers, flags) => console.log('information', shown(headers), flags));
  console.log(await answer(info));

  const trailing = client.request({ ':path': '/trailers' });
  trailing.on('trailers', (headers, flags) => console.log('trailers', shown(headers), flags));
  console.log(await answer(trailing));

  console.log(await answer(client.request({ ':path': '/empty' })));
  console.log((await answer(client.request({ ':path': '/large' }))).length);
  console.log(await answer(client.request([':path', '/list', 'A', 'b', 'A', 'c'] as any)));

  const head = client.request({ ':path': '/empty', ':method': 'HEAD' });
  console.log(await answer(head));

  const refused = client.request({ ':path': '/refuse' });
  refused.on('error', (error: any) => console.log(error.code, error.message));
  await once(refused, 'close').catch(() => {});
  console.log('refused', refused.rstCode, refused.destroyed);

  const many = Array.from({ length: 20 }, (_, i) => {
    const request = client.request({ ':path': '/echo', ':method': 'PUT', 'x-index': i });
    request.end(`body ${i}`);
    return answer(request);
  });
  console.log((await Promise.all(many)).join('|').length);
  await close(client, server);
  console.log(client.closed, client.destroyed);
}

async function mistakes() {
  const server = http2.createServer((request, response) => response.end('fine'));
  const client = await open(server);
  failure('pseudo', () => client.request({ ':other': 'a' } as any));
  failure('connection', () => client.request({ connection: 'close' }));
  failure('te', () => client.request({ te: 'gzip' }));
  failure('single', () => client.request({ 'content-type': ['a', 'b'] } as any));
  failure('name', () => client.request({ 'a b': 'c' }));
  failure('connect', () => client.request({ ':method': 'CONNECT' }));
  failure('connect path', () => client.request({ ':method': 'CONNECT', ':authority': 'a', ':path': '/' }));
  failure('headers', () => client.request(3 as any));
  failure('endStream', () => client.request({}, { endStream: 1 as any }));
  failure('ping', () => client.ping(Buffer.alloc(3), () => {}));
  failure('settings', () => client.settings({ initialWindowSize: 2 ** 31 }));
  failure('code', () => client.request().close(-1));
  failure('socket', () => client.socket.write('a'));
  failure('trailers', () => client.request().sendTrailers({}));

  const aborted = new AbortController();
  const request = client.request({}, { signal: aborted.signal });
  request.on('error', (error: any) => console.log(error.name, error.code, request.rstCode));
  aborted.abort();
  await once(request, 'close').catch(() => {});
  await close(client, server);
  failure('closed', () => client.request());
  failure('destroyed', () => client.ping(() => {}));
}

async function session() {
  const server = http2.createServer({ settings: { maxConcurrentStreams: 50, customSettings: { 0x99: 7 } } as any });
  const accepted = once(server, 'session') as Promise<[ServerHttp2Session]>;
  const client = await open(server, { remoteCustomSettings: [0x99], settings: { enablePush: true } } as any);
  const [other] = await accepted;
  const [remote] = await once(client, 'remoteSettings');
  console.log(remote, client.localSettings.initialWindowSize);
  console.log(other.type, other.server === server);

  other.on('ping', (payload) => console.log('ping', payload.toString()));
  const payload = await new Promise((resolve) => {
    console.log(client.ping(Buffer.from('12345678'), (error, duration, answer) => resolve([error, duration >= 0, answer])));
  });
  console.log(payload);

  other.settings({ maxConcurrentStreams: 3 }, (error, settings) => {
    console.log('acknowledged', error, settings.maxConcurrentStreams, other.pendingSettingsAck);
  });
  console.log(other.pendingSettingsAck);
  const [changed] = await once(client, 'remoteSettings');
  console.log(changed.maxConcurrentStreams);
  await once(other, 'localSettings');

  client.setLocalWindowSize(1_000_000);
  console.log(client.state.localWindowSize, client.state.nextStreamID);
  client.on('altsvc', (value, origin, id) => console.log('altsvc', value, origin, id));
  other.altsvc('h2=":8000"', 'https://example.org:80/path');
  failure('altsvc', () => other.altsvc('h2=":8000"', 'example'));
  failure('origin', () => other.origin('file:///a'));

  client.on('goaway', (code, last, data) => console.log('goaway', code, last, data?.toString()));
  client.on('close', () => console.log('client closed'));
  other.on('close', () => console.log('server closed'));
  other.goaway(0, 0, Buffer.from('bye'));
  await once(client, 'close');
  server.close();
  await once(server, 'close');
}

async function pushes() {
  const server = http2.createServer();
  server.on('stream', (stream: ServerHttp2Stream) => {
    console.log(stream.pushAllowed);
    stream.pushStream({ ':path': '/pushed' }, (error, pushed, headers) => {
      console.log(error, pushed.id, headers[':path'], headers[':method']);
      pushed.respond({ 'x-pushed': 'yes' });
      pushed.end('early');
    });
    stream.respond();
    stream.end('late');
  });
  const client = await open(server);
  const pushed = new Promise((resolve) => {
    client.on('stream', async (stream, headers) => {
      console.log('promise', stream.id, headers[':path']);
      stream.on('push', async (response) => resolve(`${shown(response)} ${await text(stream)}`));
    });
  });
  console.log(await answer(client.request()));
  console.log(await pushed);
  await close(client, server);
}

async function compatible() {
  const server = http2.createServer(async (request, response) => {
    console.log(request.method, request.url, request.httpVersion, request.scheme, request.headers['x-a']);
    console.log(request.socket.encrypted, request.stream.id, request.complete);
    if (request.url === '/head') {
      response.writeHead(202, { 'x-b': 'c', 'content-type': 'text/html' });
      response.end('body', () => console.log('ended', response.finished));
      return;
    }
    if (request.url === '/link') {
      response.writeEarlyHints({ link: ['</a>; rel=preload', '</b>; rel=preload'], 'x-hint': '1' });
      response.setHeader('X-One', 1 as any);
      response.appendHeader('x-one', '2');
      response.statusCode = 203;
      failure('status', () => (response.statusCode = 101));
      failure('header', () => response.setHeader(':path', 'a'));
      failure('value', () => response.setHeader('a', undefined as any));
      console.log(response.getHeaderNames(), response.hasHeader('X-One'), response.getHeader('x-one'));
      response.removeHeader('x-one');
      response.addTrailers({ 'x-end': 'z' });
      response.write('part ');
      console.log(response.headersSent);
      failure('sent', () => response.setHeader('a', 'b'));
      response.end('rest');
      return;
    }
    let body = '';
    for await (const chunk of request) body += chunk;
    response.setHeader('content-length', body.length);
    response.end(body);
    console.log(request.complete, response.writableEnded);
  });
  server.on('checkContinue', (request, response) => {
    console.log('expects', request.headers.expect);
    response.writeContinue();
    response.end('go on');
  });
  const client = await open(server);
  console.log(await answer(client.request({ ':path': '/head', 'x-a': 'b' })));
  const link = client.request({ ':path': '/link' });
  link.on('headers', (headers) => console.log(shown(headers)));
  link.on('trailers', (headers) => console.log(shown(headers)));
  console.log(await answer(link));
  const post = client.request({ ':path': '/post', ':method': 'POST' });
  post.end('some data');
  console.log(await answer(post));
  const patient = client.request({ ':method': 'POST', expect: '100-continue' });
  patient.on('continue', () => {
    console.log('continue');
    patient.end();
  });
  console.log(await answer(patient));
  const tunnel = client.request({ ':method': 'CONNECT', ':authority': 'example.org:80' });
  console.log(await answer(tunnel));
  tunnel.end();
  await close(client, server);
}

/** The same without a network. */
async function overStreams() {
  const [near, far] = duplexPair();
  const session = http2.performServerHandshake(far as any);
  session.on('stream', (stream) => {
    stream.respond({ 'x-over': 'streams' });
    stream.end('all in memory');
  });
  const client = http2.connect('http://localhost', { createConnection: () => near as any });
  console.log(await answer(client.request()));
  client.close();
  await once(client, 'close');
}

async function failures() {
  const server = http2.createServer();
  // Which side is first isn't always the same.
  const served: string[] = [];
  server.on('stream', (stream: ServerHttp2Stream) => {
    stream.on('error', (error: any) => served.push(`server stream ${error.code} ${error.message}`));
    stream.session!.destroy(new Error('broken'));
  });
  server.on('sessionError', (error) => served.push(`server session ${error.message}`));
  const client = await open(server);
  client.on('error', (error: any) => console.log('client', error.code, error.message));
  const request = client.request();
  request.on('error', (error: any) => console.log('request', error.code, error.message));
  await once(client, 'close').catch(() => {});
  server.close();
  await once(server, 'close');
  console.log(served);
  const missing = http2.connect('http://localhost:1');
  const waiting = missing.request();
  waiting.on('error', (error: any) => console.log(error.code, error.message.replace(/ \(.*/, '')));
  const [error] = await once(missing, 'error');
  console.log(error.code);
}

export async function main() {
  settings();
  for (const part of [streams, mistakes, session, pushes, compatible, overStreams, failures]) {
    console.log(`== ${part.name}`);
    await part();
  }
}
