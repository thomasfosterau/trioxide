import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { createServer as createTcpServer, type AddressInfo, type Socket } from 'node:net';

const COMPRESSED = {
  gzip: 'H4sIAAAAAAAAA8tIzcnJV8hAIpPzcwuKUouLU1MUyvOLclIA7LTPYSIAAAA=',
  deflate: 'eJzLSM3JyVfIQCKT83MLilKLi1NTFMrzi3JSAOJvDRo=',
  raw: 'y0jNyclXyEAik/NzC4pSi4tTUxTK84tyUgA=',
  br: 'GyEA+AU2xtb1j4RGUG4CTDx5AAwYTd2OLjpD',
};
const TEXT = 'hello hello hello compressed world';

let connections = 0;
let base = '';
let other = '';
let raw = '';

const hidden = (text: string) => [[base, '<base>'], [other, '<other>'], [raw, '<raw>']]
  .reduce((all, [url, name]) => (url ? all.replaceAll(url, name).replaceAll(url.slice(7), name) : all), text);

async function answer(request: IncomingMessage, response: ServerResponse): Promise<void> {
  const url = new URL(request.url!, 'http://x');
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk as Buffer);
  const body = Buffer.concat(chunks).toString();
  const query = url.searchParams;
  switch (url.pathname) {
    case '/echo':
      response.end(hidden(`${request.method} ${request.url}\n${JSON.stringify(request.rawHeaders)}\n${body}`));
      break;
    case '/redirect': {
      const count = Number(query.get('count') ?? 0);
      const to = count > 0 ? `/redirect?count=${count - 1}&status=${query.get('status') ?? 302}` : (query.get('to') ?? '/echo');
      response.writeHead(Number(query.get('status') ?? 302), { location: to, ...(query.has('policy') && { 'referrer-policy': query.get('policy')! }) });
      response.end('moved');
      break;
    }
    case '/status':
      response.writeHead(Number(query.get('code')), 'Said So', { 'x-one': ['1', '2'], 'set-cookie': ['a=1', 'b=2'] });
      response.end('text');
      break;
    case '/coding': {
      const name = query.get('name')!;
      const bytes = Buffer.from(COMPRESSED[name as keyof typeof COMPRESSED], 'base64');
      response.setHeader('content-encoding', query.get('as') ?? name);
      for (const byte of bytes.subarray(0, Number(query.get('until') ?? bytes.length))) response.write(Buffer.from([byte]));
      response.end();
      break;
    }
    case '/slow':
      response.write('first');
      setTimeout(() => response.end('second'), 20);
      break;
    case '/never':
      response.write('first');
      break;
    case '/big':
      for (let i = 0; i < 40; i++) response.write(String.fromCharCode(97 + (i % 26)).repeat(10_000));
      response.end();
      break;
    default:
      response.end('?');
  }
}

const RAW: Record<string, string> = {
  '/close': 'HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nuntil the end',
  '/old': 'HTTP/1.0 200 Fine\r\nA: 1\r\n\r\nold',
  '/early': 'HTTP/1.1 103 Early Hints\r\nlink: x\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok',
  '/chunked': 'HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n2\r\nde\r\n0\r\nTrailer: 1\r\n\r\n',
  '/short': 'HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nshort',
  '/short-close': 'HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 10\r\n\r\nshort',
  '/cut-chunk': 'HTTP/1.1 200 OK\r\nconnection: close\r\ntransfer-encoding: chunked\r\n\r\n5\r\nab',
  '/nothing': '',
  '/garbage': 'hello\r\n\r\n',
  '/bad-chunk': 'HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n',
  '/continue': 'HTTP/1.1 100 Continue\r\n\r\n',
  '/latin': 'HTTP/1.1 200 OK\r\nx-text: caf\xe9\r\nX-TEXT: two\r\ncontent-length: 0\r\n\r\n',
  '/codings': 'HTTP/1.1 200 OK\r\ncontent-encoding: gzip, gzip, gzip, gzip, gzip, gzip\r\ncontent-length: 2\r\n\r\nxx',
};

function answerRaw(socket: Socket): void {
  let received = '';
  socket.on('error', () => {});
  socket.on('data', (chunk: Buffer) => {
    received += chunk.toString('latin1');
    if (!received.includes('\r\n\r\n')) return;
    socket.end(Buffer.from(RAW[received.split(' ')[1]!] ?? '', 'latin1'));
    received = '';
  });
}

type Cause = Error & { code?: string; socket?: Record<string, unknown> };

