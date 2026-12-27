// A server for http.test.js, written with the whole language rather than with a subset of it.
import { EventEmitter } from 'node:events';
import { createServer, IncomingMessage, METHODS, ServerResponse, STATUS_CODES } from 'node:http';
import type { AddressInfo } from 'node:net';
import { Transform, pipeline } from 'node:stream';

type Handler = (this: Router, request: IncomingMessage, response: ServerResponse) => unknown;

class HttpError extends Error {
  readonly status: number;
  constructor(status: number, message = STATUS_CODES[status]) {
    super(message);
    this.name = new.target.name;
    this.status = status;
  }
}

class Router extends EventEmitter {
  #routes = new Map<string, Handler>();
  handled = 0;

  route(path: string, handler: Handler): this {
    this.#routes.set(path, handler);
    return this;
  }

  async handle(request: IncomingMessage, response: ServerResponse): Promise<void> {
    try {
      const { pathname } = new URL(request.url!, 'http://localhost');
      const handler = this.#routes.get(pathname) ?? (() => { throw new HttpError(404); });
      await handler.call(this, request, response);
    } catch (error) {
      const status = error instanceof HttpError ? error.status : 500;
      if (!response.headersSent) response.writeHead(status, { 'content-type': 'text/plain' });
      response.end(`${error}`);
    } finally {
      this.handled++;
    }
  }
}

async function body(request: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk);
  return Buffer.concat(chunks).toString();
}

