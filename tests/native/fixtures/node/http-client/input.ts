import { once } from 'node:events';
import http, {
  Agent,
  ClientRequest,
  createServer,
  get,
  request,
  type IncomingMessage,
  type RequestListener,
  type RequestOptions,
  type Server,
} from 'node:http';
import { createServer as createRawServer, type AddressInfo, type Socket } from 'node:net';
import { urlToHttpOptions } from 'node:url';

const pause = (delay: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, delay));

/** Node's own module has classes with these names. */
class OutgoingState {
  #count = 0;
  next(): number {
    return ++this.#count;
  }
}
class Connection {
  #state: OutgoingState = new OutgoingState();
  use(): number {
    return this.#state.next() + this.#state.next();
  }
}

async function listening(server: { listen: Server['listen']; address: Server['address'] } & Server): Promise<number> {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return (server.address() as AddressInfo).port;
}

async function serving(listener: RequestListener): Promise<{ port: number; close(): Promise<void> }> {
  const server = createServer(listener);
  const port = await listening(server);
  return {
    port,
    async close() {
      server.close();
      server.closeAllConnections();
      await once(server, 'close');
    },
  };
}

/** A server that answers each connection with these bytes. */
async function answering(...answers: string[]): Promise<{ port: number; close(): void }> {
  const sockets: Socket[] = [];
  const server = createRawServer((socket) => {
    sockets.push(socket);
    socket.on('error', () => {});
    socket.once('data', () => socket.end(answers.shift() ?? ''));
  });
  const port = await listening(server as unknown as Server);
  return {
    port,
    close() {
      server.close();
      for (const socket of sockets) socket.destroy();
    },
  };
}

async function text(message: IncomingMessage): Promise<string> {
  message.setEncoding('utf8');
  let all = '';
  for await (const chunk of message) all += chunk;
  return all;
}

function respond(own: ClientRequest): Promise<IncomingMessage> {
  return new Promise((resolve, reject) => own.once('response', resolve).once('error', reject));
}

function describe(error: unknown): string {
  const { name, code, message } = error as Error & { code?: string };
  return `${name} ${code}: ${message.replace(/:\d{4,5}\b/g, ':port')}`;
}

function attempt(act: () => unknown): void {
  try {
    console.log('no error', act());
  } catch (error) {
    console.log(describe(error));
  }
}

/** What the server sees, without the port. */
const echo: RequestListener = async (message, response) => {
  const body = await text(message);
  const headers = message.rawHeaders.map((it) => it.replace(/:\d+$/, ':port'));
  response.setHeader('Content-Type', 'application/json');
  response.setHeader('Date', 'today');
  response.end(JSON.stringify([message.method, message.url, headers, body]));
};

async function basics(): Promise<void> {
  const { port, close } = await serving(echo);
  const url = `http://127.0.0.1:${port}`;
  const first = get(`${url}/path?query=1#hash`);
  console.log(first instanceof ClientRequest, first instanceof http.OutgoingMessage);
  console.log(first.method, first.path, first.host, first.protocol, first.reusedSocket);
  const response = await respond(first);
  console.log(response.statusCode, response.statusMessage, response.httpVersion, response.headers);
  console.log(response.complete, await text(response), response.complete, response.rawTrailers);

  const post = request(url, { method: 'post', headers: { 'X-One': '1', 'x-many': ['a', 'b'] } });
  post.write('one ');
  post.write(Buffer.from('two '));
  post.end('three');
  console.log(await text(await respond(post)));

  const sized = request({ port, host: '127.0.0.1', method: 'PUT', path: '/sized', auth: 'user:pass' });
  sized.end('all at once');
  console.log(await text(await respond(sized)));

  const options: RequestOptions = { port, host: '127.0.0.1', headers: ['Host', 'given', 'A', '1', 'A', '2'] };
  console.log(await text(await respond(get(options))));
  const without = get({ port, host: '127.0.0.1', setHost: false, headers: { host: 'own' }, agent: false });
  console.log(await text(await respond(without)));
  const called = await new Promise<IncomingMessage>((resolve) => {
    get(new URL('/from-url', url.replace('//', '//me:se%20cret@')), { headers: { b: 'c' } }, resolve);
  });
  console.log(await text(called), called.headers.connection);
  const removed = request(`${url}/removed`, { method: 'DELETE' });
  console.log(removed.getHeaderNames(), removed.hasHeader('host'), removed.headersSent);
  removed.setHeader('X-Later', 'yes');
  removed.end();
  console.log(removed.headersSent, await text(await respond(removed)));
  await close();
}

