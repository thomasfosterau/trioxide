// @ts-nocheck
// What sockets and servers of `node:net` do, step by step.

import net, { BlockList } from 'node:net';
import { once } from 'node:events';
import fs from 'node:fs';

export async function main(): Promise<void> {
  const log = (...a) => console.log(...a);
  const attempt = (f) => { try {
    return f();
  }
  catch (e) {
    return `${e.name} ${e.code} ${e.message}`;
  } };
  log(Object.keys(net).filter((k) => !k.startsWith('_')).sort().join());
  for (const k of ['Socket', 'Server', 'connect', 'createConnection', 'isIP'])
    log(k, net[k].name, net[k].length);
  log(net.isIP('::1'), net.isIP('1.2.3.4'), net.isIP('x'), net.isIPv4('1.2.3.4'), net.isIPv6('fe80::1%eth0'));
  const idle = new net.Socket();
  log(idle instanceof net.Socket, net.Socket() instanceof net.Socket, idle.pending, idle.readyState, idle.connecting, idle.address(), idle.remoteAddress, idle.bytesRead, idle.bytesWritten, idle.server, idle.allowHalfOpen);
  for (const p of [70000, -1, 'x', 1.5, null, {}, true])
    log(attempt(() => net.createServer().listen({ port: p, host: '127.0.0.1' }).unref() && 'ok'));
  log(attempt(() => idle.connect({})), attempt(() => idle.connect({ port: 1, host: 5 })), attempt(() => idle.connect({ path: 5 })));
  log(attempt(() => idle.setTimeout('5')), attempt(() => idle.setTimeout(5, 5)));
  log(attempt(() => new net.Server(5)), attempt(() => net.createServer().listen({})), attempt(() => new net.Socket({ fd: -1 })));
  log(attempt(() => idle.connect({ port: 1, localAddress: 'x' })), attempt(() => idle.connect({ port: 1, autoSelectFamily: 5 })));
  idle.destroy();
  let isFirst = true;
  const server = net.createServer((socket) => {
    socket.on('error', () => { });
    if (!isFirst) {
      socket.resume();
      return;
    }
    isFirst = false;
    log('connection', socket.server === server, socket.remoteFamily, socket.localPort === server.address().port);
    socket.setEncoding('utf8');
    socket.on('data', (d) => { log('server got', d); socket.write(d.toUpperCase()); });
    socket.on('end', () => { log('server end'); socket.end('bye'); });
    socket.on('close', (e) => log('server close', e, socket.bytesRead, socket.bytesWritten, socket.destroyed));
  });
  log(server.listening, server.address());
  server.listen(0, '127.0.0.1', () => log('listening callback'));
  await once(server, 'listening');
  log(server.listening, typeof server.address().port, server.address().address, server.address().family);
  log(attempt(() => server.listen(0)));
  const { port } = server.address();
  const client = net.connect({ port, host: '127.0.0.1' }, function () { log('connected', this === client); });
  log(client.connecting, client.pending, client.readyState, client.bytesWritten);
  client.write('early ');
  log(client.bytesWritten);
  client.on('connectionAttempt', (ip, p, f) => log('attempt', ip, p === port, f));
  client.on('ready', () => log('ready', client.readyState));
  client.setEncoding('utf8');
  let got = '';
  client.on('data', (d) => { got += d; });
  await once(client, 'connect');
  await once(client, 'data');
  log(client.setNoDelay() === client, client.setKeepAlive(true, 1000) === client, client.ref() === client);
  client.end('last');
  await once(client, 'close');
  log(got);
  log(client.destroyed, client.readyState, client.remoteAddress, client.remotePort === port, client.bytesRead, client.bytesWritten);
  await new Promise((r) => server.getConnections((e, n) => { log('connections', e, n); r(); }));
  // host names, both families
  const byName = net.connect(port, 'localhost');
  byName.on('lookup', (e, a, f, h) => log('lookup', e, h, f === 4 || f === 6));
  const [failed] = await Promise.race([once(byName, 'connect').then(() => ['yes']), once(byName, 'error')]);
  log(failed);
  byName.destroy();
  await once(byName, 'close');
  // a program's own lookup
  for (const answer of [[null, [{ address: '127.0.0.1', family: 4 }]], [null, [{ address: 'zz', family: 4 }]], [null, [{ address: '127.0.0.1', family: 9 }]], [new Error('no such host')], [null, [{ address: '127.0.0.1', family: 4 }, { address: '::1', family: 6 }]]]) {
    const s = net.connect({ port, host: 'example.test', lookup: (h, o, cb) => { log(h, o.all, typeof o.hints, o.family); process.nextTick(cb, ...answer); } });
    s.on('connect', () => { log('ok', s.autoSelectFamilyAttemptedAddresses?.length); s.destroy(); });
    s.on('error', (e) => log(e.name, e.code, e.message.replace(port, 'PORT')));
    await new Promise((r) => s.on('close', r));
  }
  const single = net.connect({ port, host: 'example.test', family: 4, lookup: (h, o, cb) => { log(h, o.all, o.hints, o.family); cb(null, '127.0.0.1', 4); } });
  await once(single, 'connect');
  single.resetAndDestroy();
  await once(single, 'close');
  // timeouts
  const slow = net.connect(port, '127.0.0.1');
  slow.setTimeout(30, () => { log('timeout', slow.timeout); slow.destroy(); });
  await once(slow, 'close');
  // refused
  const closed = net.createServer().listen(0, '127.0.0.1');
  await once(closed, 'listening');
  const free = closed.address().port;
  closed.close();
  await once(closed, 'close');
  closed.close((e) => log(e.code, e.message));
  const refused = net.connect(free, '127.0.0.1');
  refused.on('connectionAttemptFailed', (a, p, f, e) => log('failed', a, f, e.code));
  const [error] = await once(refused, 'error');
  log(error.message.replace(free, 'P'), error.code, error.errno, error.syscall, error.address, error.port === free, Object.keys(error));
  const refused2 = net.connect({ port: free, host: 'x.test', lookup: (h, o, cb) => cb(null, [{ address: '127.0.0.1', family: 4 }, { address: '127.0.0.2', family: 4 }]) });
  const [both] = await once(refused2, 'error');
  log(both.name, both.code, both.errors.length, both.message);
  // in use
  const second = net.createServer();
  second.listen(port, '127.0.0.1');
  const [inUse] = await once(second, 'error');
  log(inUse.message.replaceAll(port, 'PORT'), inUse.syscall);
  // maxConnections, block lists
  server.maxConnections = 0;
  server.once('drop', (d) => log('drop', Object.keys(d), d.localFamily));
  const dropped = net.connect(port, '127.0.0.1');
  dropped.on('error', () => { });
  dropped.resume();
  await once(dropped, 'close');
  server.maxConnections = undefined;
  const list = new BlockList();
  list.addAddress('127.0.0.1');
  const blocked = net.connect({ port, host: '127.0.0.1', blockList: list });
  const [why] = await once(blocked, 'error');
  log(why.code, why.message);
  log(attempt(() => net.connect({ port, blockList: {} })));
  // Unix sockets
  const path = `/tmp/e-${process.pid}.sock`;
  const unix = net.createServer((s) => s.end('unix')).listen(path);
  await once(unix, 'listening');
  log(unix.address() === path);
  const u = net.connect(path);
  u.setEncoding('latin1');
  u.on('data', log);
  await once(u, 'close');
  log(u.address(), u.remoteAddress);
  unix.close();
  await once(unix, 'close');
  log(fs.existsSync(path));
  const nowhere = net.connect('/tmp/none.sock');
  const [ne] = await once(nowhere, 'error');
  log(ne.message, ne.address);
  // half open, write after end
  const half = net.createServer({ allowHalfOpen: true }, (s) => { s.on('end', () => setTimeout(() => s.end('late'), 5)); s.resume(); }).listen(0, '127.0.0.1');
  await once(half, 'listening');
  const h = net.connect(half.address().port, '127.0.0.1');
  h.setEncoding('utf8');
  h.on('data', log);
  h.end();
  await once(h, 'close');
  const ended = net.createServer((s) => { s.on('error', (e) => log('w', e.code, e.message)); s.resume(); s.on('end', () => setImmediate(() => s.write('x', (e) => log('cb', e?.code)))); }).listen(0, '127.0.0.1');
  await once(ended, 'listening');
  const en = net.connect(ended.address().port, '127.0.0.1');
  en.on('error', () => { });
  en.resume();
  en.end('a');
  await once(en, 'close');
  ended.close();
  half.close();
  // large writes, pausing
  const big = net.createServer((s) => { s.end(Buffer.alloc(3000000, 1)); }).listen(0, '127.0.0.1');
  await once(big, 'listening');
  const reader = net.connect(big.address().port, '127.0.0.1');
  let total = 0;
  for await (const c of reader) {
    total += c.length;
    await null;
  }
  log(total, reader.bytesRead);
  big.close();
  // subclasses, old style, signals, dispose
  class Mine extends net.Socket {
    _read(n) { this.count = (this.count ?? 0) + 1; super._read(n); }
  }
  const mine = new Mine();
  mine.connect(port, '127.0.0.1');
  await once(mine, 'connect');
  log(mine.count > 0, mine instanceof Mine);
  mine.destroy();
  await once(mine, 'close');
  function Old() { net.Server.call(this, () => { }); }
  Object.setPrototypeOf(Old.prototype, net.Server.prototype);
  const old = new Old();
  old.listen(0);
  await once(old, 'listening');
  log(old.address().family);
  await old[Symbol.asyncDispose]();
  log(old.listening);
  const stopper = new AbortController();
  const stopped = net.createServer().listen({ port: 0, signal: stopper.signal });
  await once(stopped, 'listening');
  stopper.abort();
  await once(stopped, 'close');
  log('aborted');
  server.close(() => log('server closed'));
  await once(server, 'close');
  log(server.address(), server.listening);
}
