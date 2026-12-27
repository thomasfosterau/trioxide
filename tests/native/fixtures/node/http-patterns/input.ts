// @ts-nocheck
// What packages do with `node:http`: subclasses, patched methods, requests without a connection, timeouts.

import http from 'node:http';
import { once, EventEmitter } from 'node:events';
import { pipeline, Readable } from 'node:stream';
import { PerformanceObserver } from 'node:perf_hooks';

export async function main(): Promise<void> {
  const log = (...a) => console.log(...a);
  class Req extends http.IncomingMessage {
    get own() { return `own ${this.url}`; }
  }
  class Res extends http.ServerResponse {
    json(it) { this.setHeader('content-type', 'application/json'); this.end(JSON.stringify(it)); }
  }
  function Old(req) { http.ServerResponse.call(this, req); this.old = true; }
  Object.setPrototypeOf(Old.prototype, http.ServerResponse.prototype);
  Object.setPrototypeOf(Old, http.ServerResponse);
  const seen = [];
  new PerformanceObserver((list) => { for (const it of list.getEntries())
    seen.push([it.name, it.entryType, it.detail.res.statusCode, it.detail.req.method]); }).observe({ entryTypes: ['http'] });
  const server = http.createServer({ IncomingMessage: Req, ServerResponse: Res, keepAliveTimeout: 100, connectionsCheckingInterval: 50, headersTimeout: 100, requestTimeout: 200 });
  server.on('request', (req, res) => {
    const { writeHead, end, write } = res;
    res.writeHead = function (...args) { log('writeHead', args.length, this.getHeaderNames()); this.setHeader('x-patched', '1'); return writeHead.apply(this, args); };
    res.write = function (...args) { log('write', String(args[0])); return write.apply(this, args); };
    res.end = function (...args) { log('end', args.length); return end.apply(this, args); };
    res.on('close', () => log('res close', req.url, res.writableFinished, res.destroyed, res.closed, req.destroyed));
    res.on('finish', () => log('res finish', req.url));
    req.on('close', () => log('req close', req.url, req.destroyed, req.readableEnded));
    if (req.url === '/json')
      res.json({ own: req.own, a: res instanceof Res, b: req instanceof http.IncomingMessage });
    else if (req.url === '/pipe')
      pipeline(Readable.from(['a', 'b', 'c']), res, () => { });
    else if (req.url === '/upload') {
      let n = 0;
      req.on('data', (it) => { n += it.length; });
      req.on('end', () => res.end(String(n)));
    }
    else if (req.url === '/ignore')
      res.end('ignored body');
    else if (req.url === '/hang') {
      req.on('aborted', () => log('server aborted'));
      req.on('error', (e) => log('req error', e.code, e.message));
    }
    else if (req.url === '/drain') {
      const big = Buffer.alloc(1 << 20);
      let n = 0;
      const go = () => { while (n < 8) {
        n++;
        if (!res.write.call(res, big.subarray(0, 1 << 19).fill(97))) {
          res.once('drain', go);
          return;
        }
      } res.end(); };
      write.call(res, 'x');
      go();
    }
    else if (req.url === '/timeout') {
      res.setTimeout(40, (socket) => { log('res timeout', socket === res.socket); res.end('late'); });
    }
    else
      res.end();
  }).listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  const agent = new http.Agent({ keepAlive: true });
  const send = (path, options, act = (r) => r.end()) => new Promise((ok) => {
    const r = http.request({ port, path, agent, ...options }, (res) => { let n = 0; let s = ''; res.on('data', (it) => { n += it.length; if (n < 100)
      s += it; }); res.on('end', () => { log('got', path, res.statusCode, n, s, res.headers['x-patched']); setTimeout(ok, 15); }); });
    r.on('error', (e) => { log('client error', e.code, e.message); setTimeout(ok, 15); });
    act(r);
  });
  await send('/json');
  await send('/pipe');
  await send('/upload', { method: 'POST' }, (r) => { for (let i = 0; i < 20; i++)
    r.write(Buffer.alloc(50000)); r.end(); });
  await send('/ignore', { method: 'POST' }, (r) => { r.end(Buffer.alloc(100000)); });
  await send('/timeout');
  await send('/hang', {}, (r) => { r.setTimeout(20, () => { log('client timeout'); r.destroy(new Error('gone')); }); r.end(); });
  await send('/upload', { method: 'POST' }, (r) => { r.write('x'); });
  await send('/x', {}, (r) => { r.setNoDelay(true); r.setSocketKeepAlive(true, 100); r.on('socket', (s) => log('socket', s.constructor.name)); r.end(); });
  await new Promise((ok) => setTimeout(ok, 250));
  log('sockets', Object.keys(agent.sockets).length, Object.keys(agent.freeSockets).length);
  {
    const old = http.createServer({ ServerResponse: Old }, (req, res) => { res.end(String(res.old)); }).listen(0, '127.0.0.1');
    await once(old, 'listening');
    await new Promise((ok) => http.get({ port: old.address().port, agent: false }, (res) => { res.on('data', (it) => log(String(it))); res.on('end', ok); }));
    old.close();
    await once(old, 'close');
  }
  {
    // Requests given to a server without a connection, as test tools do.
    const req = new http.IncomingMessage(null);
    req.method = 'GET';
    req.url = '/json';
    req.push(null);
    const res = new http.ServerResponse(req);
    const chunks = [];
    res.write = (it) => { chunks.push(it); return true; };
    res.end = (it) => { chunks.push(it); log('injected', res.getHeaders(), res.statusCode, chunks); };
    new EventEmitter().once('x', (a, b) => { b.setHeader('a', '1'); b.end('done'); }).emit('x', req, res);
  }
  const m = new http.IncomingMessage();
  m.headers = { own: 1 };
  log(m.headers);
  agent.destroy();
  server.close(() => log('closed'));
  await once(server, 'close');
  await new Promise((ok) => setTimeout(ok, 10));
  log(seen.length, seen[0]);
}