async function events(): Promise<void> {
  const { port, close } = await serving((message, response) => {
    message.resume();
    response.sendDate = false;
    response.setHeader('Trailer', 'X-End');
    response.write('body');
    response.addTrailers({ 'X-End': 'done' });
    response.end();
  });
  const seen: string[] = [];
  const own = request({ port, host: '127.0.0.1', method: 'POST' }, (response) => {
    seen.push('response');
    for (const name of ['end', 'close', 'aborted', 'error']) response.on(name, () => seen.push(`response ${name}`));
    response.on('data', (chunk: Buffer) => seen.push(`data ${chunk}`));
    response.on('end', () => seen.push(`${JSON.stringify(response.trailers)} ${response.rawTrailers}`));
  });
  for (const name of ['socket', 'finish', 'close', 'error', 'abort', 'timeout', 'drain']) {
    own.on(name, () => seen.push(name));
  }
  own.end('x', () => seen.push('ended'));
  await once(own, 'close');
  console.log(seen, own.destroyed, own.writableEnded, own.writableFinished, own.aborted);
  await close();
}

async function keptAlive(): Promise<void> {
  const connections = new Set<Socket>();
  const { port, close } = await serving((message, response) => {
    connections.add(message.socket);
    message.resume();
    if (message.url === '/close') response.shouldKeepAlive = false;
    setTimeout(() => response.end(`${message.url} ${message.headers.connection}`), message.url === '/slow' ? 30 : 0);
  });
  const agent = new Agent({ keepAlive: true, maxSockets: 1 });
  const names = (value: object) => Object.keys(value).map((name) => name.replace(String(port), 'port'));
  const ask = async (path: string, own: Agent | false = agent) => {
    const it = get({ port, host: '127.0.0.1', path, agent: own });
    const closed = once(it, 'close');
    const answer = await text(await respond(it));
    await closed;
    return `${answer}, reused: ${it.reusedSocket}`;
  };
  console.log(await ask('/1'), await ask('/2'), connections.size);
  await pause(5);
  console.log(names(agent.freeSockets), names(agent.sockets), names(agent.requests), agent.totalSocketCount);
  const waiting = Promise.all([ask('/slow'), ask('/3'), ask('/4')]);
  console.log(names(agent.sockets), Object.values(agent.requests).map((it) => it?.length));
  console.log(await waiting, connections.size);
  console.log(await ask('/close'), await ask('/5'), connections.size);
  await pause(5);
  agent.destroy();
  await pause(5);
  console.log(names(agent.freeSockets), names(agent.sockets), agent.totalSocketCount);
  console.log(await ask('/6', false), await ask('/7', false), connections.size);
  const plain = new Agent();
  console.log(await ask('/8', plain), names(plain.freeSockets), plain.keepAlive, plain.maxSockets);
  console.log(agent.getName({ host: 'a', port: 1, localAddress: 'b', family: 4 }), agent.getName());
  const { globalAgent } = http;
  console.log(globalAgent.keepAlive, globalAgent.scheduling, globalAgent.options.timeout, globalAgent.maxFreeSockets);
  http.globalAgent = plain;
  const own = get({ port, host: '127.0.0.1' });
  console.log(own.agent === plain, await text(await respond(own)));
  http.globalAgent = globalAgent;
  await close();
}

async function framing(): Promise<void> {
  const server = await answering(
    'HTTP/1.1 200 OK\r\n\r\nuntil the end',
    'HTTP/1.0 404 Nope\r\nContent-Length: 3\r\nX: 1\r\nx: 2\r\nSet-Cookie: a\r\nSet-Cookie: b\r\n\r\nabc',
    'HTTP/1.1 204 No Content\r\n\r\n',
    'HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\nHTTP/1.1 200\r\nContent-Length: 0\r\n\r\n',
    'HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nshort',
    'HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\nxyz\r\n',
    'nonsense\r\n\r\n',
    '',
    `HTTP/1.1 200 OK\r\nBig: ${'x'.repeat(20000)}\r\n\r\n`,
    'HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n',
  );
  const ask = async (options: RequestOptions = {}) => {
    const own = request({ port: server.port, host: '127.0.0.1', agent: false, ...options });
    own.on('information', ({ statusCode, statusMessage, headers }) => {
      console.log('information', statusCode, statusMessage, headers);
    });
    own.on('continue', () => console.log('continue'));
    own.end();
    try {
      const response = await respond(own);
      const { statusCode, statusMessage, httpVersionMinor, headers, headersDistinct } = response;
      console.log(statusCode, statusMessage, httpVersionMinor, headers, headersDistinct);
      response.on('aborted', () => console.log('aborted'));
      const failed = new Promise((resolve) => own.once('error', (error) => resolve(describe(error))));
      const body = text(response).then(JSON.stringify, describe);
      console.log(await Promise.race([body, failed]), response.complete);
    } catch (error) {
      console.log('failed', describe(error));
    }
  };
  for (let i = 0; i < 9; i++) await ask();
  await ask({ method: 'HEAD' });
  server.close();
}

