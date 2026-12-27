// @ts-nocheck
// What the operators of streams, `pipe`, `pipeline` and `finished` do, also when they fail.

import { Readable, Writable, Transform, PassThrough, pipeline, finished, addAbortSignal, promises, isDestroyed, isWritable, isErrored, destroy } from 'node:stream';
import { EventEmitter } from 'node:events';

export async function main(): Promise<void> {
  const log = [];
  const note = (...a) => log.push(a.map(x => x instanceof Error ? `${x.name} ${x.code} ${x.message} ${x.cause?.message ?? ''}` : typeof x === 'object' ? JSON.stringify(x) : String(x)).join(' '));
  const later = (n = 1) => new Promise(r => { let i = 0; const f = () => ++i >= n ? r() : setImmediate(f); setImmediate(f); });
  const attempt = async (name, f) => { try {
    note(name, await f());
  }
  catch (e) {
    note(name, 'threw', e);
  } };
  const nums = (n = 5) => Readable.from(Array.from({ length: n }, (_, i) => i));
  await attempt('map', () => nums().map(async (x) => { await later(5 - x); return x * 2; }, { concurrency: 3 }).toArray());
  await attempt('filter', () => nums().filter(x => x % 2).toArray());
  await attempt('flat', () => nums(3).flatMap(x => [x, x]).toArray());
  await attempt('drop', () => nums().drop(2).take(2).toArray());
  await attempt('some', () => nums().some(x => x > 3));
  await attempt('every', () => nums().every(x => x < 3));
  await attempt('find', () => nums().find(x => x > 1));
  await attempt('reduce', () => nums().reduce((a, b) => a + b));
  await attempt('reduce0', () => nums(0).reduce((a, b) => a + b));
  await attempt('reduce1', () => nums().reduce((a, b) => a + b, 10));
  await attempt('forEach', () => nums().forEach(x => note('each', x)));
  await attempt('mapthrow', () => nums().map(x => { if (x === 2)
    throw new Error('two'); return x; }).toArray());
  await attempt('badfn', () => nums().map(1));
  await attempt('badfn2', () => nums().some(1));
  await attempt('badcount', () => nums().take(-1));
  await attempt('badconc', () => nums().map(x => x, { concurrency: 0 }));
  await attempt('badopt', () => nums().toArray(1));
  {
    const c = new AbortController();
    const p = attempt('abort', () => nums().map(async (x, { signal }) => { await later(3); return x; }, { signal: c.signal }).toArray());
    c.abort(new Error('why'));
    await p;
  }
  {
    const r = nums();
    for await (const x of r) {
      note('it', x);
      if (x === 1)
        break;
    }
    note('destroyed', r.destroyed);
  }
  {
    const r = nums();
    for await (const x of r.iterator({ destroyOnReturn: false })) {
      note('it', x);
      if (x === 1)
        break;
    }
    note('destroyed', r.destroyed, r.listenerCount('readable'), r.listenerCount('end'));
  }
  {
    const r = new Readable({ read() { this.destroy(new Error('bad')); } });
    await attempt('iter', async () => { for await (const x of r)
      ; });
  }
  for (const bad of [null, 5, {}])
    await attempt('from', () => Readable.from(bad));
  {
    const it = { i: 0, async next() { return { value: this.i++, done: false }; }, async return(v) { note('returned'); return {}; }, [Symbol.asyncIterator]() { return this; } };
    const r = Readable.from(it);
    for await (const x of r)
      if (x > 2)
        break;
    await later(3);
  }
  {
    const r = Readable.from([1, null, 2]);
    await attempt('null', () => r.toArray());
  }
  {
    const r = new PassThrough(), a = new PassThrough({ highWaterMark: 2 }), b = new PassThrough();
    note(r.pipe(a) === a);
    r.pipe(b);
    r.write('abc');
    r.write('def');
    await later(2);
    note(r._readableState.pipes.length, r.isPaused(), r._readableState.awaitDrainWriters?.size ?? 1, String(b.read()));
    a.resume();
    await later(3);
    r.unpipe(b);
    r.write('x');
    await later();
    note(b.readableLength, r._readableState.pipes.length, a.listenerCount('drain'), b.listenerCount('close'));
    r.unpipe();
    note(r._readableState.pipes.length, r.readableFlowing);
    r.pipe(b);
    r.end('z');
    await later(3);
    note(b.writableEnded);
  }
  {
    const r = new PassThrough(), w = new Writable({ write(c, e, cb) { cb(new Error('w')); } });
    r.pipe(w);
    w.on('error', e => note('w', e, r._readableState.pipes.length));
    r.write('a');
    await later(3);
  }
  {
    const r = new PassThrough();
    r.pipe(process.stdout, { end: false });
    r.unpipe(process.stdout);
  }
  await new Promise(res => pipeline(nums(3), async function* (s) { for await (const x of s)
    yield String(x) + ';'; }, new PassThrough(), async (s) => { let t = ''; for await (const x of s)
    t += x; return t; }, (e, v) => { note('pipeline', e, v); res(); }));
  await new Promise(res => pipeline(nums(3), new Transform({ objectMode: true, transform(c, e, cb) { cb(new Error('mid')); } }), new Writable({ write(c, e, cb) { cb(); } }), (e) => { note('pipeline', e); res(); }));
  await attempt('pp', () => promises.pipeline(['a', 'b'], new PassThrough(), new Writable({ write(c, e, cb) { note('got', c); cb(); } })));
  {
    const c = new AbortController();
    const p = attempt('ppabort', () => promises.pipeline(new Readable({ read() { } }), new PassThrough(), { signal: c.signal }));
    await later();
    c.abort();
    await p;
  }
  {
    const w = new PassThrough();
    await attempt('noend', () => promises.pipeline(['a'], w, { end: false }));
    note(w.writableEnded);
  }
  await attempt('few', () => promises.pipeline(nums()));
  await attempt('nocb', () => pipeline(nums(), new PassThrough()));
  await attempt('part', () => promises.pipeline(nums(), 5, new PassThrough()));
  await attempt('fin', () => promises.finished(5));
  await attempt('fin2', () => finished(nums(), 5));
  {
    const r = nums();
    r.resume();
    await attempt('fin3', () => promises.finished(r, { cleanup: true }));
    note(r.listenerCount('end'), r.listenerCount('error'));
  }
  {
    const r = new Readable({ read() { } });
    const p = attempt('premature', () => promises.finished(r));
    r.destroy();
    await p;
  }
  {
    const r = new Readable({ read() { } });
    const c = new AbortController();
    const p = attempt('sig', () => promises.finished(r, { signal: c.signal }));
    c.abort();
    await p;
    note(r.destroyed);
  }
  {
    const r = new Readable({ read() { } });
    const c = new AbortController();
    addAbortSignal(c.signal, r);
    r.on('error', e => note('aas', e));
    c.abort();
    await later(2);
    note(isDestroyed(r), isWritable(r), isErrored(r), isDestroyed({}));
  }
  {
    const r = new PassThrough();
    r.on('error', e => note('d', e));
    destroy(r);
    await later(2);
  }
  {
    const f = finished(new PassThrough().resume().end(), e => note('un', e));
    f();
    await later(3);
  }
  {
    const w = new Writable({ write(c, e, cb) { cb(); } });
    finished(w, function (e) { note('this', this === w, arguments.length, e); });
    w.end();
    await later(3);
    finished(w, e => note('late', e));
    await later();
  }
  {
    const o = new EventEmitter();
    o.write = () => true;
    o.end = () => note('oend');
    finished(o, { readable: false }, e => note('foreign', e));
    o.emit('finish');
  }
  console.log(log.join('\n'));
}