function describe(error: unknown): string {
  if (!(error instanceof Error)) return `value ${String(error)}`;
  const { name, code, message, cause, socket } = error as Cause;
  let text = `${name} ${code} ${message}`;
  if (socket) text += ` ${Object.keys(socket).join()} ${String(socket.bytesRead)} ${String(socket.remoteFamily)}`;
  return cause === undefined ? text : `${text} <- ${describe(cause)}`;
}

async function attempt(label: string, action: () => unknown): Promise<void> {
  try {
    console.log(label, await action());
  } catch (error) {
    console.log(label, 'failed:', hidden(describe(error)));
  }
}

const text = async (url: string, init?: RequestInit) => (await fetch(url, init)).text();

async function requests(): Promise<void> {
  const response = await fetch(`${base}/echo?a=b#hash`);
  console.log(hidden(response.url), response.status, response.statusText, response.ok, response.redirected, response.type);
  console.log([...response.headers.keys()], response.headers.get('content-length'), response.bodyUsed);
  console.log(await response.text(), response.bodyUsed);
  await attempt('again', () => response.text());
  await attempt('immutable', () => response.headers.set('a', 'b'));

  const headers = { 'X-Upper': '1', accept: 'text/x', cookie: 'a=1', 'User-Agent': 'me', host: 'example.org' };
  await attempt('headers', () => text(`${base}/echo`, { headers }));
  await attempt('post', () => text(`${base}/echo`, { method: 'post', body: 'héllo' }));
  await attempt('empty post', () => text(`${base}/echo`, { method: 'POST' }));
  await attempt('empty patch', () => text(`${base}/echo`, { method: 'PATCH', body: '' }));
  await attempt('delete', () => text(`${base}/echo`, { method: 'DELETE', body: 'x' }));
  await attempt('params', () => text(`${base}/echo`, { method: 'PUT', body: new URLSearchParams({ a: 'é&' }) }));
  await attempt('blob', () => text(`${base}/echo`, { method: 'POST', body: new Blob(['abc'], { type: 'text/x' }) }));
  await attempt('request', () => fetch(new Request(`${base}/echo`, { method: 'POST', body: 'x', headers: { a: '1' } }), { headers: { b: '2' } }).then((it) => it.text()));
  const form = new FormData();
  form.append('a', '1');
  form.append('file', new File(['content'], 'a.txt'));
  const sent = await text(`${base}/echo`, { method: 'POST', body: form });
  console.log(sent.replaceAll(/formdata-undici-0\d+/g, 'boundary'));
  const stream = new ReadableStream({
    async pull(controller) {
      controller.enqueue(new TextEncoder().encode('part one,'));
      await new Promise((resolve) => setTimeout(resolve, 5));
      controller.enqueue(new Uint8Array(0));
      controller.enqueue(new TextEncoder().encode('part two'));
      controller.close();
    },
  });
  await attempt('stream', () => text(`${base}/echo`, { method: 'POST', body: stream, duplex: 'half' } as RequestInit));
  for (const cache of ['no-store', 'reload', 'no-cache', 'force-cache'] as const) {
    await attempt(cache, () => text(`${base}/echo`, { cache }));
  }
  await attempt('range', () => text(`${base}/echo`, { headers: { range: 'bytes=0-1', 'if-match': 'x' } }));
  await attempt('referrer', () => text(`${base}/echo`, { referrer: 'http://user:pass@somewhere.example/a/b?c#d' }));
  await attempt('unsafe-url', () => text(`${base}/echo`, { referrer: 'http://somewhere.example/a/b?c#d', referrerPolicy: 'unsafe-url' }));
  await attempt('mode', () => text(`${base}/echo`, { mode: 'no-cors', headers: { a: 'b' } }));
}