async function failures(): Promise<void> {
  const { port, close } = await serving((message, response) => {
    if (message.url === '/hang') return;
    response.write('some');
    if (message.url === '/cut') setTimeout(() => message.socket.destroy(), 10);
  });
  const failing = async (own: ClientRequest) => {
    const seen: string[] = [];
    for (const name of ['abort', 'timeout', 'close', 'response']) own.on(name, () => seen.push(name));
    own.on('error', (error) => seen.push(describe(error)));
    if (!own.destroyed || !own.closed) await once(own, 'close').catch(() => pause(5));
    await pause(5);
    console.log(seen, own.destroyed);
  };
  const at = (path: string, options: RequestOptions = {}) => ({ port, host: '127.0.0.1', path, ...options });
  const destroyed = get(at('/hang'));
  destroyed.destroy();
  await failing(destroyed);
  const withError = get(at('/hang'));
  setTimeout(() => withError.destroy(new Error('enough')), 10);
  await failing(withError);
  const aborted = get(at('/hang'));
  setTimeout(() => aborted.abort(), 10);
  await failing(aborted);
  const controller = new AbortController();
  const signalled = get(at('/hang', { signal: controller.signal }));
  setTimeout(() => controller.abort(), 10);
  await failing(signalled);
  await failing(get(at('/hang', { signal: AbortSignal.abort() })));
  const slow = get(at('/hang', { timeout: 20 }));
  slow.on('timeout', () => slow.destroy());
  await failing(slow);
  const late = get(at('/hang', { agent: false }));
  late.setTimeout(20, () => late.destroy(new Error('late')));
  await failing(late);
  const cut = get(at('/cut'), (response) => {
    response.on('error', (error) => console.log('response', describe(error), response.aborted));
    response.resume();
  });
  await failing(cut);
  await close();
  await failing(get(at('/')));
}

async function takenOver(): Promise<void> {
  const server = createServer();
  server.on('upgrade', (message, socket, head) => {
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: ${message.headers.upgrade}\r\nConnection: Upgrade\r\n\r\nfirst`);
    socket.write(head);
    socket.pipe(socket);
  });
  server.on('connect', (message, socket) => {
    socket.write('HTTP/1.1 200 Connected\r\n\r\n');
    socket.end(`to ${message.url}`);
  });
  const port = await listening(server);
  const own = request({ port, host: '127.0.0.1', headers: { Connection: 'Upgrade', Upgrade: 'echo' } });
  own.end();
  const [response, socket, head] = (await once(own, 'upgrade')) as [IncomingMessage, Socket, Buffer];
  console.log(response.statusCode, response.headers, response.upgrade, socket.destroyed);
  let all = head.toString();
  socket.on('data', (chunk) => (all += chunk));
  socket.end('second');
  await once(socket, 'close');
  console.log(all);
  const tunnel = request({ port, host: '127.0.0.1', method: 'CONNECT', path: 'example.com:80' });
  tunnel.end();
  const [, other, start] = (await once(tunnel, 'connect')) as [IncomingMessage, Socket, Buffer];
  let received = start.toString();
  for await (const chunk of other) received += chunk;
  console.log(received, tunnel.destroyed);
  server.close();
}

async function expecting(): Promise<void> {
  const { port, close } = await serving(echo);
  const own = request({ port, host: '127.0.0.1', method: 'POST', headers: { Expect: '100-continue' } });
  console.log(own.headersSent);
  await once(own, 'continue');
  own.end('continued');
  console.log(await text(await respond(own)));
  const large = request({ port, host: '127.0.0.1', method: 'POST' });
  let count = 0;
  for (let i = 0; i < 40; i++) {
    if (large.write('x'.repeat(100_000))) continue;
    count++;
    await once(large, 'drain');
  }
  large.end();
  const body = await text(await respond(large));
  console.log(count > 0, body.length > 4_000_000);
  await close();
}

function wrong(): void {
  attempt(() => request({ path: '/a b' }));
  attempt(() => request({ protocol: 'https:' }));
  attempt(() => request('nowhere'));
  attempt(() => request({ method: 'A B' }));
  attempt(() => request({ method: 1 as never }));
  attempt(() => request({ hostname: 1 as never }));
  attempt(() => request({ agent: {} as never }));
  attempt(() => request({ timeout: 'x' as never }));
  attempt(() => request({ headers: { 'a b': '1' } }));
  attempt(() => request({ headers: { a: 'ü\n' } }));
  attempt(() => request({ maxHeaderSize: -1 }));
  attempt(() => request({ joinDuplicateHeaders: 1 as never }));
  attempt(() => request({ signal: 'x' as never }));
  attempt(() => new Agent({ scheduling: 'x' as never }));
  attempt(() => new Agent({ maxTotalSockets: 0 }));
  attempt(() => new Agent({ maxTotalSockets: 'x' as never }));
  console.log(urlToHttpOptions(new URL('http://a:b%20c@[::1]:81/x?y#z')));
  console.log({ ...urlToHttpOptions(new URL('http://example.com')) });
  console.log(Agent.defaultMaxSockets, ClientRequest.length, Object.keys(new Agent({ keepAlive: true })).length > 10);
}

export async function main(): Promise<void> {
  console.log(new Connection().use());
  await basics();
  await events();
  await keptAlive();
  await framing();
  await failures();
  await takenOver();
  await expecting();
  wrong();
}
