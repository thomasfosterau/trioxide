// @ts-nocheck
// Requests, responses, servers and agents of `node:http`: names, defaults, errors and what is sent.

import http, * as ns from 'node:http';
import net from 'node:net';
import { once } from 'node:events';
import { Writable } from 'node:stream';

export async function main(): Promise<void> {
  const log = (...a) => console.log(...a);
  const attempt = (name, f) => { try {
    log(name, f());
  }
  catch (e) {
    log(name, 'threw', e.name, e.code, e.message);
  } };
  log(Object.keys(ns).sort().join());
  log(Object.keys(http).sort().join());
  log(http.METHODS.length, http.METHODS.join(), JSON.stringify(http.STATUS_CODES), http.maxHeaderSize);
  for (const name of ['IncomingMessage', 'OutgoingMessage', 'ServerResponse', 'Server', 'Agent', 'ClientRequest']) {
    const it = http[name];
    log(name, it.name, it.length, Object.getPrototypeOf(it.prototype).constructor.name, Object.getPrototypeOf(it).name);
  }
  for (const name of ['createServer', 'get', 'request', 'validateHeaderName', 'validateHeaderValue', 'setMaxIdleHTTPParsers'])
    log(name, http[name].name, http[name].length);
  attempt('name', () => http.validateHeaderName('a b'));
  attempt('name label', () => http.validateHeaderName('', 'Label'));
  attempt('name ok', () => http.validateHeaderName('x-ok'));
  attempt('value', () => http.validateHeaderValue('x', 'a\nb'));
  attempt('value undefined', () => http.validateHeaderValue('x', undefined));
  attempt('value ok', () => http.validateHeaderValue('x', 5));
  attempt('idle', () => http.setMaxIdleHTTPParsers(0));
  attempt('idle type', () => http.setMaxIdleHTTPParsers('a'));
  attempt('idle ok', () => http.setMaxIdleHTTPParsers(10));
  attempt('server options', () => http.createServer(5));
  attempt('server size', () => http.createServer({ maxHeaderSize: -1 }));
  attempt('server size type', () => http.createServer({ maxHeaderSize: 'a' }));
  attempt('server timeouts', () => http.createServer({ requestTimeout: 5, headersTimeout: 10 }));
  {
    const s = http.createServer({ keepAliveTimeout: 7, requestTimeout: 90000 });
    log(s.timeout, s.keepAliveTimeout, s.headersTimeout, s.requestTimeout, s.maxHeadersCount, s.maxRequestsPerSocket, s.noDelay, s.keepAlive, s.httpAllowHalfOpen, s.requireHostHeader, s.joinDuplicateHeaders, s.connectionsCheckingInterval, s.maxHeaderSize, s instanceof net.Server, s.listenerCount('connection'), s.setTimeout(3) === s, s.timeout);
    log(http.Server(() => { }).listenerCount('request'));
  }
  // Outgoing messages
  {
    const m = new http.OutgoingMessage();
    attempt('implicit', () => m._implicitHeader());
    attempt('set', () => m.setHeader('X-One', 1) === m);
    attempt('set list', () => m.setHeader('x-two', ['a', 'b']) === m);
    attempt('set bad', () => m.setHeader('x two', 'a'));
    attempt('set undefined', () => m.setHeader('x-two', undefined));
    attempt('set wide', () => m.setHeader('x-two', '☃'));
    attempt('append', () => m.appendHeader('X-ONE', '2') === m);
    attempt('append new', () => m.appendHeader('X-Three', ['3']) === m);
    attempt('append list', () => m.appendHeader('x-two', ['c']) === m);
    log(m.getHeader('x-one'), m.getHeader('X-TWO'), m.getHeader('none'), m.hasHeader('x-one'), m.hasHeader('y'));
    log(m.getHeaderNames(), m.getRawHeaderNames(), m.getHeaders());
    attempt('get type', () => m.getHeader(5));
    attempt('has type', () => m.hasHeader(5));
    attempt('remove', () => m.removeHeader('X-One'));
    attempt('remove type', () => m.removeHeader(5));
    attempt('headers', () => m.setHeaders(new Map([['m', '1'], ['n', '2']])) === m);
    attempt('headers array', () => m.setHeaders([['m', '1']]));
    attempt('headers nothing', () => m.setHeaders());
    attempt('trailers', () => m.addTrailers({ 'x y': 1 }));
    attempt('trailers value', () => m.addTrailers({ xy: 'a\n' }));
    attempt('write null', () => m.write(null));
    attempt('write number', () => m.write(5));
    log(m.getHeaders(), m.headersSent, m.writableEnded, m.writableFinished, m.writableLength, m.writableHighWaterMark, m.writableObjectMode, m.writableCorked, m.writableNeedDrain, m.errored, m.closed, m.destroyed, m.socket, m.connection);
    m.cork();
    m.cork();
    log(m.writableCorked);
    m.uncork();
    log(m.writableCorked);
  }
  {
    const r = new http.ServerResponse({ method: 'GET', httpVersionMajor: 1, httpVersionMinor: 1 });
    attempt('code', () => r.writeHead(5));
    attempt('code text', () => r.writeHead('x'));
    attempt('message', () => r.writeHead(200, 'a\nb'));
    attempt('odd', () => r.writeHead(200, ['a']));
    attempt('hints', () => r.writeEarlyHints(5));
    const out = [];
    const w = new Writable({ write(chunk, _, done) { out.push(String(chunk)); done(); } });
    r.assignSocket(w);
    attempt('assign', () => r.assignSocket(w));
    r.sendDate = false;
    r.on('finish', () => log('finish', out.join('').split('\r\n')));
    r.writeEarlyHints({ link: ['</a>', '</b>'], 'x-hint': 'h' });
    r.writeProcessing();
    log(r.writeHead(201, 'Made', { 'X-A': 1, 'x-list': ['1', '2'] }) === r, r.statusCode, r.statusMessage, r.headersSent);
    attempt('twice', () => r.writeHead(200));
    attempt('set late', () => r.setHeader('a', 'b'));
    attempt('append late', () => r.appendHeader('a', 'b'));
    attempt('remove late', () => r.removeHeader('a'));
    log(r.write('héé'), r.write(Buffer.from('b')), r.write('AAEC', 'base64'));
    r.addTrailers([['t', '1']]);
    r.end('last', () => log('ended', r.writableFinished, r.writableEnded, r.finished));
    await once(r, 'finish');
    r.on('error', (e) => log('error', e.code, e.message));
    log(r.write('after', (e) => log('write callback', e.code)));
    r.end(() => { });
    await new Promise((ok) => r.end((e) => ok(log('end callback', e?.code))));
    await new Promise(setImmediate);
  }
  // A server and its client
  const server = http.createServer({ joinDuplicateHeaders: false }, async (req, res) => {
    const url = new URL(req.url, 'http://x');
    switch (url.pathname) {
      case '/echo': {
        const parts = [];
        for await (const chunk of req)
          parts.push(chunk);
        res.setHeader('content-type', 'application/json');
        const { host, ...headers } = req.headers;
        res.end(JSON.stringify({ method: req.method, url: req.url, version: req.httpVersion, headers, hasHost: Boolean(host), body: Buffer.concat(parts).toString(), trailers: req.trailers, complete: req.complete, rawTrailers: req.rawTrailers, distinct: Object.keys(req.headersDistinct).filter((it) => it !== 'host') }));
        break;
      }
      case '/chunks':
        res.writeHead(200, { trailer: 'x-t' });
        res.write('one');
        res.write('two');
        res.addTrailers({ 'x-t': 'v' });
        res.end();
        break;
      case '/length':
        res.writeHead(200, ['Content-Length', '5', 'Set-Cookie', 'a=1', 'Set-Cookie', 'b=2', 'X-D', '1', 'X-D', '2']);
        res.end('12345');
        break;
      case '/pairs':
        res.writeHead(200, [['x-a', '2'], ['x-b', '3']]);
        res.end();
        break;
      case '/none':
        res.statusCode = 204;
        res.end();
        break;
      case '/same':
        res.statusCode = 304;
        res.end('ignored');
        break;
      case '/reason':
        res.writeHead(299, 'Strange');
        res.end('x');
        break;
      case '/unknown':
        res.writeHead(599);
        res.end('x');
        break;
      case '/slow':
        res.flushHeaders();
        break;
      case '/break':
        res.write('partial');
        setTimeout(() => res.destroy(), 20);
        break;
      case '/strict':
        res.strictContentLength = true;
        res.setHeader('content-length', 2);
        attempt('strict', () => res.write('abc'));
        res.strictContentLength = false;
        res.end('ab');
        break;
      case '/close':
        res.setHeader('connection', 'close');
        res.end('bye');
        break;
      case '/latin':
        res.writeHead(200, { 'x-l': 'é' });
        res.end('é');
        break;
      case '/big':
        res.end(Buffer.alloc(300000, 97));
        break;
      default:
        res.statusCode = 404;
        res.end('nothing');
    }
  });
  server.on('clientError', (error, socket) => { log('clientError', error.code, error.reason, error.message, error.rawPacket?.length); socket.end('HTTP/1.1 400 Bad Request\r\n\r\n'); });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
  const send = (path, options = {}, body) => new Promise((ok) => {
    const request = http.request({ port, host: '127.0.0.1', path, agent, ...options }, (res) => {
      const parts = [];
      res.on('data', (chunk) => parts.push(chunk));
      res.on('error', (e) => log('response error', e.code, e.message));
      res.on('aborted', () => log('aborted'));
      res.on('close', () => {
        const { date, ...headers } = res.headers;
        const text = Buffer.concat(parts).toString();
        ok(log(path, res.statusCode, res.statusMessage, res.httpVersion, headers, Boolean(date), text.length > 1000 ? text.length : text, res.trailers, res.complete, request.reusedSocket));
      });
    });
    request.on('error', (e) => { log(path, 'request error', e.code, e.message); ok(); });
    request.on('information', (i) => log('information', i.statusCode, i.statusMessage, i.headers));
    request.on('continue', () => log('continue'));
    if (typeof body === 'function')
      body(request);
    else
      request.end(body);
  });
  await send('/echo');
  await send('/echo?a=1', { method: 'POST' }, 'text');
  await send('/echo', { method: 'post', headers: { 'X-Many': ['1', '2'], cookie: ['a=1', 'b=2'], 'content-type': 'a' } }, (r) => { r.write('a'); r.write('b'); r.addTrailers({ 'X-T': 'z' }); r.end('c'); });
  await send('/echo', { method: 'PUT', auth: 'me:secret', headers: { expect: '100-continue' } }, (r) => r.on('continue', () => r.end('later')));
  await send('/echo', { headers: ['X-Raw', '1', 'Host', 'h'] });
  await send('/echo', { method: 'DELETE', setHost: true, headers: { 'content-length': 2 } }, 'ab');
  for (const path of ['/chunks', '/length', '/pairs', '/none', '/same', '/reason', '/unknown', '/strict', '/close', '/latin', '/big', '/x', '/break'])
    await send(path);
  await send('/length', { method: 'HEAD' });
  await send('/slow', { timeout: 50 }, (r) => { r.on('timeout', () => { log('timeout'); r.destroy(new Error('too slow')); }); r.end(); });
  {
    const signal = new AbortController();
    await send('/slow', { signal: signal.signal }, (r) => { r.end(); setTimeout(() => signal.abort(), 30); });
    await send('/slow', { signal: AbortSignal.abort() });
  }
  await send('/slow', {}, (r) => { r.on('abort', () => log('abort')); r.end(); setTimeout(() => r.abort(), 30); });
  await send('/', { agent: false });
  await send('/', { agent: undefined, createConnection: (options, done) => { log('create', typeof done, options.path); return net.connect(port, '127.0.0.1'); } });
  attempt('protocol', () => http.request('https://x/'));
  attempt('path', () => http.request({ path: '/a b' }));
  attempt('method', () => http.request({ method: 'a b' }));
  attempt('method type', () => http.request({ method: 5 }));
  attempt('host type', () => http.request({ host: 5 }));
  attempt('timeout type', () => http.request({ timeout: 'a' }));
  attempt('timeout range', () => http.request({ timeout: -1 }));
  attempt('agent', () => http.request({ agent: 5 }));
  attempt('url', () => http.request('nothing'));
  attempt('signal', () => http.request({ signal: 5 }));
  attempt('scheduling', () => new http.Agent({ scheduling: 'x' }));
  attempt('total', () => new http.Agent({ maxTotalSockets: 0 }));
  attempt('total type', () => new http.Agent({ maxTotalSockets: 'a' }));
  log(http.globalAgent.options, http.globalAgent.protocol, http.globalAgent.defaultPort, http.Agent.defaultMaxSockets, http.globalAgent.maxFreeSockets, http.globalAgent.scheduling);
  log(agent.getName(), agent.getName({ host: 'a', port: 1, localAddress: 'l', family: 6, socketPath: '/s' }));
  log(Object.keys(agent.sockets).length, Object.keys(agent.requests).length, Object.values(agent.freeSockets).map((it) => it.length), agent.totalSocketCount);
  {
    const all = await Promise.all([1, 2, 3].map((n) => new Promise((ok) => http.get({ port, host: '127.0.0.1', path: `/x?${n}`, agent }, (res) => { res.resume(); res.on('end', () => ok([n, res.req.reusedSocket])); }))));
    log(all);
    const other = new http.Agent({ keepAlive: true });
    http.globalAgent = other;
    log(http.globalAgent === other);
    await new Promise((ok) => http.get(`http://127.0.0.1:${port}/x`, (res) => { res.resume(); res.on('end', ok); }));
    await new Promise(setImmediate);
    log(other.totalSocketCount, Object.values(other.freeSockets).length);
    other.destroy();
  }
  // Raw connections
  const raw = (text) => new Promise((ok) => {
    const socket = net.connect(port, '127.0.0.1', () => socket.write(text));
    let all = '';
    socket.setEncoding('latin1');
    socket.on('data', (chunk) => { all += chunk; });
    socket.on('error', (e) => log('raw error', e.code));
    socket.on('close', () => ok(log(all.replace(/Date: [^\r]*/g, 'Date').split('\r\n'))));
  });
  await raw('GET / HTTP/1.1\r\n\r\n');
  await raw('GET / HTTP/1.0\r\n\r\n');
  await raw('GET /length HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n');
  await raw('NOPE / HTTP/1.1\r\nHost: x\r\n\r\n');
  await raw('GET / HTTP/1.1\r\nHost: x\r\nA b: c\r\n\r\n');
  await raw(`GET / HTTP/1.1\r\nHost: x\r\nA: ${'a'.repeat(20000)}\r\n\r\n`);
  await raw('GET /chunks HTTP/1.1\r\nHost: x\r\n\r\nGET /reason HTTP/1.1\r\nHost: x\r\n\r\nGET /close HTTP/1.1\r\nHost: x\r\n\r\n');
  await raw('GET / HTTP/1.1\r\nHost: x\r\nExpect: tea\r\nConnection: close\r\n\r\n');
  await raw('CONNECT x:1 HTTP/1.1\r\nHost: x\r\n\r\n');
  server.on('upgrade', (req, socket, head) => { log('upgrade', req.headers.upgrade, String(head)); socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: own\r\nConnection: Upgrade\r\n\r\nhello'); socket.on('data', (it) => { log('server got', String(it)); socket.end(); }); });
  await new Promise((ok) => {
    const request = http.request({ port, host: '127.0.0.1', headers: { connection: 'Upgrade', upgrade: 'own' } });
    request.on('upgrade', (res, socket, head) => { log('upgraded', res.statusCode, String(head)); socket.write('hi'); socket.on('close', ok); socket.resume(); });
    request.end();
  });
  agent.destroy();
  server.close(() => log('closed'));
  server.closeAllConnections();
  await once(server, 'close');
  log(server.listening);
}