async function responses(): Promise<void> {
  for (const code of [201, 204, 304, 404, 500]) {
    const response = await fetch(`${base}/status?code=${code}`);
    console.log(code, response.statusText, response.ok, response.body, [...response.headers].filter(([name]) => name.startsWith('x') || name.startsWith('set')), await response.text());
  }
  const head = await fetch(`${base}/echo`, { method: 'HEAD' });
  console.log(head.body, head.headers.has('content-length'), await head.text());
  await attempt('slow', async () => {
    const parts: string[] = [];
    const { body } = await fetch(`${base}/slow`);
    for await (const chunk of body!.pipeThrough(new TextDecoderStream())) parts.push(chunk);
    return parts;
  });
  await attempt('big', async () => {
    const response = await fetch(`${base}/big`);
    await new Promise((resolve) => setTimeout(resolve, 20));
    const copy = response.clone();
    const [one, two] = await Promise.all([response.text(), copy.arrayBuffer()]);
    return [one.length, two.byteLength, one.at(-1)];
  });
  await attempt('byob', async () => {
    const reader = (await fetch(`${base}/status?code=200`)).body!.getReader({ mode: 'byob' });
    const parts: unknown[] = [];
    for (;;) {
      const { done, value } = await reader.read(new Uint8Array(3));
      if (done) return parts;
      parts.push(value);
    }
  });
  for (const query of [
    'name=gzip', 'name=gzip&as=x-gzip', 'name=gzip&until=30', 'name=gzip&until=5', 'name=deflate', 'name=raw&as=deflate',
    'name=br', 'name=br&until=20', 'name=gzip&as=identity', 'name=raw&as=gzip', 'name=gzip&as=other, gzip',
  ]) {
    await attempt(query, async () => {
      const result = await text(`${base}/coding?${query}`);
      return result === TEXT ? 'the text' : JSON.stringify(result.length > 40 ? result.length : result);
    });
  }
  for (const path of Object.keys(RAW)) {
    await attempt(path, async () => {
      const response = await fetch(`${raw}${path}`);
      const { status, statusText } = response;
      return [status, statusText, JSON.stringify([...response.headers]), await response.text()];
    });
  }
}

async function redirects(): Promise<void> {
  const response = await fetch(`${base}/redirect?count=3#top`);
  console.log(hidden(response.url), response.redirected, response.type, (await response.text()).split('\n')[0]);
  for (const status of [301, 302, 303, 307, 308]) {
    await attempt(String(status), async () => {
      const init = { method: 'POST', body: 'data', headers: { 'content-language': 'en', authorization: 'x' } };
      return (await text(`${base}/redirect?status=${status}`, init)).replaceAll('"', '');
    });
  }
  await attempt('put 303', () => text(`${base}/redirect?status=303`, { method: 'PUT', body: 'data' }));
  await attempt('other origin', async () => {
    const init = { headers: { authorization: 'x', cookie: 'y', a: 'z' } };
    const moved = await fetch(`${base}/redirect?to=${other}/echo`, init);
    return [moved.type, hidden(moved.url), hidden(await moved.text())];
  });
  await attempt('same-origin', () => text(`${base}/redirect?to=${other}/echo`, { mode: 'same-origin' }));
  await attempt('error', () => text(`${base}/redirect`, { redirect: 'error' }));
  await attempt('manual', async () => {
    const moved = await fetch(`${base}/redirect`, { redirect: 'manual' });
    return [moved.status, moved.type, moved.redirected, moved.headers.get('location'), await moved.text()];
  });
  await attempt('too many', () => text(`${base}/redirect?count=30`));
  await attempt('twenty', async () => (await text(`${base}/redirect?count=19`)).split('\n')[0]);
  await attempt('scheme', () => text(`${base}/redirect?to=ftp://x/`));
  await attempt('invalid', () => text(`${base}/redirect?to=http://[`));
  await attempt('credentials', () => text(`${base}/redirect?to=${other.replace('//', '//a:b@')}/echo`));
  await attempt('no location', async () => (await fetch(`${base}/status?code=302`)).status);
  await attempt('stream', () => text(`${base}/redirect?status=307`, { method: 'POST', duplex: 'half', body: new Blob(['x']).stream() } as RequestInit));
}

async function failures(): Promise<void> {
  const unknown = ['http://127.0.0.1:9/', 'ftp://x/', 'file:///x', 'about:blank', 'blob:nodedata:1', 'data:nothing', 'http://a:b@x/', '/relative'];
  for (const url of unknown) await attempt(url, () => fetch(url));
  await attempt('refused', () => fetch('http://127.0.0.1:2/'));
  await attempt('undefined', () => (fetch as () => unknown)());
  for (const headers of [{ expect: 'x' }, { 'transfer-encoding': 'chunked' }, { connection: 'upgrade' }, { 'content-length': 'x' }]) {
    await attempt(Object.keys(headers)[0]!, () => text(`${base}/echo`, { method: 'POST', headers: headers as unknown as HeadersInit }));
  }
  await attempt('connection', () => text(`${base}/echo`, { headers: { connection: 'close' } }));
  await attempt('body error', () => {
    const body = new ReadableStream({ start: (controller) => controller.error(new RangeError('mine')) });
    return fetch(`${base}/echo`, { method: 'POST', body, duplex: 'half' } as RequestInit);
  });
  console.log(fetch.name, fetch.length, Object.getOwnPropertyDescriptor(globalThis, 'fetch')!.enumerable);
}

