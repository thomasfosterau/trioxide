// Web streams as Node's and the other way round, in pipelines and in `compose`, and
// `node:stream/consumers`: also what goes wrong.

import { Readable, Writable, Duplex, PassThrough, Transform, compose, finished, pipeline } from 'node:stream';
import * as promises from 'node:stream/promises';
import * as consumers from 'node:stream/consumers';
const log = (...a: unknown[]) => console.log(...a);
const wait = (ms = 5) => new Promise<void>((r) => setTimeout(r, ms));
const say = (e: any) =>
  e && `${e.name} ${e.code} ${e.message}${e.cause ? ' <- ' + (e.cause.message ?? e.cause) : ''}`;
const tryit = (name: string, f: () => any) => {
  try {
    log(name, f()?.constructor?.name);
  } catch (e: any) {
    log(name, e.code === 'ERR_INVALID_ARG_VALUE' ? e.code : say(e));
  }
};
tryit('w', () => (Writable as any).toWeb({}));
tryit('r', () => (Readable as any).toWeb(5));
tryit('d', () => (Duplex as any).toWeb(new Readable()));
tryit('fr', () => (Readable as any).fromWeb({}));
tryit('fw', () => (Writable as any).fromWeb(null));
tryit('fd', () => (Duplex as any).fromWeb({}));
tryit('fd2', () => (Duplex as any).fromWeb({ readable: new ReadableStream() }));
tryit('fd3', () => (Duplex as any).fromWeb(3));
tryit('enc', () => (Readable as any).fromWeb(new ReadableStream(), { encoding: 'nope' }));
tryit('om', () => (Readable as any).fromWeb(new ReadableStream(), { objectMode: 1 }));
tryit('ds', () => (Writable as any).fromWeb(new WritableStream(), { decodeStrings: 1 }));
tryit('opt', () => (Readable as any).fromWeb(new ReadableStream(), 5));
{
  const l = new ReadableStream();
  l.getReader();
  tryit('locked', () => Readable.fromWeb(l));
}
tryit('from', () => (Duplex as any).from(5));
tryit('from2', () => (Duplex as any).from());
tryit('from3', () => (Duplex as any).from(() => 5));
tryit('compose0', () => (compose as any)());
tryit('compose1', () => compose(new PassThrough(), new Readable({ read() {} })));
tryit('compose2', () => compose(new Writable(), new PassThrough()));
// writes
{
  const got: unknown[] = [];
  const web = new WritableStream({
    async write(c) {
      await wait(1);
      got.push(c);
    },
    close() {
      got.push('close');
    },
    abort(r) {
      got.push('abort ' + r);
    },
  });
  const w = Writable.fromWeb(web, { highWaterMark: 4 });
  w.on('finish', () => log('finish')).on('close', () => log('close'));
  for (let i = 0; i < 5; i++) w.write('chunk' + i);
  w.end('last');
  await promises.finished(w);
  log(got, web.locked);
}
{
  const w = Writable.fromWeb(
    new WritableStream({
      write() {
        throw new Error('bad write');
      },
    }),
  );
  w.on('error', (e) => log('error', say(e))).on('close', () => log('closed'));
  w.write('a', (e) => log('cb', say(e)));
  w.write('b', (e) => log('cb2', say(e)));
  await wait();
}
{
  const w = Writable.fromWeb(
    new WritableStream({
      abort(r) {
        log('abort', say(r));
      },
    }),
  );
  w.on('error', (e) => log('error', say(e))).on('close', () => log('closed'));
  w.destroy(new Error('gone'));
  await wait();
  const v = Writable.fromWeb(
    new WritableStream({
      abort(r) {
        log('abort', say(r));
      },
      close() {
        log('sink closed');
      },
    }),
  );
  v.on('error', (e) => log('error', say(e))).on('close', () => log('closed'));
  v.destroy();
  await wait();
}
{
  const r = Readable.fromWeb(
    new ReadableStream({
      start(c) {
        c.enqueue('a');
        c.enqueue('b');
        c.close();
      },
    }),
    { encoding: 'utf8' },
  );
  log(await consumers.text(r), r.destroyed);
  const e = Readable.fromWeb(
    new ReadableStream({
      pull(c) {
        c.error(new Error('pulled'));
      },
    }),
  );
  e.on('error', (x) => log('error', say(x)))
    .on('close', () => log('closed'))
    .resume();
  await wait();
  const d = Readable.fromWeb(
    new ReadableStream({
      cancel(x) {
        log('cancel', say(x));
      },
    }),
  );
  d.on('error', (x) => log('error', say(x))).on('close', () => log('closed'));
  d.destroy(new Error('stop'));
  await wait();
  const n = Readable.fromWeb(
    new ReadableStream({
      start(c) {
        c.enqueue(null);
        c.enqueue(1);
      },
    }),
    { objectMode: true },
  );
  n.on('data', (x) => log('data', x))
    .on('end', () => log('end'))
    .on('close', () => log('closed'));
  await wait();
}
{
  const ac = new AbortController();
  const r = Readable.fromWeb(
    new ReadableStream({
      cancel(x) {
        log('cancel', say(x));
      },
    }),
    { signal: ac.signal },
  );
  r.on('error', (x) => log('error', say(x)));
  ac.abort();
  await wait();
}
{
  const { readable, writable } = new TransformStream({
    transform(c, k) {
      k.enqueue(Buffer.from(c).toString().toUpperCase());
    },
  });
  const d = Duplex.fromWeb({ readable, writable }, { encoding: 'utf8' });
  d.on('data', (c) => log('data', c))
    .on('end', () => log('end'))
    .on('finish', () => log('finish'))
    .on('close', () => log('close'));
  d.write('one');
  d.write('two');
  d.end('three');
  await wait(20);
  const t = new TransformStream();
  const k = Duplex.fromWeb(t);
  k.on('error', (e) => log('error', say(e))).on('close', () => log('close'));
  k.destroy(new Error('no'));
  await wait();
}
// toWeb
{
  const slow = new Writable({
    highWaterMark: 3,
    write(c, e, cb) {
      log('w', c);
      setTimeout(cb, 1);
    },
    final(cb) {
      log('final');
      cb();
    },
  });
  const w = Writable.toWeb(slow).getWriter();
  log(w.desiredSize);
  w.write('aaaa');
  w.write('b');
  log(w.desiredSize);
  await w.ready;
  await w.close();
  log('closed', slow.writableFinished);
  const bad = Writable.toWeb(
    new Writable({
      write(c, e, cb) {
        cb(new Error('disk'));
      },
    }),
  ).getWriter();
  await bad.write('x').catch((e) => log('write', say(e)));
  await bad.closed.catch((e) => log(say(e)));
  const gone = new Writable({ write() {} });
  const gw = Writable.toWeb(gone).getWriter();
  gw.closed.catch((e) => log('gone', say(e)));
  gone.on('close', () => log('gone close'));
  gone.destroy();
  await wait();
  const ab = new Writable({ write() {} });
  ab.on('error', (e) => log('ab', say(e)));
  await Writable.toWeb(ab)
    .abort(new Error('ab!'))
    .then(
      (v) => log('aborted', v),
      (e) => log(say(e)),
    );
  const done = new Writable({ write() {} });
  done.destroy();
  log(Writable.toWeb(done));
  await wait();
}
{
  const web = Readable.toWeb(Readable.from(['x', 'y', { z: 1 }]));
  for await (const c of web) log(c);
  const bytes = Readable.toWeb(
    new Readable({
      read() {
        this.push('hello');
        this.push(null);
      },
    }),
  );
  log(await new Response(bytes).text());
  const early = new Readable({
    read() {
      this.push('q');
    },
  });
  early.on('close', () => log('early close')).on('error', (e) => log('early', say(e)));
  const it = Readable.toWeb(early, { strategy: { highWaterMark: 1 } });
  const rd = it.getReader();
  log(await rd.read());
  await rd.cancel(new Error('enough'));
  await wait();
  const cut = new Readable({ read() {} });
  const cr = Readable.toWeb(cut).getReader();
  cr.read().catch((e) => log('cut', say(e)));
  cut.destroy();
  await wait();
  const p = Duplex.toWeb(new PassThrough());
  log(Object.keys(p));
  const pw = p.writable.getWriter();
  pw.write('via');
  pw.close();
  log(await consumers.text(p.readable));
}
// pipelines
{
  await promises.pipeline(
    Readable.from(['a', 'b']),
    new TransformStream({
      transform(c, k) {
        k.enqueue(c + c);
      },
    }),
    async function* (s) {
      for await (const c of s) yield c + '!';
    },
    new WritableStream({
      write(c) {
        log('sink', c);
      },
      close() {
        log('sink close');
      },
    }),
  );
  await promises
    .pipeline(
      new ReadableStream({
        start(c) {
          c.enqueue('w');
          c.close();
        },
      }),
      new PassThrough(),
      async (s) => {
        for await (const c of s) log('fn', c);
      },
    )
    .catch((e) => log('P', say(e)));
  await promises
    .pipeline(
      Readable.from(['a']),
      new WritableStream({
        write() {
          throw new Error('sinkbad');
        },
      }),
    )
    .then(
      () => log('ok'),
      (e) => log(say(e)),
    );
  await promises
    .pipeline(
      async function* () {
        yield 'a';
        throw new Error('gen');
      },
      new WritableStream({
        abort(r) {
          log('ab', say(r));
        },
      }),
    )
    .then(
      () => log('ok'),
      (e) => log(say(e)),
    );
  finished(new WritableStream(), { signal: AbortSignal.abort(new Error('sig')) }, (e) => log('fin', say(e)));
  const rs = new ReadableStream({
    start(c) {
      c.error(new Error('rs'));
    },
  });
  finished(rs, function (e) {
    log('fin2', say(e), this === rs);
  });
  finished(
    new ReadableStream({
      start(c) {
        c.close();
      },
    }),
    (e) => log('fin3', e),
  );
  await wait();
}
// compose
{
  const up = async function* (s) {
    for await (const c of s) yield String(c).toUpperCase();
  };
  const ex = async function* (s) {
    for await (const c of s) yield c + '?';
  };
  const c1 = compose(up, new PassThrough({ encoding: 'utf8' }), ex);
  c1.end('hi');
  log(await consumers.text(c1));
  const c2 = compose(
    new TransformStream({
      transform(c, k) {
        k.enqueue('[' + c + ']');
      },
    }),
    new PassThrough({ objectMode: true }),
  );
  c2.on('error', (e) => log('c2', say(e)));
  c2.write('a');
  c2.end('b');
  for await (const c of c2) log('c2', String(c));
  const c3 = compose(
    new PassThrough({ encoding: 'utf8' }),
    new TransformStream({
      transform(c, k) {
        k.enqueue('<' + c + '>');
      },
    }),
  );
  c3.write('a');
  c3.end('b');
  for await (const c of c3) log('c3', String(c));
  let res = '';
  const c4 = compose(up, async (s) => {
    for await (const c of s) res += c;
  });
  c4.end('src');
  await promises.finished(c4.resume());
  log('c4', res);
  const c5 = compose(new PassThrough(), async function* (s) {
    for await (const c of s) throw new Error('c5');
  });
  c5.on('error', (e) => log('c5', say(e))).on('close', () => log('c5 close'));
  c5.write('x');
  c5.resume();
  await wait();
  const c6 = compose(new PassThrough(), new PassThrough());
  c6.on('error', (e) => log('c6', say(e))).on('close', () => log('c6 close'));
  c6.destroy();
  await wait();
  const c7 = compose(new PassThrough(), new PassThrough());
  c7.on('error', (e) => log('c7', say(e))).on('close', () => log('c7 close'));
  c7.destroy(new Error('x'));
  await wait();
}
// from
{
  log(await consumers.text(Duplex.from(new Blob(['blob']))));
  log(await consumers.text(Duplex.from(Promise.resolve('prom'))));
  Duplex.from(Promise.reject(new Error('rej'))).on('error', (e) => log(say(e)));
  await wait();
  const s = Duplex.from(async (it) => {
    for await (const c of it) log('sinkfn', String(c));
  });
  s.write('1');
  s.end('2', () => log('ended'));
  await promises.finished(s);
  const thr = Duplex.from(async (it) => {
    for await (const c of it) throw new Error('thr');
  });
  thr.on('error', (e) => log(say(e)));
  thr.write('q');
  await wait();
  const g = Duplex.from(async function* (it, { signal }) {
    signal.addEventListener('abort', () => log('sig', say(signal.reason)));
    for await (const c of it) yield c + '~';
  });
  g.write('g');
  g.on('data', (c) => log(c))
    .on('error', (e) => log('g', say(e)))
    .on('close', () => log('g close'));
  await wait();
  g.destroy(new Error('gd'));
  await wait();
  const pr = Duplex.from({
    readable: Readable.from(['r']),
    writable: new Writable({
      write(c, e, cb) {
        log('pw', String(c));
        cb();
      },
    }),
  });
  pr.end('zz');
  for await (const c of pr) log(c);
  await wait();
  const pw = Duplex.from({
    readable: new ReadableStream({
      start(c) {
        c.enqueue('wr');
        c.close();
      },
    }),
    writable: new WritableStream({
      write(c) {
        log('ww', c);
      },
    }),
  });
  pw.end('yy');
  for await (const c of pw) log(c);
  await wait();
  log(
    await consumers.text(
      Duplex.from(
        new ReadableStream({
          start(c) {
            c.enqueue('oneside');
            c.close();
          },
        }),
      ),
    ),
  );
  const i = Duplex.from(['i', 'j']);
  log(i.writable, i.readableObjectMode);
  for await (const c of i) log(c);
  const ie = Duplex.from(
    (function* () {
      yield 1;
      throw new Error('ie');
    })(),
  );
  ie.on('error', (e) => log(say(e))).resume();
  await wait();
}
// consumers
{
  const mk = (): any[] => [
    'a',
    Buffer.from('b'),
    new Uint16Array([0x6363]),
    new TextEncoder().encode('d').buffer,
    new Blob(['e']),
  ];
  log(await consumers.buffer(mk()));
  log(await consumers.arrayBuffer(mk()));
  log(await consumers.blob(mk()));
  log(await consumers.buffer([5, true]));
  log(await consumers.json(['{"a":', '1}']));
  await consumers.json(['{']).catch((e) => log(e.name));
  await consumers.text(5 as any).catch((e) => log(e.name));
  log(await consumers.text([Buffer.from([0xe2, 0x82]), Buffer.from([0xac]), 'x']));
  log(
    consumers.text.name,
    consumers.text.length,
    Object.keys(consumers).sort(),
    Object.keys(promises).sort(),
  );
}