const log: string[] = [];
const router = new Router()
  .route('/', (_, response) => response.end('home'))
  .route('/inspect', async (request, response) => {
    const { method, url, httpVersion, headers, rawHeaders, complete } = request;
    const text = await body(request);
    const { trailers, rawTrailers } = request;
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify({
      method, url, httpVersion, headers, rawHeaders, complete, text, trailers, rawTrailers,
      completed: request.complete, distinct: request.headersDistinct,
    }));
  })
  .route('/chunks', async (_, response) => {
    for (const part of ['one', 'twö', Buffer.from('three')]) {
      response.write(part);
      await new Promise((resolve) => setImmediate(resolve));
    }
    response.end();
  })
  .route('/length', (_, response) => {
    response.writeHead(200, 'Fine', ['Content-Length', '5', 'X-Twice', '1', 'X-Twice', '2']);
    response.write('he');
    response.end('llo');
  })
  .route('/headers', (_, response) => {
    response.statusMessage = 'So So';
    response.setHeader('Set-Cookie', ['a=1', 'b=2']);
    response.setHeader('X-Number', 5);
    response.setHeader('x-gone', 'x');
    response.removeHeader('X-Gone');
    response.appendHeader('X-List', 'a').appendHeader('X-List', 'b');
    const names = [response.getHeaderNames(), response.hasHeader('x-number'), response.getHeader('SET-COOKIE')];
    response.end(JSON.stringify([names, response.getHeaders(), response.headersSent]));
  })
  .route('/framing', (request, response) => {
    // What a program says about the message itself, each beside headers that say nothing of it.
    const own: Record<string, string | number | string[]>[] = [
      { 'Content-Length': 2 },
      { 'content-length': '2', Date: 'today' },
      { Connection: 'close' },
      { 'Transfer-Encoding': 'chunked' },
      { 'Keep-Alive': 'timeout=9' },
      { 'X-Latin': 'caf\xe9', 'x-tab': 'a\tb', 'X-Empty': '' },
      { Cookie: ['a', 'b'], 7: 'seven' },
    ];
    response.setHeader('X-First', 'one');
    const chosen = own[Number(request.headers['x-choice'])]!;
    for (const name of Object.keys(chosen)) response.setHeader(name, chosen[name]!);
    response.end('ok');
  })
  .route('/wrong', (_, response) => {
    const problems: unknown[] = [];
    for (const wrong of [
      () => response.setHeader('a b', 'x'),
      () => response.setHeader('a', 'x\r\ny: z'),
      () => response.setHeader('a', undefined as never),
      () => response.writeHead(1000),
      () => response.write(5 as never),
      () => { response.flushHeaders(); response.setHeader('late', 'x'); },
      () => response.writeHead(200),
    ]) {
      try {
        wrong();
      } catch (error) {
        const { name, code, message } = error as NodeJS.ErrnoException;
        problems.push([name, code, message]);
      }
    }
    response.end(JSON.stringify(problems));
  })
  .route('/upper', (request, response) => {
    const upper = new Transform({
      transform: (chunk, _encoding, done) => done(null, `${chunk}`.toUpperCase()),
    });
    pipeline(request, upper, response, (error) => log.push(`piped ${error?.message ?? 'all'}`));
  })
  .route('/ignore', (_, response) => response.end('ignored'))
  .route('/trailers', (_, response) => {
    response.writeHead(200, { Trailer: 'X-Sum' });
    response.write('body');
    response.addTrailers({ 'X-Sum': '42' });
    response.end();
  })
  .route('/no-date', (_, response) => {
    response.sendDate = false;
    response.shouldKeepAlive = false;
    response.end('no date');
  })
  .route('/empty', (_, response) => response.writeHead(204).end())
  .route('/not-modified', (_, response) => response.writeHead(304, { ETag: '"x"' }).end('dropped'))
  .route('/informed', (_, response) => {
    response.writeProcessing();
    response.writeEarlyHints({ link: '</style.css>; rel=preload' }, () => response.end('informed'));
  })
  .route('/slow', async (request, response) => {
    const { promise, resolve } = Promise.withResolvers<void>();
    request.on('close', () => log.push(`request closed ${request.complete}`));
    response.on('close', () => {
      log.push(`closed ${response.writableFinished} ${request.destroyed}`);
      resolve();
    });
    response.write('started');
    await promise;
  })
  .route('/order', async (request, response) => {
    // Answers to pipelined requests go out in the requests' order.
    const delay = Number(new URL(request.url!, 'http://a').searchParams.get('ms'));
    await new Promise((resolve) => setTimeout(resolve, delay));
    response.end(`after ${delay}`);
  })
  .route('/throw', () => { throw new RangeError('oops'); })
  .route('/reject', async (request) => { await body(request); throw new HttpError(422, 'no'); })
  .route('/destroy', (_, response) => {
    response.write('partial');
    setImmediate(() => response.destroy());
  })
  .route('/events', (request, response) => {
    const events: string[] = [];
    for (const name of ['prefinish', 'finish', 'close'] as const) {
      response.on(name, () => events.push(name) && name === 'close' && log.push(events.join()));
    }
    request.on('end', () => events.push('end')).resume();
    response.end('events', () => events.push('callback'));
  })
  .route('/large', (_, response) => {
    let left = 300;
    const more = () => {
      while (left-- > 0) if (!response.write('x'.repeat(10_000))) return response.once('drain', more);
      return response.end();
    };
    more();
  })
  .route('/log', (_, response) => response.end(JSON.stringify([log.splice(0), this === undefined])));

const server = createServer({ keepAliveTimeout: 150, headersTimeout: 700, requestTimeout: 1000, connectionsCheckingInterval: 50 });
server.on('request', router.handle.bind(router));
server.on('checkContinue', (request, response) => {
  if (request.headers['x-refuse']) return response.writeHead(417).end();
  response.writeContinue();
  return router.handle(request, response);
});
server.on('upgrade', (request, socket, head) => {
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: ${request.headers.upgrade}\r\n\r\n`);
  socket.write(`head ${head};`);
  socket.on('data', (chunk) => socket.write(`echo ${chunk};`));
  socket.on('end', () => socket.end('bye'));
});
server.on('connect', (request, socket) => socket.end(`HTTP/1.1 200 OK\r\n\r\nto ${request.url}`));
server.listen(Number(process.env.PORT ?? 0), '127.0.0.1', () => {
  const { address, port, family } = server.address() as AddressInfo;
  console.log(JSON.stringify({ address, port, family, methods: METHODS.length }));
});

// The test asks the server to stop by its input's end, which it can't see: by a request.
router.route('/stop', (_, response) => {
  response.end('stopping');
  server.close((error) => console.log('closed', error, router.handled > 0));
  setTimeout(() => server.closeAllConnections(), 50).unref();
});