async function aborts(): Promise<void> {
  await attempt('before', () => fetch(`${base}/echo`, { signal: AbortSignal.abort() }));
  await attempt('reason', () => fetch(`${base}/echo`, { signal: AbortSignal.abort('why') }));
  await attempt('while waiting', () => {
    const controller = new AbortController();
    const promise = fetch(`${base}/echo`, { signal: controller.signal });
    controller.abort(new RangeError('mine'));
    return promise;
  });
  await attempt('timeout', async () => (await fetch(`${base}/never`, { signal: AbortSignal.timeout(20) })).text());
  await attempt('while reading', async () => {
    const controller = new AbortController();
    const response = await fetch(`${base}/never`, { signal: controller.signal });
    const reader = response.body!.getReader();
    console.log(await reader.read());
    setTimeout(() => controller.abort(), 5);
    return reader.read();
  });
  await attempt('cancel', async () => {
    const response = await fetch(`${base}/never`);
    await response.body!.cancel('enough');
    return [response.bodyUsed, await response.body!.getReader().read()];
  });
  await attempt('after', async () => {
    const controller = new AbortController();
    const result = await text(`${base}/status?code=200`, { signal: controller.signal });
    controller.abort();
    return result;
  });
}

async function data(): Promise<void> {
  const urls = [
    'data:,hello%20w%C3%B6rld%', 'data:text/html;charset=utf-8,<p>#x', 'data:;base64,aGVsbG8=', 'data:text/plain;base64,a%47V sbG8',
    'data:;charset=x;base64,', 'data:nonsense,x', 'data:text/plain; x=y ;base64,aGk', 'data:;base64,a', 'data:image/PNG;A="b c";base64  ,AA==',
  ];
  for (const url of urls) {
    await attempt(url, async () => {
      const response = await fetch(url);
      return [response.status, response.statusText, response.type, response.headers.get('content-type'), response.url, await response.text()];
    });
  }
  const hashes = {
    right: 'sha256-LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
    url: 'sha256-LPJNul-wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ',
    wrong: 'sha256-AAAAul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
    strongest: 'sha256-LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ= sha512-m3HSJL1i83hdltRq0+o9czGb+8KJDKra4t/3JRlnPKcjI8PZm6XBHXx6zG4UuMXaDEZjR1wuXDre9G9zvN7AQw==',
    long: 'sha384-WeF0h3dEjGnea4ANejO7+5/xtGPkQ1TDVTvNucZm+pASWjx5+QOXvfX2oT3oKGhP',
    unknown: 'md5-x',
  };
  for (const [name, integrity] of Object.entries(hashes)) await attempt(name, () => text('data:,hello', { integrity }));
}

/** What happens in which order, counted in promise jobs. */
async function order(): Promise<void> {
  const log: string[] = [];
  let job = 0;
  let isDone = false;
  const count = async () => {
    while (!isDone && job < 60) {
      await null;
      job++;
    }
  };
  const note = (name: string) => () => log.push(`${name} ${job}`);
  const all = [
    fetch('data:,x').then((response) => {
      note('data')();
      return response.text().then(note('text'));
    }),
    fetch('about:blank').catch(note('about')),
    fetch('nothing').catch(note('invalid')),
    fetch('data:,x', { signal: AbortSignal.abort() }).catch(note('aborted')),
  ];
  void count();
  await Promise.all(all);
  isDone = true;
  console.log(log);
}

async function reuse(): Promise<void> {
  const pause = () => new Promise((resolve) => setTimeout(resolve, 5));
  await pause();
  connections = 0;
  const used = async (count: number) => {
    for (let i = 0; i < count; i++) {
      await text(`${base}/echo`);
      await pause();
    }
    return connections;
  };
  console.log('idle connections serve the next request:', (await used(5)) <= 1);
  const before = connections;
  const all = await Promise.all([1, 2, 3, 4].map((n) => text(`${base}/echo?${n}`)));
  console.log(all.map((it) => it.split('\n')[0]), connections - before <= 4);
}

export async function main(): Promise<void> {
  const listener = (request: IncomingMessage, response: ServerResponse) => void answer(request, response);
  const servers = [createServer(listener), createServer(listener), createTcpServer(answerRaw)] as const;
  servers[0].on('connection', () => connections++);
  const [first, second, third] = await Promise.all(servers.map(async (server) => {
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  }));
  [base, other, raw] = [first!, second!, third!];
  for (const part of [requests, responses, redirects, failures, aborts, data, order, reuse]) {
    console.log(`-- ${part.name}`);
    await part();
  }
  for (const server of servers) server.close();
  servers[0].closeAllConnections();
}
